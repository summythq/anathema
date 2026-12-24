/*
 * Copyright 2020 Google LLC
 * Copyright 2026 Anathema contributors
 * SPDX-License-Identifier: MIT
 *
 * Venus renderer backend for macOS guests on Anathema: the same work as vn_renderer_virtgpu.c (which this follows,
 * function by function), done through AnathemaFB's virtio-gpu 3D user client (AnathemaVirtGPU.h) instead of Linux's
 * virtgpu DRM ioctls. Sync objects are the kernel's timeline counters (the user client has them natively), so the
 * simulated syncobj layer is not needed. Not offered: dma-buf import/export, sync file export, placed mappings.
 */

#include <IOKit/IOKitLib.h>
#include <mach/mach.h>

#include "virtio/virtio-gpu/venus_hw.h"
#include "util/os_time.h"
#include "util/sparse_array.h"

#include "vn_renderer_internal.h"

#include "AnathemaVirtGPU.h"

#define ANVGPU_PCI_VENDOR_ID 0x1af4
#define ANVGPU_PCI_DEVICE_ID 0x1050

struct anvgpu_shmem {
   struct vn_renderer_shmem base;
   uint32_t handle;
};

struct anvgpu_bo {
   struct vn_renderer_bo base;
   uint32_t handle;
   uint32_t blob_flags;
};

struct anvgpu {
   struct vn_renderer base;

   struct vn_instance *instance;

   io_connect_t conn;

   uint32_t max_timeline_count;

   struct {
      uint32_t id;
      uint32_t version;
      struct virgl_renderer_capset_venus data;
   } capset;

   uint32_t bo_blob_mem;

   /* indexed by the user client's handle, as virtgpu indexes by gem handle */
   struct util_sparse_array shmem_array;
   struct util_sparse_array bo_array;

   struct vn_renderer_shmem_cache shmem_cache;
};

static uint32_t
anvgpu_create_blob_res(struct anvgpu *gpu,
                       struct vn_renderer_submit_batch *batch,
                       uint32_t blob_mem,
                       uint32_t blob_flags,
                       size_t size,
                       uint64_t blob_id,
                       uint32_t *res_id)
{
   const struct anvgpu_create_blob args = {
      .blob_mem = blob_mem,
      .blob_flags = blob_flags,
      .size = size,
      .blob_id = blob_id,
      .cmd = batch ? (uintptr_t)batch->cs_data : 0,
      .cmd_size = batch ? batch->cs_size : 0,
   };
   struct anvgpu_create_blob_out out = { 0 };

   kern_return_t kr = anvgpu_create_blob(gpu->conn, &args, &out);
   if (kr) {
      vn_log(gpu->instance,
             "CREATE_BLOB failed: type=%u, flags=%u, size=%zu, id=%" PRIu64
             ", kr=0x%x",
             blob_mem, blob_flags, size, blob_id, kr);
      return 0;
   }

   *res_id = out.res_id;
   return out.handle;
}

static void *
anvgpu_map_res(struct anvgpu *gpu, uint32_t handle, size_t size)
{
   uint64_t mapped = 0;
   void *ptr = anvgpu_map(gpu->conn, handle, &mapped);
   if (!ptr || mapped < size) {
      vn_log(gpu->instance, "MAP failed: handle=%u, size=%zu", handle, size);
      return NULL;
   }
   return ptr;
}

static VkResult
anvgpu_sync_write(struct vn_renderer *renderer,
                  struct vn_renderer_sync *sync,
                  uint64_t val)
{
   struct anvgpu *gpu = (struct anvgpu *)renderer;
   const struct anvgpu_sync_point p = { .handle = sync->syncobj_handle,
                                        .value = val };
   return anvgpu_sync_signal(gpu->conn, &p, 1) ? VK_ERROR_OUT_OF_DEVICE_MEMORY
                                               : VK_SUCCESS;
}

static VkResult
anvgpu_sync_read(struct vn_renderer *renderer,
                 struct vn_renderer_sync *sync,
                 uint64_t *val)
{
   struct anvgpu *gpu = (struct anvgpu *)renderer;
   return anvgpu_sync_query(gpu->conn, &sync->syncobj_handle, val, 1)
             ? VK_ERROR_OUT_OF_DEVICE_MEMORY
             : VK_SUCCESS;
}

