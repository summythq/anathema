// SPDX-License-Identifier: MIT
// formats.mm: the pixel format table of spec 04 §4.4.3 (direct mappings first; formats needing emulation are absent
// and refused) and the vertex formats of 03 §14.1 that Vulkan's vertex input takes directly.
#import "formats.h"

#define F(m, v, b, k, ...) {MTLPixelFormat##m, VK_FORMAT_##v, b, 1, 1, k, __VA_ARGS__}
#define C(m, v, b, w, h, srgb, twin) {MTLPixelFormat##m, VK_FORMAT_##v, b, w, h, 'f', false, false, srgb, true, MTLPixelFormat##twin}
static const AnaFormat kFormats[] = {
	F(A8Unorm, R8_UNORM, 1, 'f', false, false, false, true), // stored as R8: alpha swizzle on reads, .aaaa on writes
	F(R8Unorm, R8_UNORM, 1, 'f', false, false, false, false, MTLPixelFormatR8Unorm_sRGB),
	F(R8Unorm_sRGB, R8_SRGB, 1, 'f', false, false, true, false, MTLPixelFormatR8Unorm),
	F(R8Snorm, R8_SNORM, 1, 'f', false, false, false, false),
	F(R8Uint, R8_UINT, 1, 'u', false, false, false, false),
	F(R8Sint, R8_SINT, 1, 'i', false, false, false, false),
	F(R16Unorm, R16_UNORM, 2, 'f', false, false, false, false),
	F(R16Snorm, R16_SNORM, 2, 'f', false, false, false, false),
	F(R16Uint, R16_UINT, 2, 'u', false, false, false, false),
	F(R16Sint, R16_SINT, 2, 'i', false, false, false, false),
	F(R16Float, R16_SFLOAT, 2, 'f', false, false, false, false),
	F(RG8Unorm, R8G8_UNORM, 2, 'f', false, false, false, false, MTLPixelFormatRG8Unorm_sRGB),
	F(RG8Unorm_sRGB, R8G8_SRGB, 2, 'f', false, false, true, false, MTLPixelFormatRG8Unorm),
	F(RG8Snorm, R8G8_SNORM, 2, 'f', false, false, false, false),
	F(RG8Uint, R8G8_UINT, 2, 'u', false, false, false, false),
	F(RG8Sint, R8G8_SINT, 2, 'i', false, false, false, false),
	F(R32Uint, R32_UINT, 4, 'u', false, false, false, false),
	F(R32Sint, R32_SINT, 4, 'i', false, false, false, false),
	F(R32Float, R32_SFLOAT, 4, 'f', false, false, false, false),
	F(RG16Unorm, R16G16_UNORM, 4, 'f', false, false, false, false),
	F(RG16Snorm, R16G16_SNORM, 4, 'f', false, false, false, false),
	F(RG16Uint, R16G16_UINT, 4, 'u', false, false, false, false),
	F(RG16Sint, R16G16_SINT, 4, 'i', false, false, false, false),
	F(RG16Float, R16G16_SFLOAT, 4, 'f', false, false, false, false),
	F(RGBA8Unorm, R8G8B8A8_UNORM, 4, 'f', false, false, false, true, MTLPixelFormatRGBA8Unorm_sRGB),
	F(RGBA8Unorm_sRGB, R8G8B8A8_SRGB, 4, 'f', false, false, true, true, MTLPixelFormatRGBA8Unorm),
	F(RGBA8Snorm, R8G8B8A8_SNORM, 4, 'f', false, false, false, true),
	F(RGBA8Uint, R8G8B8A8_UINT, 4, 'u', false, false, false, true),
	F(RGBA8Sint, R8G8B8A8_SINT, 4, 'i', false, false, false, true),
	F(BGRA8Unorm, B8G8R8A8_UNORM, 4, 'f', false, false, false, true, MTLPixelFormatBGRA8Unorm_sRGB),
	F(BGRA8Unorm_sRGB, B8G8R8A8_SRGB, 4, 'f', false, false, true, true, MTLPixelFormatBGRA8Unorm),
	F(RGB10A2Unorm, A2B10G10R10_UNORM_PACK32, 4, 'f', false, false, false, true),
	F(RGB10A2Uint, A2B10G10R10_UINT_PACK32, 4, 'u', false, false, false, true),
	F(RG11B10Float, B10G11R11_UFLOAT_PACK32, 4, 'f', false, false, false, false),
	F(RGB9E5Float, E5B9G9R9_UFLOAT_PACK32, 4, 'f', false, false, false, false),
	F(BGR10A2Unorm, A2R10G10B10_UNORM_PACK32, 4, 'f', false, false, false, true),
	F(RG32Uint, R32G32_UINT, 8, 'u', false, false, false, false),
	F(RG32Sint, R32G32_SINT, 8, 'i', false, false, false, false),
	F(RG32Float, R32G32_SFLOAT, 8, 'f', false, false, false, false),
	F(RGBA16Unorm, R16G16B16A16_UNORM, 8, 'f', false, false, false, true),
	F(RGBA16Snorm, R16G16B16A16_SNORM, 8, 'f', false, false, false, true),
	F(RGBA16Uint, R16G16B16A16_UINT, 8, 'u', false, false, false, true),
	F(RGBA16Sint, R16G16B16A16_SINT, 8, 'i', false, false, false, true),
	F(RGBA16Float, R16G16B16A16_SFLOAT, 8, 'f', false, false, false, true),
	F(RGBA32Uint, R32G32B32A32_UINT, 16, 'u', false, false, false, true),
	F(RGBA32Sint, R32G32B32A32_SINT, 16, 'i', false, false, false, true),
	F(RGBA32Float, R32G32B32A32_SFLOAT, 16, 'f', false, false, false, true),
	F(Depth16Unorm, D16_UNORM, 2, 'f', true, false, false, false),
	F(Depth32Float, D32_SFLOAT, 4, 'f', true, false, false, false),
	F(Stencil8, S8_UINT, 1, 'u', false, true, false, false),
	F(Depth32Float_Stencil8, D32_SFLOAT_S8_UINT, 8, 'f', true, true, false, false),
	F(X32_Stencil8, D32_SFLOAT_S8_UINT, 8, 'u', false, true, false, false),
	// block compressed: sampled and copied, never drawn into. ASTC only where the driver has it (RADV decodes it on upload)
	C(BC1_RGBA, BC1_RGBA_UNORM_BLOCK, 8, 4, 4, false, BC1_RGBA_sRGB),
	C(BC1_RGBA_sRGB, BC1_RGBA_SRGB_BLOCK, 8, 4, 4, true, BC1_RGBA),
	C(BC2_RGBA, BC2_UNORM_BLOCK, 16, 4, 4, false, BC2_RGBA_sRGB),
	C(BC2_RGBA_sRGB, BC2_SRGB_BLOCK, 16, 4, 4, true, BC2_RGBA),
	C(BC3_RGBA, BC3_UNORM_BLOCK, 16, 4, 4, false, BC3_RGBA_sRGB),
	C(BC3_RGBA_sRGB, BC3_SRGB_BLOCK, 16, 4, 4, true, BC3_RGBA),
	C(BC4_RUnorm, BC4_UNORM_BLOCK, 8, 4, 4, false, Invalid),
	C(BC4_RSnorm, BC4_SNORM_BLOCK, 8, 4, 4, false, Invalid),
	C(BC5_RGUnorm, BC5_UNORM_BLOCK, 16, 4, 4, false, Invalid),
	C(BC5_RGSnorm, BC5_SNORM_BLOCK, 16, 4, 4, false, Invalid),
	C(BC6H_RGBFloat, BC6H_SFLOAT_BLOCK, 16, 4, 4, false, Invalid),
	C(BC6H_RGBUfloat, BC6H_UFLOAT_BLOCK, 16, 4, 4, false, Invalid),
	C(BC7_RGBAUnorm, BC7_UNORM_BLOCK, 16, 4, 4, false, BC7_RGBAUnorm_sRGB),
	C(BC7_RGBAUnorm_sRGB, BC7_SRGB_BLOCK, 16, 4, 4, true, BC7_RGBAUnorm),
	C(ASTC_4x4_LDR, ASTC_4x4_UNORM_BLOCK, 16, 4, 4, false, ASTC_4x4_sRGB),
	C(ASTC_4x4_sRGB, ASTC_4x4_SRGB_BLOCK, 16, 4, 4, true, ASTC_4x4_LDR),
	C(ASTC_5x4_LDR, ASTC_5x4_UNORM_BLOCK, 16, 5, 4, false, ASTC_5x4_sRGB),
	C(ASTC_5x4_sRGB, ASTC_5x4_SRGB_BLOCK, 16, 5, 4, true, ASTC_5x4_LDR),
	C(ASTC_5x5_LDR, ASTC_5x5_UNORM_BLOCK, 16, 5, 5, false, ASTC_5x5_sRGB),
	C(ASTC_5x5_sRGB, ASTC_5x5_SRGB_BLOCK, 16, 5, 5, true, ASTC_5x5_LDR),
	C(ASTC_6x5_LDR, ASTC_6x5_UNORM_BLOCK, 16, 6, 5, false, ASTC_6x5_sRGB),
	C(ASTC_6x5_sRGB, ASTC_6x5_SRGB_BLOCK, 16, 6, 5, true, ASTC_6x5_LDR),
	C(ASTC_6x6_LDR, ASTC_6x6_UNORM_BLOCK, 16, 6, 6, false, ASTC_6x6_sRGB),
	C(ASTC_6x6_sRGB, ASTC_6x6_SRGB_BLOCK, 16, 6, 6, true, ASTC_6x6_LDR),
	C(ASTC_8x5_LDR, ASTC_8x5_UNORM_BLOCK, 16, 8, 5, false, ASTC_8x5_sRGB),
	C(ASTC_8x5_sRGB, ASTC_8x5_SRGB_BLOCK, 16, 8, 5, true, ASTC_8x5_LDR),
	C(ASTC_8x6_LDR, ASTC_8x6_UNORM_BLOCK, 16, 8, 6, false, ASTC_8x6_sRGB),
	C(ASTC_8x6_sRGB, ASTC_8x6_SRGB_BLOCK, 16, 8, 6, true, ASTC_8x6_LDR),
	C(ASTC_8x8_LDR, ASTC_8x8_UNORM_BLOCK, 16, 8, 8, false, ASTC_8x8_sRGB),
	C(ASTC_8x8_sRGB, ASTC_8x8_SRGB_BLOCK, 16, 8, 8, true, ASTC_8x8_LDR),
	C(ASTC_10x5_LDR, ASTC_10x5_UNORM_BLOCK, 16, 10, 5, false, ASTC_10x5_sRGB),
	C(ASTC_10x5_sRGB, ASTC_10x5_SRGB_BLOCK, 16, 10, 5, true, ASTC_10x5_LDR),
	C(ASTC_10x6_LDR, ASTC_10x6_UNORM_BLOCK, 16, 10, 6, false, ASTC_10x6_sRGB),
	C(ASTC_10x6_sRGB, ASTC_10x6_SRGB_BLOCK, 16, 10, 6, true, ASTC_10x6_LDR),
	C(ASTC_10x8_LDR, ASTC_10x8_UNORM_BLOCK, 16, 10, 8, false, ASTC_10x8_sRGB),
	C(ASTC_10x8_sRGB, ASTC_10x8_SRGB_BLOCK, 16, 10, 8, true, ASTC_10x8_LDR),
	C(ASTC_10x10_LDR, ASTC_10x10_UNORM_BLOCK, 16, 10, 10, false, ASTC_10x10_sRGB),
	C(ASTC_10x10_sRGB, ASTC_10x10_SRGB_BLOCK, 16, 10, 10, true, ASTC_10x10_LDR),
	C(ASTC_12x10_LDR, ASTC_12x10_UNORM_BLOCK, 16, 12, 10, false, ASTC_12x10_sRGB),
	C(ASTC_12x10_sRGB, ASTC_12x10_SRGB_BLOCK, 16, 12, 10, true, ASTC_12x10_LDR),
	C(ASTC_12x12_LDR, ASTC_12x12_UNORM_BLOCK, 16, 12, 12, false, ASTC_12x12_sRGB),
	C(ASTC_12x12_sRGB, ASTC_12x12_SRGB_BLOCK, 16, 12, 12, true, ASTC_12x12_LDR),
};
#undef F
#undef C

