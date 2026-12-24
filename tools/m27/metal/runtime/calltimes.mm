// SPDX-License-Identifier: MIT
// calltimes.mm: debug timing of every Objective-C method this layer defines (plist CallTimes = 1). Each method's IMP is
// replaced by a small stub that notes the time and the caller's return address, puts its own exit stub in the return
// slot and jumps to the real IMP with all argument registers untouched; the exit stub notes the end and returns to the
// caller. Swapping the return address instead of calling the IMP keeps stack arguments where the method expects them,
// so one stub serves every signature. Only for measurements: an exception thrown through a timed method would not
// unwind past its exit stub, and the stubs cost about a hundred nanoseconds a call (logged at start).
// ANATHEMA_METAL_CALLS=1 (environment, test programs) uses the same stubs to log every call with its nesting, what it
// returned and every object method that gave nil, and covers what our classes inherit from Metal's own too.
#import <Foundation/Foundation.h>
#include <objc/runtime.h>
#include <mach/mach_time.h>
#include <dlfcn.h>
#include <algorithm>
#include <atomic>
#include <cstring>
#include <stdio.h>
#include <vector>
#include "calltimes.h"
#include "vk.h"

static constexpr uint32_t kStubs = 4096, kDepth = 128;

extern "C" char ana_tr_stubs[], ana_tr_exit_stub[];
extern "C" IMP ana_tr_enter(uint32_t id, uint64_t *slot);
extern "C" uint64_t ana_tr_exit(uint64_t rax);

// stub i: r11d = i, then the common entry. 16 bytes apart, so stub i is at ana_tr_stubs + 16 * i.
// entry: rsp + 8 is the 16-aligned frame base; all argument registers (rdi..r9, rax for varargs, r10, xmm0-7) are kept.
// exit: reached by the IMP's ret (rsp 16-aligned); keeps the return registers rax, rdx, xmm0, xmm1.
__asm__(".text\n"
        ".p2align 4\n"
        ".private_extern _ana_tr_stubs\n"
        "_ana_tr_stubs:\n"
        ".set ana_i, 0\n"
        ".rept 4096\n"
        ".p2align 4\n"
        "movl $ana_i, %r11d\n"
        "jmp Lana_tr_common\n"
        ".set ana_i, ana_i + 1\n"
        ".endr\n"
        ".p2align 4\n"
        "Lana_tr_common:\n"
        "pushq %rbp\n"
        "movq %rsp, %rbp\n"
        "subq $192, %rsp\n"
        "movq %rdi, 0(%rsp)\n"
        "movq %rsi, 8(%rsp)\n"
        "movq %rdx, 16(%rsp)\n"
        "movq %rcx, 24(%rsp)\n"
        "movq %r8, 32(%rsp)\n"
        "movq %r9, 40(%rsp)\n"
        "movq %rax, 48(%rsp)\n"
        "movq %r10, 56(%rsp)\n"
        "movdqu %xmm0, 64(%rsp)\n"
        "movdqu %xmm1, 80(%rsp)\n"
        "movdqu %xmm2, 96(%rsp)\n"
        "movdqu %xmm3, 112(%rsp)\n"
        "movdqu %xmm4, 128(%rsp)\n"
        "movdqu %xmm5, 144(%rsp)\n"
        "movdqu %xmm6, 160(%rsp)\n"
        "movdqu %xmm7, 176(%rsp)\n"
        "movl %r11d, %edi\n"
        "leaq 8(%rbp), %rsi\n"
        "call _ana_tr_enter\n"
        "movq %rax, %r11\n"
        "movq 0(%rsp), %rdi\n"
        "movq 8(%rsp), %rsi\n"
        "movq 16(%rsp), %rdx\n"
        "movq 24(%rsp), %rcx\n"
        "movq 32(%rsp), %r8\n"
        "movq 40(%rsp), %r9\n"
        "movq 48(%rsp), %rax\n"
        "movq 56(%rsp), %r10\n"
        "movdqu 64(%rsp), %xmm0\n"
        "movdqu 80(%rsp), %xmm1\n"
        "movdqu 96(%rsp), %xmm2\n"
        "movdqu 112(%rsp), %xmm3\n"
        "movdqu 128(%rsp), %xmm4\n"
        "movdqu 144(%rsp), %xmm5\n"
        "movdqu 160(%rsp), %xmm6\n"
        "movdqu 176(%rsp), %xmm7\n"
        "leave\n"
        "jmpq *%r11\n"
        ".p2align 4\n"
        ".private_extern _ana_tr_exit_stub\n"
        "_ana_tr_exit_stub:\n"
        "subq $80, %rsp\n"
        "movq %rax, 0(%rsp)\n"
        "movq %rdx, 8(%rsp)\n"
        "movdqu %xmm0, 16(%rsp)\n"
        "movdqu %xmm1, 32(%rsp)\n"
        "movq %rax, %rdi\n"
        "call _ana_tr_exit\n"
        "movq %rax, 72(%rsp)\n"
        "movq 0(%rsp), %rax\n"
        "movq 8(%rsp), %rdx\n"
        "movdqu 16(%rsp), %xmm0\n"
        "movdqu 32(%rsp), %xmm1\n"
        "addq $72, %rsp\n"
        "ret\n");