static VkResult
anvgpu_sync_reset_one(struct vn_renderer *renderer,
                      struct vn_renderer_sync *sync)
{
   struct anvgpu *gpu = (struct anvgpu *)renderer;
   return anvgpu_sync_reset(gpu->conn, &sync->syncobj_handle, 1)
             ? VK_ERROR_OUT_OF_DEVICE_MEMORY
             : VK_SUCCESS;
}

static int
anvgpu_sync_export_syncobj(struct vn_renderer *renderer,
                           struct vn_renderer_sync *sync,
                           bool sync_file)
{
   return -1;
}

static void
anvgpu_sync_destroy_one(struct vn_renderer *renderer,
                        struct vn_renderer_sync *sync)
{
   struct anvgpu *gpu = (struct anvgpu *)renderer;
   anvgpu_sync_destroy(gpu->conn, sync->syncobj_handle);
   free(sync);
}

static VkResult
anvgpu_sync_create_from_syncobj(struct vn_renderer *renderer,
                                int fd,
                                bool sync_file,
                                struct vn_renderer_sync **out_sync)
{
   return VK_ERROR_INVALID_EXTERNAL_HANDLE;
}

static VkResult
anvgpu_sync_create_one(struct vn_renderer *renderer,
                       uint64_t initial_val,
                       struct vn_renderer_sync **out_sync)
{
   struct anvgpu *gpu = (struct anvgpu *)renderer;

   struct vn_renderer_sync *sync = calloc(1, sizeof(*sync));
   if (!sync)
      return VK_ERROR_OUT_OF_HOST_MEMORY;

   if (anvgpu_sync_create(gpu->conn, initial_val, &sync->syncobj_handle)) {
      free(sync);
      return VK_ERROR_OUT_OF_DEVICE_MEMORY;
   }

   *out_sync = sync;
   return VK_SUCCESS;
}

static void
anvgpu_bo_invalidate(struct vn_renderer *renderer,
                     struct vn_renderer_bo *bo,
                     VkDeviceSize offset,
                     VkDeviceSize size)
{
   /* nop: the kernel maps host-visible blobs with the host's cache mode */
}

static void
anvgpu_bo_flush(struct vn_renderer *renderer,
                struct vn_renderer_bo *bo,
                VkDeviceSize offset,
                VkDeviceSize size)
{
   /* nop: the kernel maps host-visible blobs with the host's cache mode */
}

static void *
anvgpu_bo_map(struct vn_renderer *renderer,
              struct vn_renderer_bo *_bo,
              void *placed_addr)
{
   struct anvgpu *gpu = (struct anvgpu *)renderer;
   struct anvgpu_bo *bo = (struct anvgpu_bo *)_bo;
   const bool mappable = bo->blob_flags & ANVGPU_BLOB_FLAG_MAPPABLE;

   /* placed mappings are not offered (VK_EXT_map_memory_placed is off) */
   if (placed_addr)
      return NULL;

   /* not thread-safe but is fine */
   if (!bo->base.mmap_ptr && mappable)
      bo->base.mmap_ptr = anvgpu_map_res(gpu, bo->handle, bo->base.mmap_size);

   return bo->base.mmap_ptr;
}

static int
anvgpu_bo_export_dma_buf(struct vn_renderer *renderer,
                         struct vn_renderer_bo *bo)
{
   return -1;
}

static int
anvgpu_bo_export_sync_file(struct vn_renderer *renderer,
                           struct vn_renderer_bo *bo)
{
   return -1;
}

static bool
anvgpu_bo_destroy(struct vn_renderer *renderer, struct vn_renderer_bo *_bo)
{
   struct anvgpu *gpu = (struct anvgpu *)renderer;
   struct anvgpu_bo *bo = (struct anvgpu_bo *)_bo;

   /* the user client drops the mapping with the resource */
   const uint32_t handle = bo->handle;
   bo->handle = 0;
   anvgpu_resource_destroy(gpu->conn, handle);

   return true;
}

static uint32_t
anvgpu_bo_blob_flags(VkMemoryPropertyFlags flags,
                     VkExternalMemoryHandleTypeFlags external_handles)
{
   uint32_t blob_flags = 0;
   if (flags & VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT)
      blob_flags |= ANVGPU_BLOB_FLAG_MAPPABLE;
   if (external_handles)
      blob_flags |= ANVGPU_BLOB_FLAG_SHAREABLE;
   return blob_flags;
}

static VkResult
anvgpu_bo_create_from_dma_buf(struct vn_renderer *renderer,
                              VkDeviceSize size,
                              int fd,
                              VkMemoryPropertyFlags flags,
                              struct vn_renderer_bo **out_bo)
{
   return VK_ERROR_INVALID_EXTERNAL_HANDLE;
}

