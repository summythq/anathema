// SPDX-License-Identifier: MIT
// pipeline.mm: compute pipeline states (spec 04 §4.9). The function's AIR comes from -[MTLFunction bitcodeData]
// (PROBE.md §2); air2spv translates it once per pipeline state; Vulkan pipelines are made per threadgroup size and
// threadgroup memory lengths (specialization constants, air2spv/abi.h) and cached.
#import "runtime.h"
#import "texture.h"
#include <atomic>
#include <map>

@interface NSObject (AnaFunctionSPI)
- (id)bitcodeData; // MTLFunctionSPI
@end

std::vector<uint8_t> anaFunctionAIR(id<MTLFunction> fn)
{
	id bc = [(NSObject *)fn respondsToSelector:@selector(bitcodeData)] ? [(NSObject *)fn bitcodeData] : nil;
	__block std::vector<uint8_t> v;
	if ([bc isKindOfClass:[NSData class]]) {
		NSData *d = bc;
		v.assign((const uint8_t *)d.bytes, (const uint8_t *)d.bytes + d.length);
	} else if (bc) {
		dispatch_data_apply((dispatch_data_t)bc, ^bool(dispatch_data_t r, size_t off, const void *buf, size_t size) {
			v.insert(v.end(), (const uint8_t *)buf, (const uint8_t *)buf + size);
			return true;
		});
	}
	return v;
}

air2spv::Options anaTranslatorOptions(AnaVk *vk)
{
	air2spv::Options opt;
	opt.subgroupSize = vk->subgroup.subgroupSize;
	opt.float16 = vk->float16;
	opt.int8 = vk->int8;
	opt.float64 = vk->float64;
	opt.int16 = vk->int16;
	opt.storage8 = vk->storage8;
	opt.storage16 = vk->storage16;
	opt.minLod = vk->features.shaderResourceMinLod;
	opt.gatherExtended = vk->features.shaderImageGatherExtended;
	// debug (plist TranslatorOff = array of "float16", "int8", "int16", "float64"): translate as if the device lacked
	// them (wider types instead), to find driver differences in the code we generate; "bounds": no range checks on
	// buffer accesses
	static NSArray *off = [] {
		NSDictionary *pl = [NSDictionary dictionaryWithContentsOfFile:@"/Library/Preferences/net.summyt.anathema.metal.plist"];
		return [pl[@"TranslatorOff"] isKindOfClass:[NSArray class]] ? (NSArray *)pl[@"TranslatorOff"] : @[];
	}();
	if ([off containsObject:@"float16"]) opt.float16 = false;
	if ([off containsObject:@"int8"]) opt.int8 = false;
	if ([off containsObject:@"int16"]) opt.int16 = false;
	if ([off containsObject:@"float64"]) opt.float64 = false;
	if ([off containsObject:@"bounds"]) opt.boundsChecks = false;
	return opt;
}

// binaryFunctions and groups are left out: they name compiled code and call sites, which this layer does not have
std::vector<air2spv::Options::Linked> anaLinkedFunctions(MTLLinkedFunctions *lf, const char *what)
{
	std::vector<air2spv::Options::Linked> v;
	if (!lf)
		return v;
	NSMutableArray<id<MTLFunction>> *all = [NSMutableArray array];
	if (lf.functions) [all addObjectsFromArray:lf.functions];
	if ([lf respondsToSelector:@selector(privateFunctions)] && lf.privateFunctions) [all addObjectsFromArray:lf.privateFunctions];
	for (id<MTLFunction> f in all) {
		std::vector<uint8_t> air = anaFunctionAIR(f);
		if (air.empty() || !f.name) {
			anaLog("linked function %s (%s): no AIR, left out", f.name.UTF8String ?: "?", what);
			continue;
		}
		v.push_back({f.name.UTF8String, std::move(air)});
	}
	static std::atomic<int> logged{0};
	if (!v.empty() && logged++ < 4) // the first few: who builds pipelines from linked functions
		anaLog("%s linked functions: %zu, the first '%s' (%s)", what, v.size(), v[0].name.c_str(), getprogname());
	return v;
}

static std::vector<uint8_t> bytesOf(id bc)
{
	__block std::vector<uint8_t> v;
	if ([bc isKindOfClass:[NSData class]]) {
		NSData *d = bc;
		v.assign((const uint8_t *)d.bytes, (const uint8_t *)d.bytes + d.length);
	} else if (bc) {
		dispatch_data_apply((dispatch_data_t)bc, ^bool(dispatch_data_t r, size_t off, const void *buf, size_t size) {
			v.insert(v.end(), (const uint8_t *)buf, (const uint8_t *)buf + size);
			return true;
		});
	}
	return v;
}

void anaDumpShader(const std::string &name, const std::vector<uint8_t> &air, const std::vector<uint32_t> &spv); // render.mm

