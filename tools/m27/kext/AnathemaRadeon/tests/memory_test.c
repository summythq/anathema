/* SPDX-License-Identifier: MIT */
/* host test of xkpi_memory.c: what a program may map outlives its buffer in every order, and nothing of amdgpu's is ever shown.
 * amdgpu is a stand-in here, memory is xb_host.c's (memfd). clang -Ixb -o memory_test tests/memory_test.c xb/xb_host.c -lpthread */
#define _GNU_SOURCE
#include <errno.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/wait.h>
#include <unistd.h>

#define XKPI_MEMORY_TEST
#define PAGE_SIZE 4096ul
#define GFP_KERNEL 0
#define roundup(x, y) (((x) + (y) - 1) / (y) * (y))
#define container_of(p, t, m) ((t *)((char *)(p) - offsetof(t, m)))
#define AMDGPU_GEM_DOMAIN_CPU 1
#define AMDGPU_GEM_DOMAIN_GTT 2
#define AMDGPU_GEM_DOMAIN_VRAM 4
#define AMDGPU_GEM_DOMAIN_GDS 8
#define AMDGPU_GEM_CREATE_CPU_ACCESS_REQUIRED 1
#define AMDGPU_GEM_CREATE_NO_CPU_ACCESS 2
#define AMDGPU_GEM_CREATE_CPU_GTT_USWC 4
typedef uint32_t u32;
typedef uint64_t vm_paddr_t;
typedef struct { int64_t v; } atomic64_t;
static int64_t atomic64_add_return(int64_t n, atomic64_t *a) { return a->v += n; }
static void atomic64_sub(int64_t n, atomic64_t *a) { a->v -= n; }
#define kvmalloc_array(n, s, f) calloc(n, s)
#define kzalloc(s, f) calloc(1, s)
#define kvfree free
#define kfree free
struct scatterlist { uint64_t dma_address; unsigned int length; };
struct sg_table { struct scatterlist *sgl; unsigned int nents; };
#define sg_dma_len(s) (s)->length
#define for_each_sg(l, s, n, i) for (i = 0, s = (l); i < (n); i++, s++)
static int sg_alloc_table(struct sg_table *t, unsigned int n, int f) { t->sgl = calloc(n, sizeof(*t->sgl)); t->nents = n; return 0; }
static void sg_free_table(struct sg_table *t) { free(t->sgl); }
enum ttm_bo_type { ttm_bo_type_device, ttm_bo_type_kernel, ttm_bo_type_sg };
struct dma_resv { int held; };
struct ttm_tt { struct sg_table *sg; unsigned int page_flags; };
#define TTM_TT_FLAG_EXTERNAL 4
#define AMDGPU_GEM_CREATE_DISCARDABLE 8
struct drm_gem_object { void *import_attach; size_t size; struct dma_resv *resv; };
struct ttm_buffer_object { struct drm_gem_object base; enum ttm_bo_type type; struct sg_table *sg; struct ttm_tt *ttm; };
struct ttm_bo_kmap_obj { int x; };
struct ttm_operation_ctx { int interruptible; struct dma_resv *resv; };
struct ttm_placement { u32 domain; };
struct amdgpu_bo { struct ttm_buffer_object tbo; struct ttm_tt tt; struct dma_resv own; struct ttm_placement placement; int in_gtt; u32 preferred_domains, allowed_domains; uint64_t flags; };
struct amdgpu_bo_user { struct amdgpu_bo bo; };
struct amdgpu_bo_param { unsigned long size; u32 domain, preferred_domain; uint64_t flags; enum ttm_bo_type type; struct dma_resv *resv; };
struct amdgpu_device { struct { uint64_t aper_base, aper_size; } gmc; };
struct drm_device { struct amdgpu_device adev; };
struct drm_file { int fail; struct drm_gem_object *last; };
#define drm_to_adev(d) (&(d)->adev)
#define gem_to_amdgpu_bo(g) container_of(g, struct amdgpu_bo, tbo.base)

