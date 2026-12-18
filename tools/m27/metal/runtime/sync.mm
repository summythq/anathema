// SPDX-License-Identifier: MIT
// sync.mm: MTLFence (nothing to record with one queue and barriers at every encoder end, R4.10.10) and
// MTLEvent / MTLSharedEvent as host-side monotonic values (R4.10.20-24). Command buffers wait for them on their
// queue's submission thread and raise them when the work before the signal completes.
#import "runtime.h"
#include <condition_variable>
#include <set>
#include <fcntl.h>
#include <memory>
#include <os/os_sync_wait_on_address.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>
#include "anvgpu.h"

// fences record the command buffer that last updated them; a waiting command buffer is submitted only after it
static std::mutex gFenceLock;
static std::condition_variable gFenceCv;
static std::set<uint64_t> gSubmitted;

@implementation AnaFence {
	std::atomic<uint64_t> _last;
}
- (void)noteUpdate:(uint64_t)ticket { _last = ticket; }
- (uint64_t)lastUpdate { return _last.load(); }
- (BOOL)waitSubmitted:(uint64_t)ticket timeoutMS:(uint64_t)ms
{
	std::unique_lock<std::mutex> g(gFenceLock);
	return gFenceCv.wait_for(g, std::chrono::milliseconds(ms), [&] { return gSubmitted.count(ticket) > 0; });
}
+ (void)submitted:(uint64_t)ticket
{
	{
		std::lock_guard<std::mutex> g(gFenceLock);
		gSubmitted.insert(ticket);
		if (gSubmitted.size() > 100000) // old tickets: every waiter for them is long done
			gSubmitted.erase(gSubmitted.begin(), std::next(gSubmitted.begin(), 50000));
	}
	gFenceCv.notify_all();
}
@end

struct AnaListener {
	uint64_t value;
	dispatch_queue_t queue;
	MTLSharedEventNotificationBlock block;
};

// Cross-process shared events (R4.10.25): the value lives in a page of POSIX shared memory both processes map;
// waits use the kernel's shared address waits, so a raise in one process wakes waiters (host waits of command
// buffers, waitUntilSignaledValue, listener watchers) in every process. GPU signals are host updates at completion
// of the signalling segment, as in one process. The page is the creator's (shm_unlink at its dealloc); 0600: the
// same user only (a client and a daemon of another user is T3).
//
// With AnathemaVirtGPU's shared syncs (ANVGPU_PARAM_SYNC_SHARE, design-shared-events.md) the value is a kernel timeline
// sync instead: exported once as a 128-bit token that the handle carries, imported by any process of any user, kept
// alive by every connection that holds it, raised and waited on in the kernel. The page stays the fallback.
static io_connect_t ksyncConn()
{
	static io_connect_t conn;
	static dispatch_once_t once;
	dispatch_once(&once, ^{
		const char *why = "ANATHEMA_METAL_SHM_EVENTS";
		io_connect_t c = 0;
		if (getenv("ANATHEMA_METAL_SHM_EVENTS"))
			;
		else if (anvgpu_open(&c) != KERN_SUCCESS)
			why = "no AnathemaVirtGPU";
		else if (anvgpu_getparam(c, ANVGPU_PARAM_SYNC_SHARE) != 1) {
			IOServiceClose(c);
			why = "AnathemaVirtGPU without shared syncs";
		} else
			conn = c;
		anaLog("shared events across processes: %s", conn ? "kernel syncs (AnathemaVirtGPU)" : why);
	});
	return conn;
}

struct AnaShm {
	std::atomic<uint64_t> *v = nullptr;
	std::string name;
	bool owner = false;
	std::atomic<bool> alive{true};
	uint32_t ksync = 0; // kernel-backed: v is unused
	uint64_t token[2] = {0, 0};
	~AnaShm()
	{
		if (ksync) anvgpu_sync_destroy(ksyncConn(), ksync);
		if (v) munmap((void *)v, 4096);
		if (owner) shm_unlink(name.c_str());
	}
	uint64_t load()
	{
		if (!ksync) return v->load();
		uint64_t x = 0;
		anvgpu_sync_query(ksyncConn(), &ksync, &x, 1);
		return x;
	}
	// raises to x; false if it was already there
	bool raise(uint64_t x)
	{
		if (ksync) {
			if (load() >= x) return false;
			struct anvgpu_sync_point p = {ksync, 0, x}; // the kernel only ever raises
			anvgpu_sync_signal(ksyncConn(), &p, 1);
			return true;
		}
		uint64_t cur = v->load();
		do {
			if (x <= cur) return false;
		} while (!v->compare_exchange_weak(cur, x));
		os_sync_wake_by_address_all(v, 8, OS_SYNC_WAKE_BY_ADDRESS_SHARED);
		return true;
	}
};

static std::shared_ptr<AnaShm> ksyncCreate(uint64_t initial)
{
	io_connect_t c = ksyncConn();
	if (!c) return nullptr;
	auto s = std::make_shared<AnaShm>();
	if (anvgpu_sync_create(c, initial, &s->ksync) != KERN_SUCCESS) {
		s->ksync = 0;
		return nullptr;
	}
	if (anvgpu_sync_export(c, s->ksync, s->token) != KERN_SUCCESS) {
		anaLog("newSharedEventHandle: kernel sync export failed (cap reached?): shared memory instead");
		return nullptr; // ~AnaShm destroys the sync
	}
	return s;
}