@implementation AnaComputePipeline {
	air2spv::KernelInfo _info;
	AnaMemRef _const;
	VkShaderModule _module;
	std::string _entry;
	NSUInteger _maxThreads;
	std::mutex _lock;
	std::map<std::vector<uint32_t>, VkPipeline> _variants;
	NSArray *_samplers; // constexpr samplers
	std::vector<uint32_t> _samplerSlots;
}

- (instancetype)initWithDevice:(AnaDevice *)d function:(id<MTLFunction>)fn descriptor:(MTLComputePipelineDescriptor *)desc
                         error:(NSError **)error
{
	if (!(self = [super initWithDevice:d]))
		return nil;
	AnaVk *vk = d.vk;
	if (fn.functionType != MTLFunctionTypeKernel) {
		if (error) *error = anaError(MTLLibraryErrorDomain, MTLLibraryErrorUnsupported, @"'%@' is not a kernel function", fn.name);
		return nil;
	}
	id bc = [(NSObject *)fn respondsToSelector:@selector(bitcodeData)] ? [(NSObject *)fn bitcodeData] : nil;
	std::vector<uint8_t> air = bytesOf(bc);
	if (air.empty()) {
		if (error) *error = anaError(MTLLibraryErrorDomain, MTLLibraryErrorInternal, @"function '%@' carries no AIR", fn.name);
		return nil;
	}
	air2spv::Options opt = anaTranslatorOptions(vk);
	opt.linked = anaLinkedFunctions(desc.linkedFunctions, "compute");
	std::vector<uint32_t> spv;
	std::string err;
	_entry = fn.name.UTF8String;
	NSDate *t0 = [NSDate date];
	if (!air2spv::translate(air.data(), air.size(), _entry, opt, spv, _info, err)) {
		// Metal's normal failure path, naming what is unsupported (spec 03 §1.3)
		if (error) *error = anaError(MTLLibraryErrorDomain, MTLLibraryErrorUnsupported, @"%@: %s", fn.name, err.c_str());
		return nil;
	}
	anaDumpShader(_entry, air, spv);
	if (!(_samplers = anaConstSamplers(d, _info, _samplerSlots))) {
		if (error) *error = anaError(MTLLibraryErrorDomain, MTLLibraryErrorInternal, @"%@: constexpr samplers", fn.name);
		return nil;
	}
	VkShaderModuleCreateInfo smi{VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO};
	smi.codeSize = spv.size() * 4;
	smi.pCode = spv.data();
	if (vk->vkCreateShaderModule(vk->dev, &smi, nullptr, &_module) != VK_SUCCESS) {
		if (error) *error = anaError(MTLLibraryErrorDomain, MTLLibraryErrorInternal, @"%@: vkCreateShaderModule failed", fn.name);
		return nil;
	}
	if (!_info.constantData.empty()) {
		AnaAlloc a;
		if (!vk->alloc(_info.constantData.size(), true, a)) {
			if (error) *error = anaError(MTLLibraryErrorDomain, MTLLibraryErrorInternal, @"out of memory");
			return nil;
		}
		memcpy(a.map, _info.constantData.data(), _info.constantData.size());
		_const = std::make_shared<AnaMem>(a);
	}
	// R4.9.11: min(1024, device, function attribute, descriptor), a multiple of 32
	NSUInteger m = std::min<NSUInteger>(1024, vk->props.limits.maxComputeWorkGroupInvocations);
	if (_info.maxTotalThreadsPerThreadgroup) m = std::min<NSUInteger>(m, _info.maxTotalThreadsPerThreadgroup);
	if (desc.maxTotalThreadsPerThreadgroup) m = std::min<NSUInteger>(m, desc.maxTotalThreadsPerThreadgroup);
	_maxThreads = m >= 32 ? m & ~(NSUInteger)31 : m;
	self.label = desc.label;
	anaLog("pipeline %s: %zu SPIR-V words in %.1f ms", _entry.c_str(), spv.size(), -t0.timeIntervalSinceNow * 1e3);
	return self;
}

- (void)dealloc
{
	AnaVk *vk = AnaVk::get();
	for (auto &v : _variants)
		vk->vkDestroyPipeline(vk->dev, v.second, nullptr);
	if (_module)
		vk->vkDestroyShaderModule(vk->dev, _module, nullptr);
}

- (air2spv::KernelInfo)info { return _info; }
- (AnaMemRef)constData { return _const; }
- (NSUInteger)maxTotalThreadsPerThreadgroup { return _maxThreads; }
- (NSUInteger)threadExecutionWidth { return 32; } // R4.9.10
- (NSUInteger)staticThreadgroupMemoryLength { return (_info.staticThreadgroupBytes + 15) & ~15u; }
- (NSUInteger)imageblockMemoryLengthForDimensions:(MTLSize)d { return 0; }
- (BOOL)supportIndirectCommandBuffers { return NO; }
- (BOOL)shaderValidationEnabled { return NO; }
- (MTLShaderValidation)shaderValidation { return MTLShaderValidationDefault; }

