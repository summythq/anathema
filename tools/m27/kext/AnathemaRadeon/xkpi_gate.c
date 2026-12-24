/* SPDX-License-Identifier: MIT */
/* The way from user space to amdgpu (radeonapps=1, only after a stage that brought up graphics and copy engines): the kext's
 * IOUserClient (AnathemaRadeon.cpp) calls these functions on the client's own thread. Each connection is a drm_file on the render
 * minor, and the ioctls are amdgpu's own (amdgpu_drm_ioctl), so nothing of the driver is written again here. What differs from
 * Linux:
 *  - the argument is a kernel copy, reached through linuxkpi's ioctl buffer (bsd_ioctl_data), so what the rules checked
 *    (xkpi_gate.h) is what amdgpu reads; pointers inside it go through copyin/copyout to the calling task;
 *  - a program's own memory becomes a buffer by xkpi_memory_import, not by amdgpu's USERPTR;
 *  - what a program can map is never amdgpu's own memory (xkpi_memory.c). */
#include "amdgpu.h"
#include "amdgpu_object.h"
#include "amdgpu_ring.h"
#include "amdgpu_ttm.h"
#include <drm/drm_drv.h>
#include <drm/drm_file.h>
#include <drm/drm_ioctl.h>
#include <drm/drm_vma_manager.h>
#include <drm/ttm/ttm_tt.h>
#include "xb/xb.h"
#include "xkpi_gate.h"
#include "user/AnathemaRadeonUser.h"

/* the rules' numbers against the headers */
/* linux_compat.c's: a "user" pointer from here on is an offset into bsd_ioctl_data */
#define LINUX_IOCTL_MIN_PTR 0x10000UL

#define NR(cmd) ((cmd) & 0xff)
CTASSERT(NR(DRM_IOCTL_AMDGPU_GEM_WAIT_IDLE) == 0x47 && offsetof(union drm_amdgpu_gem_wait_idle, in.timeout) == 8);
CTASSERT(NR(DRM_IOCTL_AMDGPU_WAIT_CS) == 0x49 && offsetof(union drm_amdgpu_wait_cs, in.timeout) == 8);
CTASSERT(NR(DRM_IOCTL_AMDGPU_WAIT_FENCES) == 0x52 && offsetof(union drm_amdgpu_wait_fences, in.timeout_ns) == 16);
CTASSERT(NR(DRM_IOCTL_AMDGPU_FENCE_TO_HANDLE) == 0x54 && offsetof(union drm_amdgpu_fence_to_handle, in.what) == 24);
CTASSERT(AMDGPU_FENCE_TO_HANDLE_GET_SYNCOBJ == 0);
CTASSERT(AMDGPU_GEM_OP_GET_GEM_CREATE_INFO == 0 && offsetof(struct drm_amdgpu_gem_op, op) == 4);
CTASSERT(NR(DRM_IOCTL_AMDGPU_CTX) == 0x42 && offsetof(union drm_amdgpu_ctx, in.op) == 0);
CTASSERT(AMDGPU_CTX_OP_GET_STABLE_PSTATE == XKG_CTX_LAST_OP && AMDGPU_CTX_OP_SET_STABLE_PSTATE == XKG_CTX_LAST_OP + 1);
CTASSERT(NR(DRM_IOCTL_SYNCOBJ_WAIT) == 0xc3 && offsetof(struct drm_syncobj_wait, timeout_nsec) == 8);
CTASSERT(NR(DRM_IOCTL_SYNCOBJ_TIMELINE_WAIT) == 0xca && offsetof(struct drm_syncobj_timeline_wait, timeout_nsec) == 16);
CTASSERT(NR(DRM_IOCTL_GET_CAP) == 0x0c && NR(DRM_IOCTL_GEM_CLOSE) == 0x09);
CTASSERT(NR(DRM_IOCTL_AMDGPU_VM) == 0x53 && NR(DRM_IOCTL_AMDGPU_GEM_OP) == 0x50 && NR(DRM_IOCTL_AMDGPU_GEM_VA) == 0x48);

struct umap {
	struct list_head link;
	struct amdgpu_bo *bo;	/* a reference */
	uint64_t addr;
	void *handle;		/* the IOMemoryMap */
};

struct client {
	struct file filp;	/* private_data: the drm_file */
	struct drm_device *ddev;
	struct mutex lock;	/* maps */
	struct list_head maps;
};

int drm_open_helper(struct file *filp, struct drm_minor *minor);	/* drm_file.c, declared in DRM's own drm_internal.h */

static struct drm_device *gate_dev;