static std::shared_ptr<AnaShm> ksyncImport(uint64_t lo, uint64_t hi)
{
	io_connect_t c = ksyncConn();
	if (!c) return nullptr;
	auto s = std::make_shared<AnaShm>();
	s->token[0] = lo;
	s->token[1] = hi;
	kern_return_t kr = anvgpu_sync_import(c, s->token, &s->ksync);
	if (kr != KERN_SUCCESS) {
		anaLog("newSharedEventWithHandle: kernel sync import failed (0x%x)", kr);
		s->ksync = 0;
		return nullptr;
	}
	return s;
}

static std::shared_ptr<AnaShm> shmOpen(const std::string &name, bool create, uint64_t initial)
{
	int fd = shm_open(name.c_str(), create ? (O_RDWR | O_CREAT | O_EXCL) : O_RDWR, 0600);
	if (fd < 0)
		return nullptr;
	if (create && ftruncate(fd, 4096) != 0) {
		close(fd);
		shm_unlink(name.c_str());
		return nullptr;
	}
	void *p = mmap(nullptr, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
	close(fd);
	if (p == MAP_FAILED) {
		if (create) shm_unlink(name.c_str());
		return nullptr;
	}
	auto s = std::make_shared<AnaShm>();
	s->v = (std::atomic<uint64_t> *)p;
	s->name = name;
	s->owner = create;
	if (create)
		s->v->store(initial);
	return s;
}

// waits until the value != seen (kernel: > seen, it only rises) or the timeout (ns); false on timeout
static bool shmWaitChange(std::atomic<uint64_t> *v, uint64_t seen, uint64_t ns);
static bool sharedWaitChange(AnaShm *s, uint64_t seen, uint64_t ns)
{
	if (!s->ksync) return shmWaitChange(s->v, seen, ns);
	struct anvgpu_sync_point p = {s->ksync, 0, seen + 1};
	uint32_t first = 0;
	return anvgpu_sync_wait(ksyncConn(), &p, 1, false, ns, &first) == KERN_SUCCESS;
}
static bool shmWaitChange(std::atomic<uint64_t> *v, uint64_t seen, uint64_t ns)
{
	if (v->load() != seen)
		return true;
	int r = ns == UINT64_MAX ? os_sync_wait_on_address(v, seen, 8, OS_SYNC_WAIT_ON_ADDRESS_SHARED)
	                         : os_sync_wait_on_address_with_timeout(v, seen, 8, OS_SYNC_WAIT_ON_ADDRESS_SHARED,
	                                                                OS_CLOCK_MACH_ABSOLUTE_TIME, ns);
	return r >= 0 || errno != ETIMEDOUT;
}

@implementation AnaSharedEventHandle
+ (BOOL)supportsSecureCoding { return YES; }
- (NSString *)label { return _anaLabel; }
- (void)encodeWithCoder:(NSCoder *)c
{
	if (_anaName) [c encodeObject:_anaName forKey:@"net.summyt.anathema.shm"];
	if (_anaTokenLo || _anaTokenHi) {
		[c encodeInt64:(int64_t)_anaTokenLo forKey:@"net.summyt.anathema.sync.lo"];
		[c encodeInt64:(int64_t)_anaTokenHi forKey:@"net.summyt.anathema.sync.hi"];
	}
	if (_anaLabel) [c encodeObject:_anaLabel forKey:@"net.summyt.anathema.label"];
}
- (instancetype)initWithCoder:(NSCoder *)c
{
	if (!(self = [super init])) return nil;
	_anaName = [c decodeObjectOfClass:[NSString class] forKey:@"net.summyt.anathema.shm"];
	_anaLabel = [c decodeObjectOfClass:[NSString class] forKey:@"net.summyt.anathema.label"];
	_anaTokenLo = (uint64_t)[c decodeInt64ForKey:@"net.summyt.anathema.sync.lo"];
	_anaTokenHi = (uint64_t)[c decodeInt64ForKey:@"net.summyt.anathema.sync.hi"];
	return _anaName || _anaTokenLo || _anaTokenHi ? self : nil;
}
@end

@implementation AnaSharedEvent {
	std::mutex _m;
	std::condition_variable _cv;
	uint64_t _value;
	std::vector<AnaListener> _listeners;
	std::shared_ptr<AnaShm> _shm;
}

- (instancetype)initWithDevice:(AnaDevice *)d handle:(AnaSharedEventHandle *)h
{
	if (!(self = [super initWithDevice:d])) return nil;
	if (h.anaTokenLo || h.anaTokenHi) {
		_shm = ksyncImport(h.anaTokenLo, h.anaTokenHi);
		if (!_shm) return nil;
	} else {
		NSString *name = h.anaName;
		_shm = shmOpen(name.UTF8String, false, 0);
		if (!_shm) {
			anaLog("newSharedEventWithHandle: cannot open %s: %s", name.UTF8String, strerror(errno));
			return nil;
		}
	}
	[self startWatcher];
	return self;
}

- (void)dealloc
{
	if (_shm) _shm->alive = false;
}

// another process's raises reach this process's listeners and condition-variable waiters through this thread
- (void)startWatcher
{
	std::shared_ptr<AnaShm> s = _shm;
	__weak AnaSharedEvent *weakSelf = self;
	dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
		uint64_t seen = s->load();
		while (s->alive) {
			sharedWaitChange(s.get(), seen, 200 * 1000000ull);
			uint64_t now = s->load();
			if (now == seen)
				continue;
			seen = now;
			AnaSharedEvent *me = weakSelf;
			if (!me)
				break;
			[me fireUpTo:now];
		}
	});
}