- (VkPipeline)variantForSize:(MTLSize)tg tgmem:(const uint32_t *)lengths error:(NSString **)err
{
	// threadgroup memory: the kernel's own first, then [[threadgroup(n)]] regions 16-byte aligned (spec 03 §5.1)
	std::vector<uint32_t> key{(uint32_t)tg.width, (uint32_t)tg.height, (uint32_t)tg.depth};
	uint32_t total = _info.staticThreadgroupBytes;
	std::vector<std::pair<uint32_t, uint32_t>> offs;
	for (auto &ta : _info.threadgroupArgs) {
		total = (total + 15) & ~15u;
		offs.push_back({ta.index, total});
		total += lengths[ta.index];
		key.push_back(lengths[ta.index]);
	}
	uint64_t threads = tg.width * tg.height * tg.depth;
	uint32_t scratch = 0;
	if (_info.simdEmulated) { // one word per thread after everything else (air2spv simd.cpp)
		total = (total + 15) & ~15u;
		scratch = total / 4;
		total += 4 * (uint32_t)threads;
	}
	total = (total + 63) & ~63u;
	AnaVk *vk = self.anaDevice.vk;
	if (total > vk->props.limits.maxComputeSharedMemorySize) {
		if (err) *err = [NSString stringWithFormat:@"%u bytes of threadgroup memory", total];
		return VK_NULL_HANDLE;
	}
	if (!threads || threads > _maxThreads) {
		if (err) *err = [NSString stringWithFormat:@"threadgroup %lux%lux%lu over the pipeline's %lu", (unsigned long)tg.width,
		                 (unsigned long)tg.height, (unsigned long)tg.depth, (unsigned long)_maxThreads];
		return VK_NULL_HANDLE;
	}
	// a threadgroup deeper than the device's per-axis limits runs as a flat one: the kernel derives its position
	// from the linear index and the requested shape in the argument block (spec 03 §7.2)
	const VkPhysicalDeviceLimits &l = vk->props.limits;
	MTLSize wg = tg;
	if (tg.width > l.maxComputeWorkGroupSize[0] || tg.height > l.maxComputeWorkGroupSize[1] || tg.depth > l.maxComputeWorkGroupSize[2])
		wg = MTLSizeMake(threads, 1, 1);
	std::lock_guard<std::mutex> g(_lock);
	auto it = _variants.find(key);
	if (it != _variants.end())
		return it->second;
	std::vector<uint32_t> data{(uint32_t)wg.width, (uint32_t)wg.height, (uint32_t)wg.depth, total ? total / 4 : 1};
	std::vector<VkSpecializationMapEntry> ents{{ANA_SPEC_TG_X, 0, 4}, {ANA_SPEC_TG_Y, 4, 4}, {ANA_SPEC_TG_Z, 8, 4}, {ANA_SPEC_TG_WORDS, 12, 4}};
	for (auto &o : offs) {
		ents.push_back({ANA_SPEC_TG_ARG_OFF + o.first, (uint32_t)data.size() * 4, 4});
		data.push_back(o.second);
	}
	if (wg.width != tg.width || wg.height != tg.height || wg.depth != tg.depth) {
		uint32_t req[3] = {(uint32_t)tg.width, (uint32_t)tg.height, (uint32_t)tg.depth};
		for (int i = 0; i < 3; i++) {
			ents.push_back({(uint32_t)(ANA_SPEC_REQ_X + i), (uint32_t)data.size() * 4, 4});
			data.push_back(req[i]);
		}
	}
	if (_info.simdEmulated) {
		ents.push_back({ANA_SPEC_SIMD_SCRATCH, (uint32_t)data.size() * 4, 4});
		data.push_back(scratch);
	}
	for (uint32_t k = 0; k < _samplerSlots.size(); k++) {
		ents.push_back({ANA_SPEC_CONST_SAMPLER + k, (uint32_t)data.size() * 4, 4});
		data.push_back(_samplerSlots[k]);
	}
	VkSpecializationInfo spec{(uint32_t)ents.size(), ents.data(), data.size() * 4, data.data()};
	VkComputePipelineCreateInfo ci{VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO};
	ci.stage.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
	ci.stage.stage = VK_SHADER_STAGE_COMPUTE_BIT;
	ci.stage.module = _module;
	ci.stage.pName = _entry.c_str();
	ci.stage.pSpecializationInfo = &spec;
	ci.layout = vk->layout;
	VkPipeline p = VK_NULL_HANDLE;
	VkResult r = vk->compile([&] { return vk->vkCreateComputePipelines(vk->dev, vk->pipelineCache, 1, &ci, nullptr, &p); }, _entry.c_str());
	if (r != VK_SUCCESS) {
		if (err) *err = [NSString stringWithFormat:@"vkCreateComputePipelines: %d", r];
		return VK_NULL_HANDLE;
	}
	_variants[key] = p;
	return p;
}
@end