struct AnaCallThread {
	struct Frame {
		uint64_t ret, t0;
		uint32_t id;
	};
	Frame st[kDepth];
	uint32_t depth = 0;
	std::atomic<uint64_t> in{0}, curStart{0}; // ticks in finished outermost calls; start of the one running (0: none)
	std::atomic<uint32_t> calls{0};
	uint64_t lastExit = 0, maxGap = 0, maxGapDone = UINT64_MAX;
};

bool gCallTimes, gLogCalls;
static IMP gImp[kStubs];
static const char *gName[kStubs];
static bool gObj[kStubs]; // returns an object

static std::atomic<uint64_t> gAll[kStubs], gOutN[kStubs], gOutT[kStubs];
static std::atomic<uint64_t> gLastDone{0};
static thread_local AnaCallThread *tl;
static double gTick; // seconds per mach tick

static inline AnaCallThread *self_thread()
{
	if (!tl) tl = new AnaCallThread; // never freed: a command buffer may still point at it after its thread ended
	return tl;
}

extern "C" __attribute__((used, visibility("hidden"))) IMP ana_tr_enter(uint32_t id, uint64_t *slot)
{
	AnaCallThread *t = self_thread();
	gAll[id].fetch_add(1, std::memory_order_relaxed);
	if (t->depth >= kDepth) return gImp[id]; // too deep: not timed, the return slot stays as it is
	const uint64_t now = mach_absolute_time();
	if (t->depth == 0) {
		if (t->lastExit && now - t->lastExit > t->maxGap) {
			t->maxGap = now - t->lastExit;
			const uint64_t d = gLastDone.load(std::memory_order_relaxed);
			t->maxGapDone = d >= t->lastExit && d <= now ? now - d : UINT64_MAX;
		}
		t->curStart.store(now, std::memory_order_relaxed);
		t->calls.fetch_add(1, std::memory_order_relaxed);
	}
	if (gLogCalls) {
		Dl_info by = {};
		dladdr((void *)*slot, &by);
		const char *file = by.dli_fname && strrchr(by.dli_fname, '/') ? strrchr(by.dli_fname, '/') + 1 : "?";
		anaLog("call %*s%s < %s %s", t->depth * 2, "", gName[id], file, by.dli_sname ?: "");
	}
	t->st[t->depth++] = {*slot, now, id};
	*slot = (uint64_t)ana_tr_exit_stub;
	return gImp[id];
}

extern "C" __attribute__((used, visibility("hidden"))) uint64_t ana_tr_exit(uint64_t rax)
{
	AnaCallThread *t = tl;
	const AnaCallThread::Frame f = t->st[--t->depth];
	if (gLogCalls && (gObj[f.id] || rax))
		anaLog("call %*s%s %s 0x%llx", t->depth * 2, "", gObj[f.id] && !rax ? "NIL from" : "=", gName[f.id], (unsigned long long)rax);
	if (t->depth == 0) {
		const uint64_t now = mach_absolute_time(), d = now - f.t0;
		t->in.fetch_add(d, std::memory_order_relaxed);
		t->curStart.store(0, std::memory_order_relaxed);
		t->lastExit = now;
		gOutN[f.id].fetch_add(1, std::memory_order_relaxed);
		gOutT[f.id].fetch_add(d, std::memory_order_relaxed);
	}
	return f.ret;
}

