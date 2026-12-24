/* SPDX-License-Identifier: MIT */
/* xkpi_memory.c inside the real TTM and amdgpu objects (build.py --host-driver): a buffer a program may map goes the way of the
 * first submissions. There is no GPU and no page table: buffers have no GPU address, everything around that is amdgpu's own code.
 * amdgpu_ttm.c is part of this file for its static table of TTM functions. */
#include "amdgpu_ttm.c"
#include "amdgpu_vm.h"
#include <drm/drm_exec.h>
#include <linux/dma-fence.h>
#include "../xb/xb.h"

extern int xb_host_memories;
void *xkpi_memory_of(struct amdgpu_bo *bo);
int xkpi_s_amdgpu_bo_create_user(struct amdgpu_device *adev, struct amdgpu_bo_param *bp, struct amdgpu_bo_user **out);
int xkpi_driver_memory(void);

static int bad;
#define T(c) do { if (!(c)) { printf("FAILED driver_memory.c:%d %s\n", __LINE__, #c); bad++; } } while (0)

static const char *name(struct dma_fence *f) { return ("test"); }
static const struct dma_fence_ops fence_ops = { .get_driver_name = name, .get_timeline_name = name };
static spinlock_t fence_lock;
static struct dma_fence *
fence(struct dma_resv *resv, int held)
{
	static u64 context;
	struct dma_fence *f = kzalloc(sizeof(*f), GFP_KERNEL);

	dma_fence_init(f, &fence_ops, &fence_lock, dma_fence_context_alloc(1), 1);
	if (!held)
		dma_resv_lock(resv, NULL);
	T(dma_resv_reserve_fences(resv, 1) == 0);
	dma_resv_add_fence(resv, f, DMA_RESV_USAGE_BOOKKEEP);
	if (!held)
		dma_resv_unlock(resv);
	return (f);
}

static struct amdgpu_vm *
vm_new(struct amdgpu_device *adev)
{
	struct amdgpu_vm *vm = kzalloc(sizeof(*vm), GFP_KERNEL);
	struct amdgpu_bo_param bp = { .size = PAGE_SIZE, .byte_align = PAGE_SIZE, .domain = AMDGPU_GEM_DOMAIN_CPU,
	    .type = ttm_bo_type_kernel, .bo_ptr_size = sizeof(struct amdgpu_bo) };
	struct amdgpu_bo *root;

	INIT_LIST_HEAD(&vm->evicted);
	INIT_LIST_HEAD(&vm->evicted_user);
	INIT_LIST_HEAD(&vm->relocated);
	INIT_LIST_HEAD(&vm->moved);
	INIT_LIST_HEAD(&vm->idle);
	INIT_LIST_HEAD(&vm->invalidated);
	INIT_LIST_HEAD(&vm->freed);
	INIT_LIST_HEAD(&vm->done);
	spin_lock_init(&vm->status_lock);
	mutex_init(&vm->eviction_lock);
	ttm_lru_bulk_move_init(&vm->lru_bulk_move);
	vm->last_update = dma_fence_get_stub();
	vm->generation = amdgpu_vm_generation(adev, vm);
	T(amdgpu_bo_create(adev, &bp, &root) == 0);
	vm->root.bo = root;
	return (vm);
}