static VkResult
anvgpu_bo_create_from_device_memory(
   struct vn_renderer *renderer,
   struct vn_renderer_submit_batch *batch,
   VkDeviceSize size,
   vn_object_id mem_id,
   VkMemoryPropertyFlags flags,
   VkExternalMemoryHandleTypeFlags external_handles,
   struct vn_renderer_bo **out_bo)
{
   struct anvgpu *gpu = (struct anvgpu *)renderer;
   const uint32_t blob_flags = anvgpu_bo_blob_flags(flags, external_handles);

   uint32_t res_id;
   uint32_t handle = anvgpu_create_blob_res(gpu, batch, gpu->bo_blob_mem,
                                            blob_flags, size, mem_id, &res_id);
   if (!handle)
      return VK_ERROR_OUT_OF_DEVICE_MEMORY;

   struct anvgpu_bo *bo = util_sparse_array_get(&gpu->bo_array, handle);
   *bo = (struct anvgpu_bo){
      .base = {
         .refcount = VN_REFCOUNT_INIT(1),
         .res_id = res_id,
         .mmap_size = size,
      },
      .handle = handle,
      .blob_flags = blob_flags,
   };

   *out_bo = &bo->base;

   return VK_SUCCESS;
}

static void
anvgpu_shmem_destroy_now(struct vn_renderer *renderer,
                         struct vn_renderer_shmem *_shmem)
{
   struct anvgpu *gpu = (struct anvgpu *)renderer;
   struct anvgpu_shmem *shmem = (struct anvgpu_shmem *)_shmem;

   anvgpu_resource_destroy(gpu->conn, shmem->handle);
}

static void
anvgpu_shmem_destroy(struct vn_renderer *renderer,
                     struct vn_renderer_shmem *shmem)
{
   struct anvgpu *gpu = (struct anvgpu *)renderer;

   if (vn_renderer_shmem_cache_add(&gpu->shmem_cache, shmem))
      return;

   anvgpu_shmem_destroy_now(&gpu->base, shmem);
}

static struct vn_renderer_shmem *
anvgpu_shmem_create(struct vn_renderer *renderer, size_t size)
{
   struct anvgpu *gpu = (struct anvgpu *)renderer;

   struct vn_renderer_shmem *cached_shmem =
      vn_renderer_shmem_cache_get(&gpu->shmem_cache, size);
   if (cached_shmem) {
      cached_shmem->refcount = VN_REFCOUNT_INIT(1);
      return cached_shmem;
   }

   /* blob id 0, HOST3D, mappable: the render server makes a host shmem
    * (supports_blob_id_0, see virtgpu_init_shmem_blob_mem)
    */
   uint32_t res_id;
   uint32_t handle =
      anvgpu_create_blob_res(gpu, NULL, ANVGPU_BLOB_MEM_HOST3D,
                             ANVGPU_BLOB_FLAG_MAPPABLE, size, 0, &res_id);
   if (!handle)
      return NULL;

   void *ptr = anvgpu_map_res(gpu, handle, size);
   if (!ptr) {
      anvgpu_resource_destroy(gpu->conn, handle);
      return NULL;
   }

   struct anvgpu_shmem *shmem =
      util_sparse_array_get(&gpu->shmem_array, handle);
   *shmem = (struct anvgpu_shmem){
      .base = {
         .refcount = VN_REFCOUNT_INIT(1),
         .res_id = res_id,
         .mmap_size = size,
         .mmap_ptr = ptr,
      },
      .handle = handle,
   };

   return &shmem->base;
}

static VkResult
anvgpu_wait_points(struct anvgpu *gpu,
                   const struct anvgpu_sync_point *points,
                   uint32_t count,
                   bool wait_any,
                   uint64_t timeout)
{
   kern_return_t kr = anvgpu_sync_wait(gpu->conn, points, count, !wait_any,
                                       timeout, NULL);
   if (kr == kIOReturnTimeout)
      return VK_TIMEOUT;
   return kr ? VK_ERROR_DEVICE_LOST : VK_SUCCESS;
}