static uint64_t inNow(AnaCallThread *t, uint64_t now)
{
	const uint64_t s = t->curStart.load(std::memory_order_relaxed);
	return t->in.load(std::memory_order_relaxed) + (s && now > s ? now - s : 0);
}

AnaCallMark anaCallMark()
{
	AnaCallThread *t = self_thread();
	t->maxGap = 0;
	t->maxGapDone = UINT64_MAX;
	return {t, inNow(t, mach_absolute_time()), t->calls.load(std::memory_order_relaxed)};
}

AnaCallSpan anaCallSpan(const AnaCallMark &m)
{
	AnaCallSpan s;
	if (!m.t) return s;
	AnaCallThread *t = m.t;
	s.otherThread = t != tl;
	s.in = (inNow(t, mach_absolute_time()) - m.in) * gTick;
	s.calls = t->calls.load(std::memory_order_relaxed) - m.calls;
	if (!s.otherThread) { // the gap fields belong to the thread that runs them
		s.gap = t->maxGap * gTick;
		s.gapAfterDone = t->maxGapDone == UINT64_MAX ? -1 : t->maxGapDone * gTick;
	}
	return s;
}

static constexpr int kSteps = 64;
static const char *gStepName[kSteps];
static std::atomic<int> gSteps{0};
static std::atomic<uint64_t> gStepN[kSteps], gStepT[kSteps], gStepMax[kSteps];

int anaStepId(const char *name)
{
	int i = gSteps++;
	if (i >= kSteps) return kSteps - 1;
	gStepName[i] = name;
	return i;
}
uint64_t anaStepNow() { return mach_absolute_time(); }
void anaStepAdd(int id, uint64_t t0)
{
	const uint64_t d = mach_absolute_time() - t0;
	gStepN[id].fetch_add(1, std::memory_order_relaxed);
	gStepT[id].fetch_add(d, std::memory_order_relaxed);
	uint64_t m = gStepMax[id].load(std::memory_order_relaxed);
	while (d > m && !gStepMax[id].compare_exchange_weak(m, d)) {}
}

void anaCallDone() { gLastDone.store(mach_absolute_time(), std::memory_order_relaxed); }

void anaCallReport(double seconds)
{
	struct Row {
		uint32_t id;
		uint64_t n, t, all;
	};
	std::vector<Row> rows;
	uint64_t total = 0, all = 0;
	for (uint32_t i = 0; i < kStubs && gName[i]; i++) {
		Row r{i, gOutN[i].exchange(0), gOutT[i].exchange(0), gAll[i].exchange(0)};
		total += r.t;
		all += r.all;
		if (r.n) rows.push_back(r);
	}
	std::sort(rows.begin(), rows.end(), [](const Row &a, const Row &b) { return a.t > b.t; });
	anaLog("call times: %.0f ms inside the layer in %.1f s, all threads; %llu calls (nested included)", total * gTick * 1000, seconds,
	       (unsigned long long)all);
	for (size_t k = 0; k < rows.size() && k < 14; k++)
		anaLog("call times:   %8.2f ms %7llu calls %8.1f us each  %s", rows[k].t * gTick * 1000, (unsigned long long)rows[k].n,
		       rows[k].t * gTick * 1e6 / rows[k].n, gName[rows[k].id]);
	for (int i = 0; i < std::min<int>(gSteps.load(), kSteps); i++) {
		const uint64_t n = gStepN[i].exchange(0), t = gStepT[i].exchange(0), m = gStepMax[i].exchange(0);
		if (n)
			anaLog("call times: step %-34s %8.2f ms %6llu times %8.1f us each, worst %.1f ms", gStepName[i], t * gTick * 1000,
			       (unsigned long long)n, t * gTick * 1e6 / n, m * gTick * 1000);
	}
}

// the stubs' own cost: a method of this file timed with and without its stub
@interface AnaCallProbe : NSObject
- (uintptr_t)nop:(uintptr_t)x;
@end
@implementation AnaCallProbe
- (uintptr_t)nop:(uintptr_t)x { return x + 1; }
@end