/* amdgpu_gem_create_ioctl and amdgpu_gem_object_open */
static struct amdgpu_bo *
buffer(struct amdgpu_device *adev, struct amdgpu_vm *vm, int always_valid, uint64_t size, struct amdgpu_bo_va **va)
{
	struct amdgpu_bo_param bp = { .size = size, .byte_align = PAGE_SIZE, .domain = AMDGPU_GEM_DOMAIN_VRAM | AMDGPU_GEM_DOMAIN_GTT,
	    .preferred_domain = AMDGPU_GEM_DOMAIN_VRAM | AMDGPU_GEM_DOMAIN_GTT, .type = ttm_bo_type_device,
	    .flags = AMDGPU_GEM_CREATE_CPU_ACCESS_REQUIRED | (always_valid ? AMDGPU_GEM_CREATE_VM_ALWAYS_VALID : 0) };
	struct amdgpu_bo_user *u = NULL;
	struct amdgpu_bo *bo;

	T(amdgpu_bo_reserve(vm->root.bo, false) == 0);
	if (always_valid)
		bp.resv = vm->root.bo->tbo.base.resv;
	T(xkpi_s_amdgpu_bo_create_user(adev, &bp, &u) == 0);
	bo = &u->bo;
	if (always_valid)
		bo->parent = amdgpu_bo_ref(vm->root.bo);
	else
		T(amdgpu_bo_reserve(bo, false) == 0);
	*va = amdgpu_vm_bo_add(adev, vm, bo);
	if (!always_valid)
		amdgpu_bo_unreserve(bo);
	amdgpu_bo_unreserve(vm->root.bo);
	T(xkpi_memory_of(bo) != NULL && amdgpu_vm_is_bo_always_valid(vm, bo) == always_valid);
	return (bo);
}

/* amdgpu_gem_object_close */
static void
closed(struct amdgpu_device *adev, struct amdgpu_vm *vm, struct amdgpu_bo *bo, struct amdgpu_bo_va *va)
{
	int own = !amdgpu_vm_is_bo_always_valid(vm, bo);

	T(amdgpu_bo_reserve(vm->root.bo, false) == 0);
	if (own)
		T(amdgpu_bo_reserve(bo, false) == 0);
	amdgpu_vm_bo_del(adev, va);
	if (own)
		amdgpu_bo_unreserve(bo);
	amdgpu_bo_unreserve(vm->root.bo);
}

static int
validate(void *arg, struct amdgpu_bo *bo)	/* amdgpu_cs_bo_validate without its budget */
{
	struct ttm_operation_ctx ctx = { .interruptible = true, .resv = bo->tbo.base.resv };

	if (bo->tbo.type == ttm_bo_type_kernel)
		return (0);
	amdgpu_bo_placement_from_domain(bo, bo->preferred_domains);
	return (ttm_bo_validate(&bo->tbo, &bo->placement, &ctx));
}

/* amdgpu_cs_parser_bos and amdgpu_cs_vm_handling: uf is the fence buffer, locked but in no list of the submission */
static void
submit(struct amdgpu_device *adev, struct amdgpu_vm *vm, struct amdgpu_bo *uf)
{
	struct drm_exec exec;
	struct drm_gem_object *obj;
	unsigned long i;
	int r = 0;

	drm_exec_init(&exec, DRM_EXEC_INTERRUPTIBLE_WAIT | DRM_EXEC_IGNORE_DUPLICATES, 0);
	drm_exec_until_all_locked(&exec) {
		r = drm_exec_prepare_obj(&exec, &vm->root.bo->tbo.base, 2);
		drm_exec_retry_on_contention(&exec);
		if (r == 0)
			r = drm_exec_prepare_obj(&exec, &uf->tbo.base, 2);
		drm_exec_retry_on_contention(&exec);
	}
	T(r == 0);
	T(amdgpu_vm_validate(adev, vm, NULL, validate, NULL) == 0);
	drm_exec_for_each_locked_object(&exec, i, obj)
		T(validate(NULL, gem_to_amdgpu_bo(obj)) == 0);
	T(amdgpu_vm_handle_moved(adev, vm, &exec.ticket) == 0);
	T(list_empty(&vm->evicted) && list_empty(&vm->moved) && list_empty(&vm->invalidated));
	drm_exec_fini(&exec);
}

/* in GTT, and the GPU gets the very pages the program maps */
static void
in_gtt(struct amdgpu_bo *bo)
{
	unsigned int i, n = bo->tbo.ttm->num_pages, wrong = 0;
	uint64_t *runs = kcalloc(n, 2 * sizeof(*runs), GFP_KERNEL);

	T(bo->tbo.resource != NULL && bo->tbo.resource->mem_type == TTM_PL_TT);
	xb_memory_runs(xkpi_memory_of(bo), (uint64_t)n * PAGE_SIZE, runs);
	for (i = 0; i < n; i++)
		wrong += bo->tbo.ttm->dma_address[i] != runs[0] + i * PAGE_SIZE;	/* xb_host.c: one stretch */
	T(wrong == 0);
	kfree(runs);
}