static VkResult
anvgpu_renderer_wait(struct vn_renderer *renderer, const struct vn_renderer_wait *wait)
{
   struct anvgpu *gpu = (struct anvgpu *)renderer;

   if (!wait->sync_count)
      return VK_SUCCESS;

   STACK_ARRAY(struct anvgpu_sync_point, points, wait->sync_count);
   for (uint32_t i = 0; i < wait->sync_count; i++) {
      points[i] = (struct anvgpu_sync_point){
         .handle = wait->syncs[i]->syncobj_handle,
         .value = wait->sync_values[i],
      };
   }

   VkResult result;
   if (wait->sync_count <= ANVGPU_EXEC_MAX_SYNCS) {
      result = anvgpu_wait_points(gpu, points, wait->sync_count,
                                  wait->wait_any, wait->timeout);
   } else if (!wait->wait_any) {
      /* all of them: one block after another, within the one deadline */
      const int64_t abs_timeout = os_time_get_absolute_timeout(wait->timeout);
      result = VK_SUCCESS;
      for (uint32_t i = 0; i < wait->sync_count && result == VK_SUCCESS;
           i += ANVGPU_EXEC_MAX_SYNCS) {
         const uint32_t n = MIN2(wait->sync_count - i, ANVGPU_EXEC_MAX_SYNCS);
         const int64_t now = os_time_get_nano();
         const uint64_t left =
            wait->timeout == UINT64_MAX
               ? UINT64_MAX
               : (abs_timeout > now ? (uint64_t)(abs_timeout - now) : 0);
         result = anvgpu_wait_points(gpu, points + i, n, false, left);
      }
   } else {
      /* any of more than one block can hold: look at them all, then sleep */
      const int64_t abs_timeout = os_time_get_absolute_timeout(wait->timeout);
      result = VK_TIMEOUT;
      for (;;) {
         for (uint32_t i = 0; i < wait->sync_count; i += ANVGPU_EXEC_MAX_SYNCS) {
            const uint32_t n =
               MIN2(wait->sync_count - i, ANVGPU_EXEC_MAX_SYNCS);
            result = anvgpu_wait_points(gpu, points + i, n, true, 0);
            if (result != VK_TIMEOUT)
               break;
         }
         if (result != VK_TIMEOUT ||
             (wait->timeout != UINT64_MAX && os_time_get_nano() >= abs_timeout))
            break;
         os_time_sleep(50);
      }
   }

   STACK_ARRAY_FINISH(points);

   return result;
}

static VkResult
anvgpu_submit(struct vn_renderer *renderer,
              const struct vn_renderer_submit_batch *batch)
{
   struct anvgpu *gpu = (struct anvgpu *)renderer;

   if (batch->sync_count > ANVGPU_EXEC_MAX_SYNCS)
      return VK_ERROR_DEVICE_LOST;

   STACK_ARRAY(struct anvgpu_sync_point, out_syncs, batch->sync_count);
   for (uint32_t i = 0; i < batch->sync_count; i++) {
      out_syncs[i] = (struct anvgpu_sync_point){
         .handle = batch->syncs[i]->syncobj_handle,
         .value = batch->sync_values[i],
      };
   }

   const struct anvgpu_execbuffer args = {
      .flags = ANVGPU_EXEC_RING_IDX,
      .ring_idx = batch->ring_idx,
      .cmd = (uintptr_t)batch->cs_data,
      .cmd_size = batch->cs_size,
      .num_out_syncs = batch->sync_count,
      .out_syncs = (uintptr_t)out_syncs,
   };

   kern_return_t kr = anvgpu_execbuffer(gpu->conn, &args, NULL);

   STACK_ARRAY_FINISH(out_syncs);

   if (kr)
      vn_log(gpu->instance, "EXECBUFFER failed: ring=%u size=%zu kr=0x%x",
             batch->ring_idx, batch->cs_size, kr);

   return kr ? VK_ERROR_DEVICE_LOST : VK_SUCCESS;
}

static void
anvgpu_init_renderer_info(struct anvgpu *gpu)
{
   struct vn_renderer_info *info = &gpu->base.info;

   /* no DRM nodes on macOS */
   info->drm.props = (VkPhysicalDeviceDrmPropertiesEXT){
      .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DRM_PROPERTIES_EXT,
   };

   info->pci.vendor_id = ANVGPU_PCI_VENDOR_ID;
   info->pci.device_id = ANVGPU_PCI_DEVICE_ID;
   info->pci.has_bus_info = false;

   info->has_dma_buf_import = false;
   info->has_external_sync = false;
   info->has_timeline_sync = true;
   info->has_implicit_fencing = false;

   const struct virgl_renderer_capset_venus *capset = &gpu->capset.data;
   info->wire_format_version = capset->wire_format_version;
   info->vk_xml_version = capset->vk_xml_version;
   info->vk_ext_command_serialization_spec_version =
      capset->vk_ext_command_serialization_spec_version;
   info->vk_mesa_venus_protocol_spec_version =
      capset->vk_mesa_venus_protocol_spec_version;

   STATIC_ASSERT(sizeof(info->vk_extension_mask) >=
                 sizeof(capset->vk_extension_mask1));
   memcpy(info->vk_extension_mask, capset->vk_extension_mask1,
          sizeof(capset->vk_extension_mask1));

   info->max_timeline_count = gpu->max_timeline_count;

   if (gpu->bo_blob_mem == ANVGPU_BLOB_MEM_HOST3D && capset->use_guest_vram)
      info->has_guest_vram = true;
}