/* xkpi_memory.c */
void *xkpi_memory_of(struct amdgpu_bo *bo);
int xkpi_memory_import(struct drm_device *ddev, struct drm_file *file, void *memory, uint64_t size, uint32_t *handle);

void xkpi_thread_release(void);

/* after the stage: 1 when the gate is open. Graphics, compute and copy rings must have passed their tests. */
int xkpi_gate_enable(struct amdgpu_device *adev);
int
xkpi_gate_enable(struct amdgpu_device *adev)
{
	struct drm_device *ddev = adev_to_drm(adev);
	int i, gfx = 0, sdma = 0;

	for (i = 0; i < adev->num_rings; i++) {
		struct amdgpu_ring *r = adev->rings[i];

		if (r == NULL || !r->sched.ready)
			continue;
		gfx += r->funcs->type == AMDGPU_RING_TYPE_GFX;
		sdma += r->funcs->type == AMDGPU_RING_TYPE_SDMA;
	}
	if (!adev->accel_working || gfx == 0 || sdma == 0 || ddev->render == NULL) {
		printf("AnathemaRadeon: gate stays shut: accel %d, graphics rings ready %d, copy rings ready %d, render node %d\n",
		    adev->accel_working, gfx, sdma, ddev->render != NULL);
		return (0);
	}
	smp_store_release(&gate_dev, ddev);
	printf("AnathemaRadeon: gate open for programs (ABI %d)\n", ANRADEON_ABI);
	return (1);
}

int xkpi_gate_open(void **out);
int
xkpi_gate_open(void **out)
{
	struct drm_device *ddev = smp_load_acquire(&gate_dev);
	struct client *c;
	int r;

	if (ddev == NULL)
		return (ENXIO);
	c = kzalloc(sizeof(*c), GFP_KERNEL);
	if (c == NULL)
		return (ENOMEM);
	c->ddev = ddev;
	mutex_init(&c->lock);
	INIT_LIST_HEAD(&c->maps);
	c->filp.f_op = ddev->driver->fops;
	c->filp.f_flags = O_RDWR;
	/* drm_open without the device node: what drm_release undoes */
	drm_dev_get(ddev);
	atomic_inc(&ddev->open_count);
	r = drm_open_helper(&c->filp, ddev->render);
	if (r != 0) {
		atomic_dec(&ddev->open_count);
		drm_dev_put(ddev);
		mutex_destroy(&c->lock);
		kfree(c);
		return (-r);
	}
	/* drm_file_update_pid would take every change of the calling thread (a pid in linuxkpi) for a new owner, and wait for a grace
	 * period each time. A render client has no master, so this flag does nothing else. */
	((struct drm_file *)c->filp.private_data)->was_master = true;
	*out = c;
	return (0);
}

static void
umap_drop(struct umap *m)
{
	xb_user_unmap(m->handle);
	drm_gem_object_put(&m->bo->tbo.base);
	kfree(m);
}

void xkpi_gate_close(void *cookie);
void
xkpi_gate_close(void *cookie)
{
	struct client *c = cookie;
	struct umap *m, *n;

	list_for_each_entry_safe(m, n, &c->maps, link) {
		list_del(&m->link);
		umap_drop(m);
	}
	drm_release(NULL, &c->filp);
	mutex_destroy(&c->lock);
	kfree(c);
}


/* data: a kernel copy of the argument, IOCPARM_LEN(cmd) bytes, written back by the caller. Returns a positive errno. */
int xkpi_gate_ioctl(void *cookie, unsigned int cmd, void *data);
static unsigned int refused_logged;

/* true the first time this command fails this way */
static int
first_time(unsigned int cmd, long r)
{
	static struct { unsigned int cmd; long r; } seen[32];
	static unsigned int n;
	unsigned int i;

	for (i = 0; i < n; i++)
		if (seen[i].cmd == cmd && seen[i].r == r)
			return (0);
	if (n == 32)
		return (0);
	seen[n].cmd = cmd;
	seen[n++].r = r;
	return (1);
}

int
xkpi_gate_ioctl(void *cookie, unsigned int cmd, void *data)
{
	struct client *c = cookie;
	struct task_struct *t = current;
	long r;

	if (!xkg_check(cmd, data, IOCPARM_LEN(cmd), xb_uptime_ns(), ANRADEON_WAIT_NS)) {
		if (refused_logged++ < 16)
			printf("AnathemaRadeon: gate: ioctl %#x refused\n", cmd);
		return (EOPNOTSUPP);
	}
	t->bsd_ioctl_data = data;
	t->bsd_ioctl_len = IOCPARM_LEN(cmd);
	r = c->filp.f_op->unlocked_ioctl(&c->filp, cmd, LINUX_IOCTL_MIN_PTR);
	t->bsd_ioctl_data = NULL;
	t->bsd_ioctl_len = 0;
	if (r == -ERESTARTSYS)
		return (EINTR);
	if (r < 0 && r != -ETIME && first_time(cmd, r))	/* each way of failing once: repeats must not hide a new one */
		printf("AnathemaRadeon: gate: ioctl %#x failed: %ld\n", cmd, r);
	return (r < 0 ? (int)-r : 0);
}