static int
gone(int left)	/* the end may run in a worker */
{
	int i;

	for (i = 0; i < 100 && xb_host_memories != left; i++)
		msleep(10);
	return (xb_host_memories == left);
}

int
xkpi_driver_memory(void)
{
	static const struct drm_driver drm = { .driver_features = DRIVER_GEM };
	struct amdgpu_device *adev = kvzalloc(sizeof(*adev), GFP_KERNEL);
	struct drm_vma_offset_manager *offsets = kzalloc(sizeof(*offsets), GFP_KERNEL);
	struct amdgpu_bo *own, *shared;
	struct amdgpu_bo_va *own_va, *shared_va;
	struct dma_fence *f1, *f2;
	struct dma_resv *resv;
	struct amdgpu_vm *vm;

	spin_lock_init(&fence_lock);
	spin_lock_init(&adev->mm_stats.lock);
	drm_vma_offset_manager_init(offsets, DRM_FILE_PAGE_OFFSET_START, DRM_FILE_PAGE_OFFSET_SIZE);
	adev_to_drm(adev)->vma_offset_manager = offsets;
	adev_to_drm(adev)->driver = &drm;
	adev->gmc.gart_size = 512ull << 20;
	T(ttm_device_init(&adev->mman.bdev, &amdgpu_bo_driver, NULL, NULL, offsets, false, false) == 0);
	T(amdgpu_gtt_mgr_init(adev, 1ull << 30) == 0);

	/* the first submission, with the fence buffer nobody lists; then again after both were pushed out of GTT */
	vm = vm_new(adev);
	own = buffer(adev, vm, 0, PAGE_SIZE, &own_va);
	shared = buffer(adev, vm, 1, 5 * PAGE_SIZE, &shared_va);
	T(xb_host_memories == 2);
	submit(adev, vm, own);
	in_gtt(own);
	in_gtt(shared);
	T(ttm_resource_manager_evict_all(&adev->mman.bdev, ttm_manager_type(&adev->mman.bdev, TTM_PL_TT)) == 0);
	T(own->tbo.resource->mem_type == TTM_PL_SYSTEM && shared->tbo.resource->mem_type == TTM_PL_SYSTEM);
	submit(adev, vm, own);
	in_gtt(own);
	in_gtt(shared);
	printf("driver memory: submissions done\n");

	/* a buffer of a busy address space ends with the work that was there, not with all that comes later */
	resv = vm->root.bo->tbo.base.resv;
	f1 = fence(resv, 0);
	closed(adev, vm, shared, shared_va);
	amdgpu_bo_unref(&shared);
	f2 = fence(resv, 0);
	msleep(50);
	T(xb_host_memories == 2);	/* the GPU may still use it */
	dma_fence_signal(f1);
	T(gone(1));
	dma_fence_signal(f2);
	T(gone(1));
	closed(adev, vm, own, own_va);
	amdgpu_bo_unref(&own);
	T(gone(0));
	printf("driver memory: ends before the address space done\n");

	/* the address space goes first, once idle, once with work left */
	for (int busy = 0; busy < 2; busy++) {
		shared = buffer(adev, vm, 1, 3 * PAGE_SIZE, &shared_va);
		submit(adev, vm, shared);
		closed(adev, vm, shared, shared_va);
		f1 = busy ? fence(vm->root.bo->tbo.base.resv, 0) : NULL;
		amdgpu_bo_unref(&vm->root.bo);
		T(xb_host_memories == 1);
		amdgpu_bo_unref(&shared);
		if (busy) {
			msleep(50);
			T(xb_host_memories == 1);
			dma_fence_signal(f1);
		}
		T(gone(0));
		vm = vm_new(adev);
	}
	amdgpu_bo_unref(&vm->root.bo);
	msleep(50);
	T(ttm_resource_manager_usage(ttm_manager_type(&adev->mman.bdev, TTM_PL_TT)) == 0);
	printf("driver memory: %s\n", bad ? "FAILED" : "ok");
	return (bad);
}
