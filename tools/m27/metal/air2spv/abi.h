// SPDX-License-Identifier: MIT
// abi.h: the contract between translated kernels (air2spv) and the runtime that dispatches them.
//
// Binding scheme (spec 02 §10): every Metal pointer is a 64-bit device address (VK buffer device address), so a
// kernel needs no descriptors for buffers. One push constant, the device address of a per-dispatch argument block
// in a host-visible ring, reaches everything else. Threadgroup memory is one Workgroup word array whose length and
// the offsets of [[threadgroup(n)]] regions are specialization constants; the threadgroup size is the WorkgroupSize
// spec-constant composite. Pipelines are cached per (threadgroup size, threadgroup lengths).
#pragma once
#include <stdint.h>

#define ANA_MAX_BUFFERS 31
#define ANA_MAX_TG_ARGS 31
#define ANA_MAX_TEXTURES 128
#define ANA_MAX_SAMPLERS 16

// push constant block: kernels and vertex functions read `args`, fragment functions `fragment_args`
struct ana_push {
	uint64_t args;          // device address of struct ana_args
	uint64_t fragment_args; // render pipelines: the fragment stage's
};

// per-dispatch arguments, 16-byte aligned, read by the kernel through PhysicalStorageBuffer
struct ana_args {
	uint64_t buffer_addr[ANA_MAX_BUFFERS]; // gpuAddress + bind offset (0 = unbound)
	uint32_t buffer_len[ANA_MAX_BUFFERS];  // bytes from the bind offset to the buffer's end (bounds checks)
	uint32_t pad0;
	uint32_t grid[3];      // threads per grid (Metal's), whole workgroups for dispatchThreadgroups
	uint32_t tg_size[3];   // requested threads per threadgroup (Metal's)
	uint32_t tg_count[3];  // threadgroups per grid (Metal's)
	uint32_t flags;        // ANA_ARGS_*
	uint32_t tg_base[3];   // threadgroup offset of this (split) dispatch
	uint32_t pad1;
	uint64_t const_addr;   // device address of the pipeline's program-scope constant data (0 if none)
	uint64_t pad2;
	uint8_t zeros[64];     // out-of-range loads through bound buffers read here (always zero)
	uint8_t sink[64];      // out-of-range stores through bound buffers land here (never read)
	// textures and samplers (T2): indices into the bindless arrays of set 0 (sampled images, binding 0; storage
	// images, binding 1; samplers, binding 2); 0 = nothing bound (see the handles below)
	uint32_t texture[ANA_MAX_TEXTURES];         // [[texture(n)]]: the sampled-image index
	uint32_t texture_storage[ANA_MAX_TEXTURES]; // [[texture(n)]]: the storage-image index (write/read_write access)
	uint32_t sampler[ANA_MAX_SAMPLERS];         // [[sampler(n)]]
};
#define ANA_ARGS_NONUNIFORM 1u // dispatchThreads: out-of-grid invocations must do nothing observable
#define ANA_ARGS_GRID_FROM_COUNT 2u // indirect dispatch: grid = tg_count * tg_size (tg_count copied from the indirect buffer)

#define ANA_ARGS_OFF_ADDR 0
#define ANA_ARGS_OFF_LEN 248
#define ANA_ARGS_OFF_GRID 376
#define ANA_ARGS_OFF_TGSIZE 388
#define ANA_ARGS_OFF_TGCOUNT 400
#define ANA_ARGS_OFF_FLAGS 412
#define ANA_ARGS_OFF_TGBASE 416
#define ANA_ARGS_OFF_CONST 432
#define ANA_ARGS_OFF_ZEROS 448
#define ANA_ARGS_OFF_SINK 512
#define ANA_ARGS_OFF_TEXTURE 576
#define ANA_ARGS_OFF_TEXSTORAGE 1088
#define ANA_ARGS_OFF_SAMPLER 1600
#define ANA_ARGS_SIZE 1664

