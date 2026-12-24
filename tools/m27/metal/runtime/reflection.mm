// SPDX-License-Identifier: MIT
// Compute pipeline reflection from the AIR metadata (spec 04 R4.9.3, 02 §3.9 and §7.2): MTLBinding objects for
// buffers and threadgroup memory, and the deprecated MTLArgument list. Builtins are not bindings.
#import "runtime.h"

// MSL type names of plain scalars and vectors to MTLDataType; anything else (structs, arrays) is a struct
static MTLDataType dataTypeOf(const std::string &n)
{
	static const struct { const char *name; MTLDataType t; } k[] = {
		{"float", MTLDataTypeFloat}, {"float2", MTLDataTypeFloat2}, {"float3", MTLDataTypeFloat3}, {"float4", MTLDataTypeFloat4},
		{"half", MTLDataTypeHalf}, {"half2", MTLDataTypeHalf2}, {"half3", MTLDataTypeHalf3}, {"half4", MTLDataTypeHalf4},
		{"int", MTLDataTypeInt}, {"int2", MTLDataTypeInt2}, {"int3", MTLDataTypeInt3}, {"int4", MTLDataTypeInt4},
		{"uint", MTLDataTypeUInt}, {"uint2", MTLDataTypeUInt2}, {"uint3", MTLDataTypeUInt3}, {"uint4", MTLDataTypeUInt4},
		{"short", MTLDataTypeShort}, {"short2", MTLDataTypeShort2}, {"short4", MTLDataTypeShort4},
		{"ushort", MTLDataTypeUShort}, {"ushort2", MTLDataTypeUShort2}, {"ushort4", MTLDataTypeUShort4},
		{"char", MTLDataTypeChar}, {"char2", MTLDataTypeChar2}, {"char4", MTLDataTypeChar4},
		{"uchar", MTLDataTypeUChar}, {"uchar2", MTLDataTypeUChar2}, {"uchar4", MTLDataTypeUChar4},
		{"long", MTLDataTypeLong}, {"ulong", MTLDataTypeULong}, {"bool", MTLDataTypeBool},
		{"float2x2", MTLDataTypeFloat2x2}, {"float3x3", MTLDataTypeFloat3x3}, {"float4x4", MTLDataTypeFloat4x4},
	};
	for (auto &e : k)
		if (n == e.name) return e.t;
	return MTLDataTypeStruct;
}

@interface AnaBinding : NSObject <MTLBufferBinding, MTLThreadgroupBinding, MTLTextureBinding>
@property(nonatomic, copy) NSString *name;
@property(nonatomic) MTLBindingType type;
@property(nonatomic) MTLBindingAccess access;
@property(nonatomic) NSUInteger index;
@property(nonatomic, getter=isUsed) BOOL used;
@property(nonatomic, getter=isArgument) BOOL argument;
@property(nonatomic) NSUInteger bufferAlignment, bufferDataSize;
@property(nonatomic) MTLDataType bufferDataType;
@property(nonatomic) NSUInteger threadgroupMemoryAlignment, threadgroupMemoryDataSize;
@property(nonatomic) MTLTextureType textureType;
@property(nonatomic) MTLDataType textureDataType;
@property(nonatomic, getter=isDepthTexture) BOOL depthTexture;
@property(nonatomic) NSUInteger arrayLength;
@end
@implementation AnaBinding
- (MTLStructType *)bufferStructType { return nil; }   // member layouts: not derived yet
- (MTLPointerType *)bufferPointerType { return nil; }
@end