- (uint64_t)current { return _shm ? _shm->load() : _value; } // under _m

- (uint64_t)signaledValue
{
	std::lock_guard<std::mutex> g(_m);
	return [self current];
}
- (void)setSignaledValue:(uint64_t)v { [self raiseTo:v]; } // a lower value is ignored (R4.10.23)

- (void)fireUpTo:(uint64_t)v
{
	std::vector<AnaListener> fire;
	{
		std::lock_guard<std::mutex> g(_m);
		for (auto it = _listeners.begin(); it != _listeners.end();) {
			if (it->value <= v) {
				fire.push_back(*it);
				it = _listeners.erase(it);
			} else
				++it;
		}
	}
	_cv.notify_all();
	for (auto &l : fire) {
		MTLSharedEventNotificationBlock b = l.block;
		dispatch_async(l.queue, ^{ b(self, v); });
	}
}

- (void)raiseTo:(uint64_t)v
{
	{
		std::lock_guard<std::mutex> g(_m);
		if (_shm) {
			if (!_shm->raise(v))
				return;
		} else {
			if (v <= _value)
				return;
			_value = v;
		}
	}
	[self fireUpTo:v];
}

- (BOOL)waitFor:(uint64_t)value timeoutMS:(uint64_t)ms
{
	std::shared_ptr<AnaShm> s;
	{
		std::unique_lock<std::mutex> g(_m);
		s = _shm;
		if (!s) {
			if (ms == UINT64_MAX) {
				_cv.wait(g, [&] { return _value >= value || _shm; });
				if (!_shm) return YES;
				s = _shm; // became shared while waiting: go on below
			} else {
				bool ok = _cv.wait_for(g, std::chrono::milliseconds(ms), [&] { return _value >= value || _shm; });
				if (!_shm) return ok;
				s = _shm;
			}
		}
	}
	uint64_t deadline = ms == UINT64_MAX ? UINT64_MAX : clock_gettime_nsec_np(CLOCK_UPTIME_RAW) + ms * 1000000ull;
	for (;;) {
		uint64_t now = s->load();
		if (now >= value)
			return YES;
		uint64_t ns = UINT64_MAX;
		if (deadline != UINT64_MAX) {
			uint64_t t = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
			if (t >= deadline)
				return NO;
			ns = deadline - t;
		}
		if (s->ksync) { // straight to the value: one kernel wait instead of one per change
			struct anvgpu_sync_point p = {s->ksync, 0, value};
			uint32_t first = 0;
			anvgpu_sync_wait(ksyncConn(), &p, 1, false, ns, &first);
		} else
			shmWaitChange(s->v, now, ns);
	}
}
- (BOOL)waitUntilSignaledValue:(uint64_t)value timeoutMS:(uint64_t)ms { return [self waitFor:value timeoutMS:ms]; }

- (void)notifyListener:(MTLSharedEventListener *)listener atValue:(uint64_t)value block:(MTLSharedEventNotificationBlock)block
{
	dispatch_queue_t q = listener.dispatchQueue ? listener.dispatchQueue : dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0);
	uint64_t now;
	{
		std::lock_guard<std::mutex> g(_m);
		now = [self current];
		if (now < value) {
			_listeners.push_back({value, q, [block copy]});
			return;
		}
	}
	dispatch_async(q, ^{ block(self, now); }); // already reached: at once (R4.10.24)
}

- (MTLSharedEventHandle *)newSharedEventHandle
{
	std::lock_guard<std::mutex> g(_m);
	if (!_shm) {
		_shm = ksyncCreate(_value); // the kernel's, when it has shared syncs; the value moves there from now on
		for (int tries = 0; tries < 8 && !_shm; tries++) {
			char name[32]; // PSHMNAMLEN is 31
			snprintf(name, sizeof name, "/anam.%d.%08x", getpid(), arc4random());
			_shm = shmOpen(name, true, _value);
		}
		if (!_shm) {
			anaLog("newSharedEventHandle: shared memory: %s", strerror(errno));
			return nil;
		}
		[self startWatcher];
	}
	AnaSharedEventHandle *h = [AnaSharedEventHandle alloc];
	h = [h init];
	if (_shm->ksync) {
		h.anaTokenLo = _shm->token[0];
		h.anaTokenHi = _shm->token[1];
	} else
		h.anaName = @(_shm->name.c_str());
	h.anaLabel = self.label;
	return h;
}
@end