static int bad, create_fails, bind_fails, refs_extra;
#define T(c) do { if (!(c)) { printf("FAILED %s:%d %s\n", __FILE__, __LINE__, #c); bad++; } } while (0)

static int
amdgpu_bo_create_user(struct amdgpu_device *adev, struct amdgpu_bo_param *bp, struct amdgpu_bo_user **out)
{
	struct amdgpu_bo_user *u;

	if (create_fails)
		return -ENOMEM;
	u = calloc(1, sizeof(*u));
	u->bo.tbo.base.size = bp->size;
	u->bo.tbo.type = bp->type;
	u->bo.tbo.ttm = &u->bo.tt;
	u->bo.flags = bp->flags;
	u->bo.tbo.base.resv = bp->resv ? bp->resv : &u->bo.own;
	u->bo.preferred_domains = u->bo.allowed_domains = bp->preferred_domain ? bp->preferred_domain : bp->domain;
	*out = u;
	return 0;
}
int xkpi_s_amdgpu_bo_create_user(struct amdgpu_device *adev, struct amdgpu_bo_param *bp, struct amdgpu_bo_user **out);
static int
amdgpu_gem_object_create(struct amdgpu_device *adev, unsigned long size, int align, u32 domain, uint64_t flags, enum ttm_bo_type type,
    void *resv, struct drm_gem_object **obj, int xcp)
{
	struct amdgpu_bo_param bp = { .size = size, .domain = domain, .preferred_domain = domain, .flags = flags, .type = type, .resv = resv };
	struct amdgpu_bo_user *u;
	int r = xkpi_s_amdgpu_bo_create_user(adev, &bp, &u);

	if (r == 0)
		*obj = &u->bo.tbo.base;
	return r;
}
static void drm_gem_object_release(struct drm_gem_object *o) { }
static int
drm_gem_handle_create(struct drm_file *f, struct drm_gem_object *o, uint32_t *handle)
{
	if (f->fail)
		return -ENOMEM;
	f->last = o;
	*handle = 1;
	return 0;
}
void xkpi_s_drm_gem_object_release(struct drm_gem_object *obj);
static void bo_destroy(struct drm_gem_object *o) { xkpi_s_drm_gem_object_release(o); free(gem_to_amdgpu_bo(o)); }
static void drm_gem_object_put(struct drm_gem_object *o) { if (refs_extra) refs_extra = 0; else bo_destroy(o); }
static void amdgpu_bo_unref(struct amdgpu_bo **bo) { bo_destroy(&(*bo)->tbo.base); *bo = NULL; }
static int amdgpu_bo_reserve(struct amdgpu_bo *bo, _Bool x) { T(!bo->tbo.base.resv->held); bo->tbo.base.resv->held = 1; return 0; }
static void amdgpu_bo_unreserve(struct amdgpu_bo *bo) { bo->tbo.base.resv->held = 0; }
static void amdgpu_bo_placement_from_domain(struct amdgpu_bo *bo, u32 domain) { bo->placement.domain = domain; }
static int
ttm_bo_validate(struct ttm_buffer_object *b, struct ttm_placement *p, struct ttm_operation_ctx *ctx)
{
	struct amdgpu_bo *bo = container_of(b, struct amdgpu_bo, tbo);

	T(b->base.resv->held && ctx->resv == b->base.resv && b->ttm->sg == b->sg && (b->ttm->page_flags & TTM_TT_FLAG_EXTERNAL));
	bo->in_gtt = p->domain == AMDGPU_GEM_DOMAIN_GTT;
	return bind_fails ? -ENOMEM : 0;
}
static int ttm_bo_kmap(struct ttm_buffer_object *b, unsigned long s, unsigned long n, struct ttm_bo_kmap_obj *m) { return 0; }

#include "../xkpi_memory.c"

extern int xb_host_memories;
static uint64_t ours;	/* a "page of TTM's" */
int xkpi_page_ours(vm_paddr_t pa) { return pa == ours; }