const AnaFormat *anaFormat(MTLPixelFormat f)
{
	for (const AnaFormat &x : kFormats)
		if (x.mtl == f)
			return &x;
	return nullptr;
}

VkFormat anaVertexFormat(MTLVertexFormat f)
{
	switch (f) {
	case MTLVertexFormatUChar2: return VK_FORMAT_R8G8_UINT;
	case MTLVertexFormatUChar4: return VK_FORMAT_R8G8B8A8_UINT;
	case MTLVertexFormatChar2: return VK_FORMAT_R8G8_SINT;
	case MTLVertexFormatChar4: return VK_FORMAT_R8G8B8A8_SINT;
	case MTLVertexFormatUChar2Normalized: return VK_FORMAT_R8G8_UNORM;
	case MTLVertexFormatUChar4Normalized: return VK_FORMAT_R8G8B8A8_UNORM;
	case MTLVertexFormatChar2Normalized: return VK_FORMAT_R8G8_SNORM;
	case MTLVertexFormatChar4Normalized: return VK_FORMAT_R8G8B8A8_SNORM;
	case MTLVertexFormatUShort2: return VK_FORMAT_R16G16_UINT;
	case MTLVertexFormatUShort4: return VK_FORMAT_R16G16B16A16_UINT;
	case MTLVertexFormatShort2: return VK_FORMAT_R16G16_SINT;
	case MTLVertexFormatShort4: return VK_FORMAT_R16G16B16A16_SINT;
	case MTLVertexFormatUShort2Normalized: return VK_FORMAT_R16G16_UNORM;
	case MTLVertexFormatUShort4Normalized: return VK_FORMAT_R16G16B16A16_UNORM;
	case MTLVertexFormatShort2Normalized: return VK_FORMAT_R16G16_SNORM;
	case MTLVertexFormatShort4Normalized: return VK_FORMAT_R16G16B16A16_SNORM;
	case MTLVertexFormatHalf2: return VK_FORMAT_R16G16_SFLOAT;
	case MTLVertexFormatHalf4: return VK_FORMAT_R16G16B16A16_SFLOAT;
	case MTLVertexFormatFloat: return VK_FORMAT_R32_SFLOAT;
	case MTLVertexFormatFloat2: return VK_FORMAT_R32G32_SFLOAT;
	case MTLVertexFormatFloat3: return VK_FORMAT_R32G32B32_SFLOAT;
	case MTLVertexFormatFloat4: return VK_FORMAT_R32G32B32A32_SFLOAT;
	case MTLVertexFormatInt: return VK_FORMAT_R32_SINT;
	case MTLVertexFormatInt2: return VK_FORMAT_R32G32_SINT;
	case MTLVertexFormatInt3: return VK_FORMAT_R32G32B32_SINT;
	case MTLVertexFormatInt4: return VK_FORMAT_R32G32B32A32_SINT;
	case MTLVertexFormatUInt: return VK_FORMAT_R32_UINT;
	case MTLVertexFormatUInt2: return VK_FORMAT_R32G32_UINT;
	case MTLVertexFormatUInt3: return VK_FORMAT_R32G32B32_UINT;
	case MTLVertexFormatUInt4: return VK_FORMAT_R32G32B32A32_UINT;
	case MTLVertexFormatInt1010102Normalized: return VK_FORMAT_A2B10G10R10_SNORM_PACK32;
	case MTLVertexFormatUInt1010102Normalized: return VK_FORMAT_A2B10G10R10_UNORM_PACK32;
	case MTLVertexFormatUChar4Normalized_BGRA: return VK_FORMAT_B8G8R8A8_UNORM;
	case MTLVertexFormatUChar: return VK_FORMAT_R8_UINT;
	case MTLVertexFormatChar: return VK_FORMAT_R8_SINT;
	case MTLVertexFormatUCharNormalized: return VK_FORMAT_R8_UNORM;
	case MTLVertexFormatCharNormalized: return VK_FORMAT_R8_SNORM;
	case MTLVertexFormatUShort: return VK_FORMAT_R16_UINT;
	case MTLVertexFormatShort: return VK_FORMAT_R16_SINT;
	case MTLVertexFormatUShortNormalized: return VK_FORMAT_R16_UNORM;
	case MTLVertexFormatShortNormalized: return VK_FORMAT_R16_SNORM;
	case MTLVertexFormatHalf: return VK_FORMAT_R16_SFLOAT;
	case MTLVertexFormatFloatRG11B10: return VK_FORMAT_B10G11R11_UFLOAT_PACK32;
	case MTLVertexFormatFloatRGB9E5: return VK_FORMAT_E5B9G9R9_UFLOAT_PACK32;
	// 3-component 8/16-bit formats: in the table so a device that has them uses them; the caller checks
	// VK_FORMAT_FEATURE_VERTEX_BUFFER_BIT and refuses otherwise (shader fetch: later, 03 §14.1)
	case MTLVertexFormatUChar3: return VK_FORMAT_R8G8B8_UINT;
	case MTLVertexFormatChar3: return VK_FORMAT_R8G8B8_SINT;
	case MTLVertexFormatUChar3Normalized: return VK_FORMAT_R8G8B8_UNORM;
	case MTLVertexFormatChar3Normalized: return VK_FORMAT_R8G8B8_SNORM;
	case MTLVertexFormatUShort3: return VK_FORMAT_R16G16B16_UINT;
	case MTLVertexFormatShort3: return VK_FORMAT_R16G16B16_SINT;
	case MTLVertexFormatUShort3Normalized: return VK_FORMAT_R16G16B16_UNORM;
	case MTLVertexFormatShort3Normalized: return VK_FORMAT_R16G16B16_SNORM;
	case MTLVertexFormatHalf3: return VK_FORMAT_R16G16B16_SFLOAT;
	default: return VK_FORMAT_UNDEFINED;
	}
}