static void
anvgpu_destroy(struct vn_renderer *renderer,
               const VkAllocationCallbacks *alloc)
{
   struct anvgpu *gpu = (struct anvgpu *)renderer;

   vn_renderer_shmem_cache_fini(&gpu->shmem_cache);

   /* closing the connection takes down whatever is left on it */
   if (gpu->conn)
      IOServiceClose(gpu->conn);

   util_sparse_array_finish(&gpu->shmem_array);
   util_sparse_array_finish(&gpu->bo_array);

   vk_free(alloc, gpu);
}

static VkResult
anvgpu_init(struct anvgpu *gpu)
{
   util_sparse_array_init(&gpu->shmem_array, sizeof(struct anvgpu_shmem),
                          1024);
   util_sparse_array_init(&gpu->bo_array, sizeof(struct anvgpu_bo), 1024);

   kern_return_t kr = anvgpu_open(&gpu->conn);
   if (kr) {
      gpu->conn = 0;
      if (VN_DEBUG(INIT))
         vn_log(gpu->instance, "no %s (0x%x)", ANVGPU_SERVICE, kr);
      return VK_ERROR_INITIALIZATION_FAILED;
   }

   if (anvgpu_getparam(gpu->conn, ANVGPU_PARAM_ABI) != ANVGPU_ABI ||
       !anvgpu_getparam(gpu->conn, ANVGPU_PARAM_3D_FEATURES) ||
       !anvgpu_getparam(gpu->conn, ANVGPU_PARAM_RESOURCE_BLOB) ||
       !anvgpu_getparam(gpu->conn, ANVGPU_PARAM_CONTEXT_INIT) ||
       !anvgpu_getparam(gpu->conn, ANVGPU_PARAM_HOST_VISIBLE)) {
      vn_log(gpu->instance,
             "%s lacks 3D, blobs, context init or a host-visible region",
             ANVGPU_SERVICE);
      return VK_ERROR_INITIALIZATION_FAILED;
   }
   gpu->bo_blob_mem = ANVGPU_BLOB_MEM_HOST3D;

   gpu->capset.id = ANVGPU_CAPSET_VENUS;
   gpu->capset.version = 0;
   kr = anvgpu_get_caps(gpu->conn, gpu->capset.id, gpu->capset.version,
                        &gpu->capset.data, sizeof(gpu->capset.data));
   if (kr || !gpu->capset.data.wire_format_version) {
      if (VN_DEBUG(INIT))
         vn_log(gpu->instance, "no usable venus capset (0x%x)", kr);
      return VK_ERROR_INITIALIZATION_FAILED;
   }
   if (!gpu->capset.data.supports_blob_id_0 ||
       !gpu->capset.data.allow_vk_wait_syncs ||
       !gpu->capset.data.supports_multiple_timelines) {
      vn_log(gpu->instance, "venus capset lacks blob id 0, wait syncs or "
                            "multiple timelines");
      return VK_ERROR_INITIALIZATION_FAILED;
   }

   gpu->max_timeline_count = ANVGPU_MAX_RINGS;
   const struct anvgpu_ctx_param params[3] = {
      { ANVGPU_CTX_CAPSET_ID, gpu->capset.id },
      { ANVGPU_CTX_NUM_RINGS, gpu->max_timeline_count },
      { ANVGPU_CTX_POLL_RINGS_MASK, 0 },
   };
   kr = anvgpu_context_init(gpu->conn, params, 3);
   if (kr) {
      if (VN_DEBUG(INIT))
         vn_log(gpu->instance, "failed to initialize context (0x%x)", kr);
      return VK_ERROR_INITIALIZATION_FAILED;
   }

   vn_renderer_shmem_cache_init(&gpu->shmem_cache, &gpu->base,
                                anvgpu_shmem_destroy_now);

   anvgpu_init_renderer_info(gpu);

   gpu->base.ops.destroy = anvgpu_destroy;
   gpu->base.ops.submit = anvgpu_submit;
   gpu->base.ops.wait = anvgpu_renderer_wait;

   gpu->base.shmem_ops.create = anvgpu_shmem_create;
   gpu->base.shmem_ops.destroy = anvgpu_shmem_destroy;

   gpu->base.bo_ops.create_from_device_memory =
      anvgpu_bo_create_from_device_memory;
   gpu->base.bo_ops.create_from_dma_buf = anvgpu_bo_create_from_dma_buf;
   gpu->base.bo_ops.destroy = anvgpu_bo_destroy;
   gpu->base.bo_ops.export_dma_buf = anvgpu_bo_export_dma_buf;
   gpu->base.bo_ops.export_sync_file = anvgpu_bo_export_sync_file;
   gpu->base.bo_ops.map = anvgpu_bo_map;
   gpu->base.bo_ops.flush = anvgpu_bo_flush;
   gpu->base.bo_ops.invalidate = anvgpu_bo_invalidate;

   gpu->base.sync_ops.create = anvgpu_sync_create_one;
   gpu->base.sync_ops.create_from_syncobj = anvgpu_sync_create_from_syncobj;
   gpu->base.sync_ops.destroy = anvgpu_sync_destroy_one;
   gpu->base.sync_ops.export_syncobj = anvgpu_sync_export_syncobj;
   gpu->base.sync_ops.reset = anvgpu_sync_reset_one;
   gpu->base.sync_ops.read = anvgpu_sync_read;
   gpu->base.sync_ops.write = anvgpu_sync_write;

   return VK_SUCCESS;
}