// MTLArgument (deprecated, still read by older clients): the getters answer from a binding
@interface AnaArgument : MTLArgument
@property(nonatomic, strong) AnaBinding *b;
@end
@implementation AnaArgument
- (NSString *)name { return _b.name; }
- (MTLArgumentType)type
{
	switch (_b.type) {
	case MTLBindingTypeThreadgroupMemory: return MTLArgumentTypeThreadgroupMemory;
	case MTLBindingTypeTexture: return MTLArgumentTypeTexture;
	case MTLBindingTypeSampler: return MTLArgumentTypeSampler;
	default: return MTLArgumentTypeBuffer;
	}
}
- (MTLTextureType)textureType { return _b.textureType; }
- (MTLDataType)textureDataType { return _b.textureDataType; }
- (BOOL)isDepthTexture { return _b.depthTexture; }
- (MTLBindingAccess)access { return _b.access; }
- (NSUInteger)index { return _b.index; }
- (BOOL)isActive { return _b.used; }
- (NSUInteger)bufferAlignment { return _b.bufferAlignment; }
- (NSUInteger)bufferDataSize { return _b.bufferDataSize; }
- (MTLDataType)bufferDataType { return _b.bufferDataType; }
- (MTLStructType *)bufferStructType { return nil; }
- (MTLPointerType *)bufferPointerType { return nil; }
- (NSUInteger)threadgroupMemoryAlignment { return _b.threadgroupMemoryAlignment; }
- (NSUInteger)threadgroupMemoryDataSize { return _b.threadgroupMemoryDataSize; }
- (NSUInteger)arrayLength { return _b.arrayLength ? _b.arrayLength : 1; }
@end

static NSArray *argumentsOf(NSArray *bindings);

@interface AnaComputeReflection : MTLComputePipelineReflection
@property(nonatomic, strong) NSArray<id<MTLBinding>> *anaBindings;
@end
@implementation AnaComputeReflection
- (NSArray<id<MTLBinding>> *)bindings { return _anaBindings; }
- (NSArray<MTLArgument *> *)arguments { return argumentsOf(_anaBindings); }
@end

// the texture type and data type from the MSL type name ("texture2d<float, sample>", "depth2d<float>", ...)
static void textureKind(const std::string &n, AnaBinding *b)
{
	struct { const char *p; MTLTextureType t; } kinds[] = {
		{"texture1d_array", MTLTextureType1DArray}, {"texture1d", MTLTextureType1D}, {"texture2d_ms_array", MTLTextureType2DMultisampleArray},
		{"texture2d_ms", MTLTextureType2DMultisample}, {"texture2d_array", MTLTextureType2DArray}, {"texture2d", MTLTextureType2D},
		{"texture3d", MTLTextureType3D}, {"texturecube_array", MTLTextureTypeCubeArray}, {"texturecube", MTLTextureTypeCube},
		{"texture_buffer", MTLTextureTypeTextureBuffer}, {"depth2d_ms_array", MTLTextureType2DMultisampleArray},
		{"depth2d_ms", MTLTextureType2DMultisample}, {"depth2d_array", MTLTextureType2DArray}, {"depth2d", MTLTextureType2D},
		{"depthcube_array", MTLTextureTypeCubeArray}, {"depthcube", MTLTextureTypeCube}};
	b.textureType = MTLTextureType2D;
	for (auto &k : kinds)
		if (n.rfind(k.p, 0) == 0) {
			b.textureType = k.t;
			break;
		}
	b.depthTexture = n.rfind("depth", 0) == 0;
	size_t lt = n.find('<');
	std::string e = lt == std::string::npos ? "float" : n.substr(lt + 1, n.find_first_of(",>", lt) - lt - 1);
	b.textureDataType = e == "half" ? MTLDataTypeHalf : e == "int" ? MTLDataTypeInt : e == "uint" ? MTLDataTypeUInt : e == "short" ? MTLDataTypeShort
	                  : e == "ushort" ? MTLDataTypeUShort : e == "ulong" ? MTLDataTypeULong : MTLDataTypeFloat;
}