static struct amdgpu_device dev;
static struct amdgpu_bo *
create(unsigned long size, u32 domain, uint64_t flags, int want)
{
	struct drm_gem_object *o = NULL;
	int r = amdgpu_gem_object_create(&dev, size, 0, domain, flags, ttm_bo_type_device, NULL, &o, 0);

	T(r == want);
	return r == 0 ? gem_to_amdgpu_bo(o) : NULL;
}

int
main(void)
{
	const u32 any[] = { AMDGPU_GEM_DOMAIN_CPU, AMDGPU_GEM_DOMAIN_GTT, AMDGPU_GEM_DOMAIN_VRAM, AMDGPU_GEM_DOMAIN_VRAM | AMDGPU_GEM_DOMAIN_GTT };
	struct ttm_bo_kmap_obj k;
	struct drm_device dd = { 0 };
	struct drm_file f = { 0 };
	struct amdgpu_bo *bo;
	uint64_t addr, sum, runs[2];
	uint32_t handle;
	unsigned int i, j;
	void *map, *mem;
	int status;

	/* whatever a program may map is memory of its own kind, whatever it asked for */
	for (i = 0; i < 4; i++) {
		bo = create(5 * PAGE_SIZE + 1, any[i], AMDGPU_GEM_CREATE_CPU_ACCESS_REQUIRED | AMDGPU_GEM_CREATE_CPU_GTT_USWC |
		    AMDGPU_GEM_CREATE_DISCARDABLE, 0);
		T(xkpi_memory_of(bo) != NULL && bo->tbo.type == ttm_bo_type_device && bo->tbo.sg == bo->tbo.ttm->sg && bo->in_gtt && !bo->own.held);
		T(bo->preferred_domains == AMDGPU_GEM_DOMAIN_GTT && bo->allowed_domains == AMDGPU_GEM_DOMAIN_GTT && bo->flags == 0);
		T(bo->tbo.base.size == 6 * PAGE_SIZE && xkpi_s_ttm_bo_kmap(&bo->tbo, 0, 1, &k) == -EPERM);
		for (j = 0, sum = 0; j < bo->tbo.sg->nents; j++)
			sum += bo->tbo.sg->sgl[j].length;
		T(sum == 6 * PAGE_SIZE && made_bytes.v == 6 * PAGE_SIZE && xb_host_memories == 1);
		bo_destroy(&bo->tbo.base);
		T(made_bytes.v == 0 && xb_host_memories == 0);
	}
	/* what it may not map stays amdgpu's and is never shown */
	bo = create(PAGE_SIZE, AMDGPU_GEM_DOMAIN_VRAM, AMDGPU_GEM_CREATE_NO_CPU_ACCESS, 0);
	T(xkpi_memory_of(bo) == NULL && bo->tbo.type == ttm_bo_type_device && xkpi_s_ttm_bo_kmap(&bo->tbo, 0, 1, &k) == 0);
	bo_destroy(&bo->tbo.base);
	bo = create(1, AMDGPU_GEM_DOMAIN_GDS, 0, 0);
	T(xkpi_memory_of(bo) == NULL);
	bo_destroy(&bo->tbo.base);

	/* the attack: a second mapping made behind the driver's back, and a child that inherits it. The buffer ends, the driver's
	 * mapping ends, and the pages still belong to whoever maps them */
	bo = create(4 * PAGE_SIZE, AMDGPU_GEM_DOMAIN_VRAM, 0, 0);
	map = xb_user_map(NULL, xkpi_memory_of(bo), 4 * PAGE_SIZE, 0, &addr);
	T(map != NULL);
	volatile uint32_t *first = (void *)addr, *gpu = (void *)bo->tbo.sg->sgl[1].dma_address;
	volatile uint32_t *second = mremap((void *)addr, 0, 4 * PAGE_SIZE, MREMAP_MAYMOVE);
	T(second != MAP_FAILED);
	first[2048] = 0xa5a50001;
	T(gpu[0] == 0xa5a50001 && second[2048] == 0xa5a50001);	/* one memory for all three */
	xb_user_unmap(map);
	bo_destroy(&bo->tbo.base);
	T(xb_host_memories == 0 && made_bytes.v == 0);
	for (i = 0; i < 64; i++) {	/* the next owners' data must not show up in it */
		struct amdgpu_bo *next = create(4 * PAGE_SIZE, AMDGPU_GEM_DOMAIN_GTT, 0, 0);
		void *m = xb_user_map(NULL, xkpi_memory_of(next), 4 * PAGE_SIZE, 0, &addr);
		memset((void *)addr, 0x5a, 4 * PAGE_SIZE);
		xb_user_unmap(m);
		bo_destroy(&next->tbo.base);
	}
	T(second[2048] == 0xa5a50001 && second[0] == 0);
	if (fork() == 0)
		_exit(second[2048] == 0xa5a50001 ? 0 : 1);
	T(wait(&status) > 0 && status == 0);
	munmap((void *)second, 4 * PAGE_SIZE);
	/* the other order: the buffer goes first, the driver's mapping still works */
	bo = create(PAGE_SIZE, AMDGPU_GEM_DOMAIN_GTT, 0, 0);
	map = xb_user_map(NULL, xkpi_memory_of(bo), PAGE_SIZE, 0, &addr);
	bo_destroy(&bo->tbo.base);
	*(volatile int *)addr = 1;
	xb_user_unmap(map);

	/* limits and failures leave nothing behind */
	create(0, AMDGPU_GEM_DOMAIN_GTT, 0, -EINVAL);
	create(~0ul, AMDGPU_GEM_DOMAIN_GTT, 0, -ENOMEM);
	create(xb_mem_bytes() / 2 + 1, AMDGPU_GEM_DOMAIN_GTT, 0, -ENOMEM);
	made_bytes.v = xb_mem_bytes() / 2;
	create(PAGE_SIZE, AMDGPU_GEM_DOMAIN_GTT, 0, -ENOMEM);
	T(made_bytes.v == (int64_t)(xb_mem_bytes() / 2));
	made_bytes.v = 0;
	create_fails = 1;
	create(PAGE_SIZE, AMDGPU_GEM_DOMAIN_GTT, 0, -ENOMEM);
	create_fails = 0;
	bind_fails = 1;
	create(PAGE_SIZE, AMDGPU_GEM_DOMAIN_GTT, 0, -ENOMEM);
	bind_fails = 0;
	T(made_bytes.v == 0 && xb_host_memories == 0);

	/* a program's own memory: taken over once, or left with the caller; the driver's pages are refused */
	mem = xb_memory_alloc(4 * PAGE_SIZE);
	xb_memory_runs(mem, PAGE_SIZE, runs);
	ours = runs[0] + 3 * PAGE_SIZE;
	T(xkpi_memory_import(&dd, &f, mem, 4 * PAGE_SIZE, &handle) == EPERM);
	ours = 0;
	dd.adev.gmc.aper_base = runs[0] + PAGE_SIZE;
	dd.adev.gmc.aper_size = PAGE_SIZE;
	T(xkpi_memory_import(&dd, &f, mem, 4 * PAGE_SIZE, &handle) == EPERM);
	dd.adev.gmc.aper_base = dd.adev.gmc.aper_size = 0;
	f.fail = 1;
	T(xkpi_memory_import(&dd, &f, mem, 4 * PAGE_SIZE, &handle) == ENOMEM && xb_host_memories == 1 && lent_bytes.v == 0);
	f.fail = 0;
	refs_extra = 1;		/* the handle's */
	T(xkpi_memory_import(&dd, &f, mem, 4 * PAGE_SIZE, &handle) == 0 && lent_bytes.v == 4 * PAGE_SIZE);
	T(xkpi_memory_of(gem_to_amdgpu_bo(f.last)) == NULL);	/* not mapped through us */
	bo_destroy(f.last);
	T(xb_host_memories == 0 && lent_bytes.v == 0);
	printf("memory: %s\n", bad ? "FAILED" : "ok");
	return bad != 0;
}