static double probe(AnaCallProbe *p)
{
	uintptr_t x = 0;
	const uint64_t t0 = mach_absolute_time();
	for (int i = 0; i < 20000; i++)
		x = [p nop:x];
	const uint64_t t1 = mach_absolute_time();
	return x == 20000 ? (t1 - t0) * gTick / 20000 : -1;
}

__attribute__((constructor)) static void anaCallTimesInit(void)
{
	NSDictionary *pl = [NSDictionary dictionaryWithContentsOfFile:@"/Library/Preferences/net.summyt.anathema.metal.plist"];
	gLogCalls = getenv("ANATHEMA_METAL_CALLS");
	if (!gLogCalls && (![pl[@"CallTimes"] isKindOfClass:[NSNumber class]] || ![pl[@"CallTimes"] boolValue])) return;
	mach_timebase_info_data_t tb;
	mach_timebase_info(&tb);
	gTick = (double)tb.numer / tb.denom / 1e9;
	Dl_info di;
	if (!dladdr((void *)&anaCallTimesInit, &di) || !di.dli_fname) return;
	static const char *const skip[] = {"retain", "release", "autorelease", "retainCount", "_tryRetain", "_isDeallocating",
	                                   "allowsWeakReference", "retainWeakReference", ".cxx_destruct", ".cxx_construct", "load",
	                                   "initialize", "forwardInvocation:", "methodSignatureForSelector:", "forwardingTargetForSelector:",
	                                   "respondsToSelector:", "resolveInstanceMethod:", "resolveClassMethod:",
	                                   "doesNotRecognizeSelector:", "isProxy", "class"};
	AnaCallProbe *p = [AnaCallProbe new];
	const double bare = probe(p);
	unsigned nc = 0;
	uint32_t n = 0;
	const char **names = objc_copyClassNamesForImage(di.dli_fname, &nc);
	auto skipped = [&](const char *sel) { return std::any_of(std::begin(skip), std::end(skip), [&](const char *s) { return !strcmp(s, sel); }); };
	auto add = [&](Class shown, char kind, Method m) {
		char *name = nullptr, type[8] = {};
		asprintf(&name, "%c[%s %s]", kind, class_getName(shown), sel_getName(method_getName(m)));
		method_getReturnType(m, type, sizeof type);
		gName[n] = name;
		gObj[n] = type[0] == '@';
		gImp[n] = method_getImplementation(m);
		return (IMP)(ana_tr_stubs + 16 * n++);
	};
	for (unsigned c = 0; c < nc; c++) {
		Class cls = objc_getClass(names[c]);
		if (!cls) continue;
		Class ks[2] = {cls, object_getClass(cls)};
		for (Class k : ks) {
			unsigned nm = 0;
			Method *ms = class_copyMethodList(k, &nm);
			for (unsigned j = 0; j < nm && n < kStubs; j++) {
				if (!skipped(sel_getName(method_getName(ms[j])))) method_setImplementation(ms[j], add(cls, k == cls ? '-' : '+', ms[j]));
			}
			free(ms);
		}
		// what we inherit: our own copy of the method in our class, so that Apple's class stays as it is
		for (Class k = class_getSuperclass(cls); gLogCalls && k && strstr(class_getName(k), "MTL"); k = class_getSuperclass(k)) {
			unsigned nm = 0;
			Method *ms = class_copyMethodList(k, &nm), own;
			for (unsigned j = 0; j < nm && n < kStubs; j++) {
				SEL sel = method_getName(ms[j]);
				own = class_getInstanceMethod(cls, sel);
				if (own == ms[j] && !skipped(sel_getName(sel))) class_addMethod(cls, sel, add(k, '-', ms[j]), method_getTypeEncoding(ms[j]));
			}
			free(ms);
		}
	}
	free(names);
	gCallTimes = true;
	const double timed = probe(p);
	anaLog("call times: on, %u methods of %u classes timed (%u stubs); a call costs %.0f ns bare, %.0f ns timed, in %s", n, nc, kStubs,
	       bare * 1e9, timed * 1e9, getprogname());
	anaCallReport(0); // the probe's calls do not count
	if (tl) {
		tl->maxGap = 0;
		tl->lastExit = 0;
	}
}