VkResult
vn_renderer_create_anathema(struct vn_instance *instance,
                            const VkAllocationCallbacks *alloc,
                            struct vn_renderer **renderer)
{
   struct anvgpu *gpu = vk_zalloc(alloc, sizeof(*gpu), VN_DEFAULT_ALIGN,
                                  VK_SYSTEM_ALLOCATION_SCOPE_INSTANCE);
   if (!gpu)
      return VK_ERROR_OUT_OF_HOST_MEMORY;

   gpu->instance = instance;

   VkResult result = anvgpu_init(gpu);
   if (result != VK_SUCCESS) {
      anvgpu_destroy(&gpu->base, alloc);
      return result;
   }

   *renderer = &gpu->base;

   if (VN_DEBUG(INIT))
      vn_log(gpu->instance, "anathema backend initialized");

   return VK_SUCCESS;
}

/* Direct scanout (the Metal WSI on macOS, wsi_device.scanout_memory): the bo's blob becomes what display output 0
 * shows, rows of `stride` bytes from offset 0; no bo gives the output back. Any failure (not the console user, another
 * client holds the output, the device refuses this blob) leaves the caller on its composited path. */
VkResult
vn_renderer_anathema_scanout(struct vn_renderer *renderer, struct vn_renderer_bo *_bo, uint32_t width,
                             uint32_t height, uint32_t stride);   /* (called from vn_wsi.c) */

VkResult
vn_renderer_anathema_scanout(struct vn_renderer *renderer, struct vn_renderer_bo *_bo, uint32_t width,
                             uint32_t height, uint32_t stride)
{
   struct anvgpu *gpu = (struct anvgpu *)renderer;
   const struct anvgpu_scanout s = {
      .handle = _bo ? ((struct anvgpu_bo *)_bo)->handle : 0,
      .output = 0,
      .width = width,
      .height = height,
      .format = ANVGPU_FORMAT_B8G8R8X8,
      .stride = stride,
      .offset = 0,
   };
   if (_bo && !s.handle)
      return VK_ERROR_FEATURE_NOT_PRESENT;
   return anvgpu_scanout(gpu->conn, &s) == KERN_SUCCESS ? VK_SUCCESS : VK_ERROR_FEATURE_NOT_PRESENT;
}

/* whether the host's display is known to show direct scanout (the VM's launcher says so per run: AnathemaFB's
 * SCANOUT_SHOWN); the Metal WSI then puts full-screen windows on the display by default */
bool
vn_renderer_anathema_scanout_shown(struct vn_renderer *renderer);   /* (called from vn_wsi.c) */

bool
vn_renderer_anathema_scanout_shown(struct vn_renderer *renderer)
{
   struct anvgpu *gpu = (struct anvgpu *)renderer;
   return gpu && anvgpu_getparam(gpu->conn, ANVGPU_PARAM_SCANOUT_SHOWN) == 1;
}