// buffers, threadgroup memory, textures and samplers of one function, sorted by type and index
static NSArray *bindingsOf(const air2spv::KernelInfo &info)
{
	NSMutableArray *list = [NSMutableArray array];
	for (auto &ta : info.textures) {
		AnaBinding *b = [AnaBinding new];
		b.name = @(ta.argName.c_str());
		b.type = MTLBindingTypeTexture;
		b.access = ta.access == 2 ? MTLBindingAccessWriteOnly : ta.access == 3 ? MTLBindingAccessReadWrite : MTLBindingAccessReadOnly;
		b.index = ta.index;
		b.used = !ta.unused;
		b.argument = YES;
		b.arrayLength = ta.count;
		textureKind(ta.typeName, b);
		[list addObject:b];
	}
	for (auto &sa : info.samplers) {
		AnaBinding *b = [AnaBinding new];
		b.name = @(sa.argName.c_str());
		b.type = MTLBindingTypeSampler;
		b.access = MTLBindingAccessReadOnly;
		b.index = sa.index;
		b.used = YES;
		b.argument = YES;
		[list addObject:b];
	}
	for (auto &ba : info.buffers) {
		AnaBinding *b = [AnaBinding new];
		b.name = @(ba.argName.c_str());
		b.type = MTLBindingTypeBuffer;
		b.access = ba.write ? (ba.read ? MTLBindingAccessReadWrite : MTLBindingAccessWriteOnly) : MTLBindingAccessReadOnly;
		b.index = ba.index;
		b.used = !ba.unused;
		b.argument = YES;
		b.bufferAlignment = ba.typeAlign;
		b.bufferDataSize = ba.bufferSize ? ba.bufferSize : ba.typeSize;
		b.bufferDataType = dataTypeOf(ba.typeName);
		[list addObject:b];
	}
	for (auto &ta : info.threadgroupArgs) {
		AnaBinding *b = [AnaBinding new];
		b.name = @(ta.argName.c_str());
		b.type = MTLBindingTypeThreadgroupMemory;
		b.access = MTLBindingAccessReadWrite;
		b.index = ta.index;
		b.used = !ta.unused;
		b.argument = YES;
		b.threadgroupMemoryAlignment = ta.typeAlign;
		b.threadgroupMemoryDataSize = ta.typeSize;
		[list addObject:b];
	}
	[list sortUsingComparator:^NSComparisonResult(AnaBinding *x, AnaBinding *y) {
		if (x.type != y.type) return x.type < y.type ? NSOrderedAscending : NSOrderedDescending;
		return x.index < y.index ? NSOrderedAscending : x.index > y.index ? NSOrderedDescending : NSOrderedSame;
	}];
	return list;
}

static NSArray *argumentsOf(NSArray *bindings)
{
	NSMutableArray *a = [NSMutableArray array];
	for (AnaBinding *b in bindings) {
		AnaArgument *x = [AnaArgument alloc];
		x.b = b;
		[a addObject:x];
	}
	return a;
}

MTLComputePipelineReflection *anaComputeReflection(const air2spv::KernelInfo &info)
{
	AnaComputeReflection *r = [AnaComputeReflection alloc];
	r.anaBindings = bindingsOf(info);
	return r;
}

@interface AnaRenderReflection : MTLRenderPipelineReflection
@property(nonatomic, strong) NSArray<id<MTLBinding>> *vb, *fb;
@end
@implementation AnaRenderReflection
- (NSArray<id<MTLBinding>> *)vertexBindings { return _vb; }
- (NSArray<id<MTLBinding>> *)fragmentBindings { return _fb; }
- (NSArray<id<MTLBinding>> *)tileBindings { return @[]; }
- (NSArray<id<MTLBinding>> *)objectBindings { return @[]; }
- (NSArray<id<MTLBinding>> *)meshBindings { return @[]; }
- (NSArray<MTLArgument *> *)vertexArguments { return argumentsOf(_vb); }
- (NSArray<MTLArgument *> *)fragmentArguments { return argumentsOf(_fb); }
- (NSArray<MTLArgument *> *)tileArguments { return @[]; }
@end

MTLRenderPipelineReflection *anaRenderReflection(const air2spv::KernelInfo &vs, const air2spv::KernelInfo *fs)
{
	AnaRenderReflection *r = [AnaRenderReflection alloc];
	r.vb = bindingsOf(vs);
	r.fb = fs ? bindingsOf(*fs) : @[];
	return r;
}