// specialization constant ids
#define ANA_SPEC_TG_X 0
#define ANA_SPEC_TG_Y 1
#define ANA_SPEC_TG_Z 2
#define ANA_SPEC_TG_WORDS 3      // total Workgroup words (static variables + every [[threadgroup(n)]] region)
#define ANA_SPEC_SIMD_SCRATCH 4  // word index of the SIMD-group emulation scratch (one word per thread), when used
// the requested threadgroup shape when it runs flat (0: not flat, the shape is the WorkgroupSize). Shapes are spec
// constants, not argument-block values, so drivers divide by constants (lavapipe scalarizes vector division: 4x)
#define ANA_SPEC_REQ_X 5
#define ANA_SPEC_REQ_Y 6
#define ANA_SPEC_REQ_Z 7
#define ANA_SPEC_TG_ARG_OFF 16   // + n: byte offset of the region of [[threadgroup(n)]] (n < 31)
#define ANA_SPEC_CONST_SAMPLER 64 // + k: bindless index (group base) of KernelInfo::constSamplers[k]

// Textures in shaders are 64-bit handles: the sampled-image index in the low word, the storage-image index in the
// high word (ana_args.texture / texture_storage). Index 0 of both arrays is a null descriptor: unbound slots and
// views a texture does not have are 0, so every access to them is harmless (03 §10.4).
// Samplers are the base index of a group of ANA_SAMPLER_VARIANTS consecutive VkSamplers made from one Metal sampler
// (03 §10.6): the shader adds the variant it needs. Group 0 is the default sampler (nearest, clamp to edge; 03 §11.4).
// A sampler with pixel coordinates has ANA_SAMPLER_PIXEL set: Vulkan forbids texel offsets with unnormalized
// coordinates (Intel's hardware samples nothing then), so the shader adds the offset to the coordinates instead.
#define ANA_SAMPLER_PIXEL 0x80000000u
#define ANA_SAMPLER_VARIANTS 6
#define ANA_SAMPLER_PLAIN 0     // the client's sampler, compare disabled
#define ANA_SAMPLER_COMPARE 1   // with the client's compare function
#define ANA_SAMPLER_INTEGER 2   // nearest filters, integer border colour (integer textures)
#define ANA_SAMPLER_UNCLAMPED 3 // + one of the above: without the LOD clamps (explicit-LOD samples ignore them in Metal)

#ifdef __cplusplus
static_assert(sizeof(ana_args) == ANA_ARGS_SIZE, "ana_args layout");
static_assert(__builtin_offsetof(ana_args, buffer_len) == ANA_ARGS_OFF_LEN, "ana_args layout");
static_assert(__builtin_offsetof(ana_args, grid) == ANA_ARGS_OFF_GRID, "ana_args layout");
static_assert(__builtin_offsetof(ana_args, tg_size) == ANA_ARGS_OFF_TGSIZE, "ana_args layout");
static_assert(__builtin_offsetof(ana_args, tg_count) == ANA_ARGS_OFF_TGCOUNT, "ana_args layout");
static_assert(__builtin_offsetof(ana_args, flags) == ANA_ARGS_OFF_FLAGS, "ana_args layout");
static_assert(__builtin_offsetof(ana_args, tg_base) == ANA_ARGS_OFF_TGBASE, "ana_args layout");
static_assert(__builtin_offsetof(ana_args, const_addr) == ANA_ARGS_OFF_CONST, "ana_args layout");
static_assert(__builtin_offsetof(ana_args, zeros) == ANA_ARGS_OFF_ZEROS, "ana_args layout");
static_assert(__builtin_offsetof(ana_args, texture) == ANA_ARGS_OFF_TEXTURE, "ana_args layout");
static_assert(__builtin_offsetof(ana_args, texture_storage) == ANA_ARGS_OFF_TEXSTORAGE, "ana_args layout");
static_assert(__builtin_offsetof(ana_args, sampler) == ANA_ARGS_OFF_SAMPLER, "ana_args layout");
#endif