/* memory: wired pages of the calling program. Takes it over when it returns 0, else a positive errno. */
int xkpi_gate_import(void *cookie, void *memory, uint64_t size, uint32_t *handle);
int
xkpi_gate_import(void *cookie, void *memory, uint64_t size, uint32_t *handle)
{
	struct client *c = cookie;

	return (xkpi_memory_import(c->ddev, c->filp.private_data, memory, size, handle));
}

static struct amdgpu_bo *
bo_at(struct client *c, uint64_t offset, uint64_t size)
{
	struct drm_vma_offset_manager *mgr = c->ddev->vma_offset_manager;
	struct drm_gem_object *obj = NULL;
	struct drm_vma_offset_node *node;

	drm_vma_offset_lock_lookup(mgr);
	node = drm_vma_offset_exact_lookup_locked(mgr, offset >> PAGE_SHIFT, size >> PAGE_SHIFT);
	if (node != NULL) {
		obj = container_of(node, struct drm_gem_object, vma_node);
		if (!kref_get_unless_zero(&obj->refcount))
			obj = NULL;
	}
	drm_vma_offset_unlock_lookup(mgr);
	if (obj == NULL)
		return (NULL);
	if (!drm_vma_node_is_allowed(&obj->vma_node, c->filp.private_data)) {
		drm_gem_object_put(obj);
		return (NULL);
	}
	return (gem_to_amdgpu_bo(obj));
}

/* task: the caller's task_t, for the bridge. Returns a positive errno. */
int xkpi_gate_mmap(void *cookie, void *task, uint64_t offset, uint64_t size, uint64_t fixed, uint64_t *addr);
int
xkpi_gate_mmap(void *cookie, void *task, uint64_t offset, uint64_t size, uint64_t fixed, uint64_t *addr)
{
	struct client *c = cookie;
	struct amdgpu_bo *bo;
	struct umap *m;
	void *memory;

	if (size == 0 || ((offset | size | fixed) & (PAGE_SIZE - 1)) != 0) {	/* linuxkpi's PAGE_MASK is Linux's, the inverse */
		printf("AnathemaRadeon: gate: mmap: bad request: %#llx bytes at %#llx, address %#llx\n",
		    (unsigned long long)size, (unsigned long long)offset, (unsigned long long)fixed);
		return (EINVAL);
	}
	bo = bo_at(c, offset, size);
	if (bo == NULL) {
		printf("AnathemaRadeon: gate: mmap: no buffer of %#llx bytes at %#llx\n", (unsigned long long)size,
		    (unsigned long long)offset);
		return (EINVAL);
	}
	memory = xkpi_memory_of(bo);
	if (memory == NULL || size > bo->tbo.base.size) {
		printf("AnathemaRadeon: gate: mmap: buffer of %#llx bytes (flags %#llx) is not for the processor\n",
		    (unsigned long long)bo->tbo.base.size, (unsigned long long)bo->flags);
		drm_gem_object_put(&bo->tbo.base);
		return (EPERM);
	}
	m = kzalloc(sizeof(*m), GFP_KERNEL);
	if (m != NULL)
		m->handle = xb_user_map(task, memory, size, fixed, &m->addr);
	if (m == NULL || m->handle == NULL) {
		printf("AnathemaRadeon: gate: mmap: %#llx bytes could not be mapped into the program\n", (unsigned long long)size);
		kfree(m);
		drm_gem_object_put(&bo->tbo.base);
		return (ENOMEM);
	}
	m->bo = bo;
	mutex_lock(&c->lock);
	list_add(&m->link, &c->maps);
	mutex_unlock(&c->lock);
	*addr = m->addr;
	return (0);
}

int xkpi_gate_munmap(void *cookie, uint64_t addr);
int
xkpi_gate_munmap(void *cookie, uint64_t addr)
{
	struct client *c = cookie;
	struct umap *m, *found = NULL;

	mutex_lock(&c->lock);
	list_for_each_entry(m, &c->maps, link)
		if (m->addr == addr) {
			found = m;
			list_del(&m->link);
			break;
		}
	mutex_unlock(&c->lock);
	if (found == NULL)
		return (EINVAL);
	umap_drop(found);
	return (0);
}
