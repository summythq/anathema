// SPDX-License-Identifier: MIT
// textures.cpp: textures and samplers (spec 03 §10, §11; operand layouts 02 §9.3; constexpr samplers 02 §7.7).
//
// A texture is a 64-bit handle (abi.h): the sampled-image index in the low word, the storage-image index in the high
// word. A sampler is the base index of its group of variants. Images and samplers live in the bindless arrays of
// set 0; each image type the function uses is one runtime-array variable aliasing binding 0 (sampled) or 1 (storage).
// Sampling, gathers and plain reads go through the sampled view; writes and read_write reads through the storage view.
#include "abi.h"
#include "internal.h"

#include <llvm/IR/Constants.h>
#include <llvm/IR/Instructions.h>
#include <llvm/IR/Module.h>

#include <cmath>
#include <cstring>

using namespace llvm;

namespace air2spv {

namespace {

struct TexName {
	std::string op;     // sample, sample_compare, gather, gather_compare, read, write, get_width, ...
	bool depth = false; // depth* type
	bool grad = false;
	bool i16 = false;   // 16-bit integer coordinates
	char sign = 0;      // 's' / 'u' for integer texels
	spv::Dim dim = spv::Dim2D;
	bool arrayed = false, ms = false, cube = false, buffer = false;
	unsigned coords = 2; // components of the coordinate (without the array layer)
};

bool parseTexName(const std::string &full, TexName &tn)
{
	if (full.rfind("air.", 0) != 0)
		return false;
	std::string n = full.substr(4);
	size_t dot = n.find('.');
	std::string head = n.substr(0, dot);
	size_t p = head.find("_texture_");
	size_t len = 9;
	if (p == std::string::npos) {
		p = head.find("_depth_");
		len = 7;
		tn.depth = true;
	}
	if (p == std::string::npos)
		return false;
	tn.op = head.substr(0, p);
	std::string dim = head.substr(p + len);
	if (dim.size() > 5 && dim.compare(dim.size() - 5, 5, "_grad") == 0) {
		tn.grad = true;
		dim = dim.substr(0, dim.size() - 5);
	}
	if (tn.op.size() > 5 && tn.op.compare(tn.op.size() - 5, 5, "_grad") == 0) {
		tn.grad = true;
		tn.op = tn.op.substr(0, tn.op.size() - 5);
	}
	if (dim == "1d") { tn.dim = spv::Dim1D; tn.coords = 1; }
	else if (dim == "1d_array") { tn.dim = spv::Dim1D; tn.coords = 1; tn.arrayed = true; }
	else if (dim == "2d") {}
	else if (dim == "2d_array") tn.arrayed = true;
	else if (dim == "2d_ms") tn.ms = true;
	else if (dim == "2d_ms_array") { tn.ms = true; tn.arrayed = true; }
	else if (dim == "3d") { tn.dim = spv::Dim3D; tn.coords = 3; }
	else if (dim == "cube") { tn.dim = spv::DimCube; tn.coords = 3; tn.cube = true; }
	else if (dim == "cube_array") { tn.dim = spv::DimCube; tn.coords = 3; tn.cube = true; tn.arrayed = true; }
	else if (dim == "buffer_1d") { tn.dim = spv::DimBuffer; tn.coords = 1; tn.buffer = true; }
	else throw Unsupported("texture dimension '" + dim + "' (" + full + ")");
	while (dot != std::string::npos) {
		size_t next = n.find('.', dot + 1);
		std::string tok = n.substr(dot + 1, next == std::string::npos ? std::string::npos : next - dot - 1);
		if (tok == "i16") tn.i16 = true;
		else if (tok == "s" || tok == "u") tn.sign = tok[0];
		else if (tok == "device_coherent") {} // our storage accesses are device-scope already (VulkanMemoryModel availability below)
		dot = next;
	}
	return true;
}

// half-precision IEEE bits to float
float halfToFloat(uint16_t h)
{
	int e = (h >> 10) & 31, m = h & 1023;
	float v = e == 0 ? std::ldexp((float)m, -24) : e == 31 ? (m ? NAN : INFINITY) : std::ldexp((float)(m | 1024), e - 25);
	return h & 0x8000 ? -v : v;
}

} // namespace

bool Translator::isTextureCall(const std::string &name)
{
	TexName tn;
	return name == "air.get_read_sampler" || parseTexName(name, tn);
}

// ---- arguments and constexpr samplers ----

Id Translator::resourceArg(const ArgRole &r, Type *t, Argument *arg)
{
	auto num = [&](const char *k, unsigned i) -> uint32_t {
		auto *c = dyn_cast_or_null<ConstantAsMetadata>(r.keys.at(k)[i]);
		auto *ci = c ? dyn_cast<ConstantInt>(c->getValue()) : nullptr;
		if (!ci)
			throw Unsupported(std::string("malformed AIR: ") + k + " of a texture or sampler (function-constant indices are T3)");
		return (uint32_t)ci->getZExtValue();
	};
	auto str = [&](const char *k) { return r.has(k) ? mdString(r.keys.at(k)[0]) : std::string(); };
	if (r.role == "air.texture") {
		TextureArg ta;
		ta.index = num("air.location_index", 0);
		ta.count = num("air.location_index", 1);
		auto *at = dyn_cast<ArrayType>(t);
		bool byval = arg && byvalOff.count(arg);
		// array<texture*, N> [[texture(n)]]: N consecutive slots, passed as an array of handles or byval (T-AIR-54)
		if (!(t->isPointerTy() && ta.count == 1 && !byval) && !(at && at->getElementType()->isPointerTy() && at->getNumElements() == ta.count) && !byval)
			throw Unsupported("texture argument of type " + typeName(t) + " (" + str("air.arg_type_name") + ")");
		if (ta.index + ta.count > ANA_MAX_TEXTURES)
			throw Unsupported("texture argument [[texture(" + std::to_string(ta.index) + ")]] x" + std::to_string(ta.count));
		ta.access = r.has("air.read") ? 1 : r.has("air.write") ? 2 : r.has("air.read_write") ? 3 : 0;
		ta.unused = r.has("air.arg_unused");
		ta.typeName = str("air.arg_type_name");
		ta.argName = str("air.arg_name");
		info.textures.push_back(ta);
		auto handle = [&](uint32_t slot) {
			Id s = b.op(spv::OpUConvert, tU64, {argsU32(ANA_ARGS_OFF_TEXTURE + 4 * slot)});
			Id st = b.op(spv::OpUConvert, tU64, {argsU32(ANA_ARGS_OFF_TEXSTORAGE + 4 * slot)});
			return b.op(spv::OpBitwiseOr, tU64, {s, b.op(spv::OpShiftLeftLogical, tU64, {st, b.cU64(32)})});
		};
		if (byval) { // the handles into thread memory; the argument is their address
			uint32_t off = byvalOff.at(arg);
			Type *pt = PointerType::get(M.getContext(), 1);
			for (uint32_t k = 0; k < ta.count; k++)
				store(pt, 0, b.cU32(off + 8 * k), handle(ta.index + k), 8);
			return b.cU32(off);
		}
		if (!at)
			return handle(ta.index);
		std::vector<uint32_t> hs;
		for (uint32_t k = 0; k < ta.count; k++)
			hs.push_back(handle(ta.index + k));
		return b.op(spv::OpCompositeConstruct, mapType(t), hs);
	}
	if (r.role == "air.sampler") {
		SamplerArg sa;
		sa.index = num("air.location_index", 0);
		if (num("air.location_index", 1) != 1 || sa.index >= ANA_MAX_SAMPLERS)
			throw Unsupported("sampler argument [[sampler(" + std::to_string(sa.index) + ")]]");
		sa.argName = str("air.arg_name");
		info.samplers.push_back(sa);
		return b.op(spv::OpUConvert, tU64, {argsU32(ANA_ARGS_OFF_SAMPLER + 4 * sa.index)});
	}
	return 0;
}

// decodes !air.sampler_states (02 §7.7, R-AIR-33: unknown codes are refused)
static ConstSampler decodeSampler(const GlobalVariable *g)
{
	const Constant *init = g->getInitializer();
	uint64_t w0 = 0, w1 = 0;
	if (auto *ci = dyn_cast<ConstantInt>(init))
		w0 = ci->getZExtValue();
	else if (auto *cd = dyn_cast<ConstantDataArray>(init); cd && cd->getNumElements() == 2 && cd->getElementType()->isIntegerTy(64)) {
		w0 = cd->getElementAsInteger(0);
		w1 = cd->getElementAsInteger(1);
	} else if (isa<ConstantAggregateZero>(init)) {
	} else
		throw Unsupported("constexpr sampler '" + g->getName().str() + "' with an unknown encoding");
	auto f = [&](unsigned lo, unsigned n) { return (uint32_t)((w0 >> lo) & ((1ull << n) - 1)); };
	ConstSampler s;
	uint32_t border = f(56, 2);
	if (border > 2 || f(58, 2) > 2 || f(60, 3) || (w1 >> 16))
		throw Unsupported("constexpr sampler '" + g->getName().str() + "': unknown bits");
	s.borderColor = border; // transparent black 0, opaque black 1, opaque white 2 = MTLSamplerBorderColor
	auto addr = [&](uint32_t c) -> uint32_t {
		switch (c) {
		case 0: return border ? 5 : 4; // clamp_to_border / clamp_to_zero
		case 1: return 0;              // clamp_to_edge
		case 2: return 2;              // repeat
		case 3: return 3;              // mirrored_repeat
		default: throw Unsupported("constexpr sampler: address mode code " + std::to_string(c));
		}
	};
	s.sAddress = addr(f(0, 3));
	s.tAddress = addr(f(3, 3));
	s.rAddress = addr(f(6, 3));
	s.magFilter = f(9, 2);
	s.minFilter = f(11, 2);
	if (s.magFilter > 1 || s.minFilter > 1)
		throw Unsupported("constexpr sampler: bicubic filtering (T4)");
	s.mipFilter = f(13, 2);
	if (s.mipFilter > 2)
		throw Unsupported("constexpr sampler: mip filter code 3");
	s.pixelCoordinates = f(15, 1);
	static const uint32_t cmp[9] = {UINT32_MAX, 1 /* less */, 3 /* less_equal */, 4 /* greater */, 6 /* greater_equal */,
	                                2 /* equal */, 5 /* not_equal */, 7 /* always */, 0 /* never */};
	uint32_t c = f(16, 4);
	if (c == 0 || c > 8)
		throw Unsupported("constexpr sampler: compare function code " + std::to_string(c));
	s.compare = cmp[c];
	s.maxAnisotropy = f(20, 4) + 1;
	s.lodMin = halfToFloat((uint16_t)f(24, 16));
	s.lodMax = halfToFloat((uint16_t)f(40, 16));
	s.reduction = f(58, 2);
	s.lodBias = halfToFloat((uint16_t)(w1 & 0xffff));
	return s;
}

void Translator::collectSamplerStates()
{
	NamedMDNode *ss = M.getNamedMetadata("air.sampler_states");
	if (!ss)
		return;
	for (MDNode *n : ss->operands()) {
		if (n->getNumOperands() != 2 || mdString(n->getOperand(0)) != "air.sampler_state")
			throw Unsupported("malformed !air.sampler_states");
		auto *vm = dyn_cast_or_null<ValueAsMetadata>(n->getOperand(1));
		auto *gv = vm ? dyn_cast<GlobalVariable>(vm->getValue()) : nullptr;
		if (!gv || !gv->hasInitializer())
			throw Unsupported("malformed !air.sampler_states");
		if (constSamplerIdx.count(gv))
			continue;
		constSamplerIdx.emplace(gv, (uint32_t)info.constSamplers.size());
		info.constSamplers.push_back(decodeSampler(gv));
	}
}

Id Translator::constSampler(const GlobalVariable *g)
{
	auto it = constSamplerIdx.find(g);
	if (it == constSamplerIdx.end())
		return 0;
	auto c = vals.find(g);
	if (c != vals.end())
		return c->second;
	Id spec = b.cSpec(tU32, 0, ANA_SPEC_CONST_SAMPLER + it->second);
	Id h = b.cSpecOp(tU64, spv::OpUConvert, {spec});
	vals[g] = h;
	return h;
}

// ---- descriptors ----

Id Translator::imageArray(Id imageType, unsigned binding, const std::string &key)
{
	auto it = imageVars.find(key);
	if (it != imageVars.end())
		return it->second;
	b.capability(spv::CapabilityRuntimeDescriptorArray);
	Id arr = b.tRuntimeArray(imageType, 0);
	Id v = b.variable(b.tPtr(spv::StorageClassUniformConstant, arr), spv::StorageClassUniformConstant);
	b.decorate(v, spv::DecorationDescriptorSet, {0});
	b.decorate(v, spv::DecorationBinding, {binding});
	b.name(v, binding == 0 ? "ana_sampled" : binding == 1 ? "ana_storage" : binding == 3 ? "ana_texel" : "ana_storage_texel");
	interface.push_back(v);
	imageVars[key] = v;
	return v;
}

Id Translator::loadImage(Id handle, bool storage, Id imageType, const std::string &key, bool nonUniform, bool texelBuffer)
{
	// texture buffers: bindings 3 (uniform texel buffers) and 4 (storage texel buffers)
	Id var = imageArray(imageType, (texelBuffer ? 3 : 0) + (storage ? 1 : 0), key);
	Id h = storage ? b.op(spv::OpShiftRightLogical, tU64, {handle, b.cU64(32)}) : handle;
	Id idx = b.op(spv::OpUConvert, tU32, {h});
	Id ptr = b.op(spv::OpAccessChain, b.tPtr(spv::StorageClassUniformConstant, imageType), {var, idx});
	Id img = b.op(spv::OpLoad, imageType, {ptr});
	if (nonUniform) {
		b.capability(spv::CapabilityShaderNonUniform);
		b.capability(texelBuffer ? (storage ? spv::CapabilityStorageTexelBufferArrayNonUniformIndexing : spv::CapabilityUniformTexelBufferArrayNonUniformIndexing)
		             : storage ? spv::CapabilityStorageImageArrayNonUniformIndexing : spv::CapabilitySampledImageArrayNonUniformIndexing);
		for (Id x : {idx, ptr, img})
			b.decorate(x, spv::DecorationNonUniform);
	}
	return img;
}

Id Translator::loadSampler(Id handle, uint32_t variant, bool nonUniform)
{
	Id ts = b.tSampler();
	if (!samplerVar) {
		b.capability(spv::CapabilityRuntimeDescriptorArray);
		samplerVar = b.variable(b.tPtr(spv::StorageClassUniformConstant, b.tRuntimeArray(ts, 0)), spv::StorageClassUniformConstant);
		b.decorate(samplerVar, spv::DecorationDescriptorSet, {0});
		b.decorate(samplerVar, spv::DecorationBinding, {2});
		b.name(samplerVar, "ana_samplers");
		interface.push_back(samplerVar);
	}
	Id idx = b.op(spv::OpIAdd, tU32, {b.op(spv::OpBitwiseAnd, tU32, {b.op(spv::OpUConvert, tU32, {handle}), b.cU32(~ANA_SAMPLER_PIXEL)}), b.cU32(variant)});
	Id ptr = b.op(spv::OpAccessChain, b.tPtr(spv::StorageClassUniformConstant, ts), {samplerVar, idx});
	Id s = b.op(spv::OpLoad, ts, {ptr});
	if (nonUniform) {
		b.capability(spv::CapabilityShaderNonUniform);
		b.capability(spv::CapabilitySampledImageArrayNonUniformIndexing);
		for (Id x : {idx, ptr, s})
			b.decorate(x, spv::DecorationNonUniform);
	}
	return s;
}

// ---- the operations ----

Id Translator::textureCall(CallInst *ci, const std::string &name)
{
	if (name == "air.get_read_sampler")
		return b.cU64(0); // reads take no sampler
	TexName tn;
	if (!parseTexName(name, tn))
		return 0;
	const unsigned nargs = ci->arg_size();
	auto A = [&](unsigned i) -> Value * {
		if (i >= nargs)
			throw Unsupported("unexpected operand layout of " + name);
		return ci->getArgOperand(i);
	};
	auto constInt = [&](Value *v) -> int64_t {
		auto *c = dyn_cast<ConstantInt>(v);
		if (!c)
			throw Unsupported("non-constant operand of " + name);
		return c->getSExtValue();
	};
	auto isZero = [&](Value *v) { return isa<Constant>(v) && cast<Constant>(v)->isNullValue(); };
	// handles straight from an argument (or constants) are dynamically uniform; anything else may differ per invocation
	auto uniform = [&](Value *v) {
		v = v->stripPointerCasts();
		if (auto *c = dyn_cast<CallInst>(v))
			return c->getCalledFunction() && c->getCalledFunction()->getName() == "air.get_read_sampler";
		return isa<Argument>(v) || isa<Constant>(v);
	};
	if (tn.op == "get_null") // a default-constructed texture (MSL 2.9): handle 0, which is_null_texture tests
		return b.cU64(0);
	Value *texV = A(0);
	Id tex = value(texV);
	bool nu = !uniform(texV);

	Id f32 = b.tFloat(32);
	Id v4f = b.tVec(f32, 4);
	// the u32 form of an integer coordinate-like operand (16-bit with .i16)
	auto u32of = [&](Value *v) {
		Id x = value(v);
		Type *st = v->getType()->getScalarType();
		if (!st->isIntegerTy())
			throw Unsupported("integer operand expected in " + name);
		if (st->getIntegerBitWidth() == 32)
			return x;
		unsigned n = isa<FixedVectorType>(v->getType()) ? cast<FixedVectorType>(v->getType())->getNumElements() : 1;
		return b.op(spv::OpUConvert, n == 1 ? tU32 : b.tVec(tU32, n), {x});
	};
	auto f32of = [&](Value *v) {
		Id x = value(v);
		if (!v->getType()->getScalarType()->isHalfTy())
			return x;
		unsigned n = isa<FixedVectorType>(v->getType()) ? cast<FixedVectorType>(v->getType())->getNumElements() : 1;
		return b.op(spv::OpFConvert, n == 1 ? f32 : b.tVec(f32, n), {x});
	};
	// a vector of n components from a coordinate and an extra component
	auto append = [&](Id c, unsigned n, Id comp, Id compType) {
		return b.op(spv::OpCompositeConstruct, b.tVec(compType, n + 1), {c, comp});
	};

	// the texel's numeric class, from the LLVM type of the result or of the written value
	Type *texelT = nullptr;
	if (tn.op == "write") {
		// texel operand found below
	} else if (auto *st = dyn_cast<StructType>(ci->getType()))
		texelT = st->getElementType(0);
	else
		texelT = ci->getType();
	auto classOf = [&](Type *tt) {
		Type *s = tt->getScalarType();
		return s->isFloatingPointTy() ? 'f' : tn.sign == 's' ? 's' : 'u';
	};
	auto compType = [&](char k) { return k == 'f' ? f32 : b.tInt(32, k == 's'); };
	auto imageType = [&](char k, unsigned depthFlag, bool storage, spv::Dim dim, bool arrayed) {
		if (dim == spv::Dim1D)
			b.capability(storage ? spv::CapabilityImage1D : spv::CapabilitySampled1D);
		if (dim == spv::DimBuffer)
			b.capability(storage ? spv::CapabilityImageBuffer : spv::CapabilitySampledBuffer);
		if (dim == spv::DimCube && arrayed && !storage)
			b.capability(spv::CapabilitySampledCubeArray);
		if (storage && tn.ms)
			b.capability(spv::CapabilityStorageImageMultisample);
		return b.tImage(compType(k), dim, depthFlag, arrayed, tn.ms, storage ? 2 : 1);
	};
	auto keyOf = [&](Id it) { return std::to_string(it); };
	// a result texel (vec4 or depth scalar of the image's component type) into the LLVM result
	auto finish = [&](Id r, char k, Id rType) -> Id {
		Type *rt = ci->getType();
		Type *tt = isa<StructType>(rt) ? cast<StructType>(rt)->getElementType(0) : rt;
		Id texel = r;
		if (!isa<FixedVectorType>(tt) && b.tVec(compType(k), 4) == rType)
			texel = b.op(spv::OpCompositeExtract, compType(k), {r, 0});
		Type *st = tt->getScalarType();
		unsigned n = isa<FixedVectorType>(tt) ? cast<FixedVectorType>(tt)->getNumElements() : 1;
		if (n != 1 && n != 4)
			throw Unsupported("texel type " + typeName(tt));
		if (k == 'f') {
			if (st->isHalfTy())
				texel = b.op(spv::OpFConvert, mapType(tt), {texel});
		} else {
			Id u32t = n == 1 ? tU32 : b.tVec(tU32, 4);
			texel = b.op(spv::OpBitcast, u32t, {texel});
			if (st->getIntegerBitWidth() != 32)
				texel = b.op(k == 's' ? spv::OpSConvert : spv::OpUConvert, mapType(tt), {texel});
		}
		if (auto *s = dyn_cast<StructType>(rt)) // {texel, i8 residency}: always resident
			return b.op(spv::OpCompositeConstruct, mapType(rt), {texel, b.cInt(mapType(s->getElementType(1)), 1)});
		return texel;
	};

	// ---- texture buffers (03 §10.9): fetch / read / write by index, width
	if (tn.buffer) {
		auto img = [&](char k, bool storage) {
			Id it = imageType(k, 0, storage, spv::DimBuffer, false);
			return std::make_pair(it, loadImage(tex, storage, it, keyOf(it) + "t", nu, true));
		};
		if (tn.op == "get_width") {
			b.capability(spv::CapabilityImageQuery);
			Id hasU = b.op(spv::OpINotEqual, tBool, {b.op(spv::OpUConvert, tU32, {tex}), b.cU32(0)});
			Id w = b.op(spv::OpSelect, tU32, {hasU, b.op(spv::OpImageQuerySize, tU32, {img('f', false).second}),
			                                  b.op(spv::OpImageQuerySize, tU32, {img('f', true).second})});
			return ci->getType()->isIntegerTy(16) ? b.op(spv::OpUConvert, mapType(ci->getType()), {w}) : w;
		}
		if (tn.op == "read") {
			unsigned i = 1;
			if (nargs > 1 && A(1)->getType()->isPointerTy()) i++; // sampler
			Id coord = u32of(A(i++));
			int64_t access = constInt(A(i++));
			if (i != nargs)
				throw Unsupported("unexpected operand layout of " + name);
			char k = classOf(texelT);
			Id rType = b.tVec(compType(k), 4);
			Id r;
			if (access == 3) {
				b.capability(spv::CapabilityStorageImageReadWithoutFormat);
				r = b.op(spv::OpImageRead, rType, {img(k, true).second, coord});
			} else
				r = b.op(spv::OpImageFetch, rType, {img(k, false).second, coord});
			return finish(r, k, rType);
		}
		if (tn.op == "write") {
			Id coord = u32of(A(1));
			Value *texelV = A(2);
			(void)A(3);
			if (nargs != 4)
				throw Unsupported("unexpected operand layout of " + name);
			texelT = texelV->getType();
			char k = classOf(texelT);
			Id texel = value(texelV);
			Type *st = texelT->getScalarType();
			if (k == 'f') {
				if (st->isHalfTy()) texel = b.op(spv::OpFConvert, v4f, {texel});
			} else if (st->getIntegerBitWidth() != 32)
				texel = b.op(k == 's' ? spv::OpSConvert : spv::OpUConvert, b.tVec(b.tInt(32, k == 's'), 4), {texel});
			else if (k == 's')
				texel = b.op(spv::OpBitcast, b.tVec(b.tInt(32, true), 4), {texel});
			b.capability(spv::CapabilityStorageImageWriteWithoutFormat);
			guarded([&] { b.opNoResult(spv::OpImageWrite, {img(k, true).second, coord, texel}); });
			return 0;
		}
		if (tn.op == "is_null") {
			Id z = b.op(spv::OpIEqual, tBool, {tex, b.cU64(0)});
			return ci->getType()->isIntegerTy(1) ? z : boolToInt(z, ci->getType());
		}
		if (tn.op == "fence") {
			b.opNoResult(spv::OpMemoryBarrier, {b.cU32(spv::ScopeDevice), b.cU32(spv::MemorySemanticsAcquireReleaseMask | spv::MemorySemanticsImageMemoryMask)});
			return 0;
		}
		throw Unsupported("texture buffer operation " + name);
	}

	// ---- size queries (03 §10.5)
	if (tn.op.rfind("get_", 0) == 0) {
		std::string what = tn.op.substr(4);
		b.capability(spv::CapabilityImageQuery);
		char k = 'f'; // the component type does not matter for queries; a float image of the right shape
		Id lod = nargs > 1 ? u32of(A(1)) : b.cU32(0);
		Id it = imageType(k, 0, false, tn.dim, tn.arrayed);
		Id img = loadImage(tex, false, it, keyOf(it), nu);
		Id st = imageType(k, 0, true, tn.cube ? spv::Dim2D : tn.dim, tn.arrayed || tn.cube);
		Id simg = loadImage(tex, true, st, keyOf(st), nu);
		unsigned n = tn.coords - (tn.cube ? 1 : 0) + (tn.arrayed ? 1 : 0); // components the size query returns
		Id sizeT = n == 1 ? tU32 : b.tVec(tU32, n);
		Id hasSampled = b.op(spv::OpINotEqual, tBool, {b.op(spv::OpUConvert, tU32, {tex}), b.cU32(0)});
		Id r = 0;
		if (what == "num_mip_levels") {
			r = b.op(spv::OpSelect, tU32, {hasSampled, tn.ms ? b.cU32(1) : b.op(spv::OpImageQueryLevels, tU32, {img}), b.cU32(1)});
		} else if (what == "num_samples") {
			if (!tn.ms)
				r = b.cU32(1);
			else
				r = b.op(spv::OpSelect, tU32, {hasSampled, b.op(spv::OpImageQuerySamples, tU32, {img}), b.op(spv::OpImageQuerySamples, tU32, {simg})});
		} else {
			Id sz = tn.ms ? b.op(spv::OpImageQuerySize, sizeT, {img}) : b.op(spv::OpImageQuerySizeLod, sizeT, {img, lod});
			// storage views hold one level and show cubes as 2D arrays of 6 x n layers
			unsigned sn = (tn.dim == spv::Dim1D ? 1 : tn.dim == spv::Dim3D ? 3 : 2) + (tn.arrayed || tn.cube ? 1 : 0);
			Id ssz = b.op(spv::OpImageQuerySize, sn == 1 ? tU32 : b.tVec(tU32, sn), {simg});
			auto comp = [&](Id v, unsigned cnt, unsigned i) { return cnt == 1 ? v : b.op(spv::OpCompositeExtract, tU32, {v, i}); };
			unsigned i = what == "width" ? 0 : what == "height" ? 1 : what == "depth" ? 2 : UINT32_MAX;
			if (what == "array_size")
				i = n - 1;
			if (i == UINT32_MAX || i >= n)
				throw Unsupported("texture query " + name);
			Id fromS = comp(ssz, sn, what == "array_size" ? sn - 1 : std::min(i, sn - 1));
			if (what == "array_size" && tn.cube)
				fromS = b.op(spv::OpUDiv, tU32, {fromS, b.cU32(6)});
			r = b.op(spv::OpSelect, tU32, {hasSampled, comp(sz, n, i), fromS});
		}
		Type *rt = ci->getType();
		if (rt->isIntegerTy(16))
			r = b.op(spv::OpUConvert, mapType(rt), {r});
		else if (!rt->isIntegerTy(32))
			throw Unsupported("texture query result " + typeName(rt));
		return r;
	}
	if (tn.op == "is_null") {
		Id z = b.op(spv::OpIEqual, tBool, {tex, b.cU64(0)});
		return ci->getType()->isIntegerTy(1) ? z : boolToInt(z, ci->getType());
	}
	if (tn.op == "fence") {
		// writes of this thread become visible to its later reads (MSL §6.13 fence())
		b.opNoResult(spv::OpMemoryBarrier, {b.cU32(spv::ScopeDevice), b.cU32(spv::MemorySemanticsAcquireReleaseMask | spv::MemorySemanticsImageMemoryMask)});
		return 0;
	}

	// ---- writes (03 §10.8): storage view; cube faces through its 2D-array form
	if (tn.op == "write") {
		unsigned i = 1;
		Id coord = u32of(A(i++));
		Id layer = 0;
		if (tn.cube) {
			layer = u32of(A(i++));
			if (tn.arrayed)
				layer = b.op(spv::OpIAdd, tU32, {layer, b.op(spv::OpIMul, tU32, {u32of(A(i++)), b.cU32(6)})});
		} else if (tn.arrayed)
			layer = u32of(A(i++));
		Value *texelV = A(i++);
		texelT = texelV->getType();
		char k = classOf(texelT);
		Value *lodV = nargs - i == 2 ? A(i++) : nullptr;
		(void)A(i++); // access
		if (i != nargs)
			throw Unsupported("unexpected operand layout of " + name);
		if (lodV && !isZero(lodV))
			info.notes.push_back("texture write to a non-zero level goes to the view's first level (" + name + ")");
		Id st = imageType(k, 0, true, tn.cube ? spv::Dim2D : tn.dim, tn.arrayed || tn.cube);
		Id texel = value(texelV);
		Type *s = texelT->getScalarType();
		if (k == 'f') {
			if (s->isHalfTy()) texel = b.op(spv::OpFConvert, v4f, {texel});
		} else {
			if (s->getIntegerBitWidth() != 32)
				texel = b.op(k == 's' ? spv::OpSConvert : spv::OpUConvert, b.tVec(b.tInt(32, k == 's'), 4), {texel});
			else if (k == 's')
				texel = b.op(spv::OpBitcast, b.tVec(b.tInt(32, true), 4), {texel});
		}
		if (layer)
			coord = append(coord, tn.coords, layer, tU32);
		b.capability(spv::CapabilityStorageImageWriteWithoutFormat);
		guarded([&] {
			Id img = loadImage(tex, true, st, keyOf(st), nu);
			b.opNoResult(spv::OpImageWrite, {img, coord, texel});
		});
		return 0;
	}

	// ---- reads (03 §10.2, §10.7): sampled view with a fetch; read_write through the storage view
	if (tn.op == "read") {
		unsigned i = 1;
		bool withSampler = nargs > 1 && A(1)->getType()->isPointerTy() && A(1)->getType()->getPointerAddressSpace() == 2;
		if (withSampler) i++;
		if (tn.depth) i++; // depth word
		Id coord = u32of(A(i++));
		if (tn.cube) {
			// no fetch from cube images: sample the texel's centre direction at that level with a nearest sampler
			// (the default sampler group), which returns exactly that texel (03 §10.7)
			Id face = u32of(A(i++));
			Id cubeIdx = tn.arrayed ? u32of(A(i++)) : 0;
			Value *lodV = A(i++);
			int64_t access = constInt(A(i++));
			if (i != nargs || access == 3)
				throw Unsupported(access == 3 ? "read_write cube textures" : "unexpected operand layout of " + name);
			char k = classOf(texelT);
			b.capability(spv::CapabilityImageQuery);
			Id it = imageType(k, 0, false, tn.dim, tn.arrayed);
			Id img = loadImage(tex, false, it, keyOf(it), nu);
			Id lod = u32of(lodV);
			Id v2u = b.tVec(tU32, 2), v2f = b.tVec(f32, 2);
			Id sz = b.op(spv::OpImageQuerySizeLod, tn.arrayed ? b.tVec(tU32, 3) : v2u, {img, lod});
			if (tn.arrayed)
				sz = b.op(spv::OpVectorShuffle, v2u, {sz, sz, 0, 1});
			Id half = b.cFloatBits(f32, 0x3f000000), one = b.cFloatBits(f32, 0x3f800000), two = b.cFloatBits(f32, 0x40000000);
			Id st = b.op(spv::OpFAdd, v2f, {b.op(spv::OpConvertUToF, v2f, {coord}), b.cComposite(v2f, {half, half})});
			st = b.op(spv::OpFDiv, v2f, {st, b.op(spv::OpConvertUToF, v2f, {sz})});
			st = b.op(spv::OpFSub, v2f, {b.op(spv::OpFMul, v2f, {st, b.cComposite(v2f, {two, two})}), b.cComposite(v2f, {one, one})});
			Id S = b.op(spv::OpCompositeExtract, f32, {st, 0}), T = b.op(spv::OpCompositeExtract, f32, {st, 1});
			Id nS = b.op(spv::OpFNegate, f32, {S}), nT = b.op(spv::OpFNegate, f32, {T}), nOne = b.op(spv::OpFNegate, f32, {one});
			Id v3 = b.tVec(f32, 3);
			// +X (1,-t,-s), -X (-1,-t,s), +Y (s,1,t), -Y (s,-1,-t), +Z (s,-t,1), -Z (-s,-t,-1)
			Id dirs[6] = {b.op(spv::OpCompositeConstruct, v3, {one, nT, nS}), b.op(spv::OpCompositeConstruct, v3, {nOne, nT, S}),
			              b.op(spv::OpCompositeConstruct, v3, {S, one, T}), b.op(spv::OpCompositeConstruct, v3, {S, nOne, nT}),
			              b.op(spv::OpCompositeConstruct, v3, {S, nT, one}), b.op(spv::OpCompositeConstruct, v3, {nS, nT, nOne})};
			Id dir = dirs[5];
			for (int f = 4; f >= 0; f--)
				dir = b.op(spv::OpSelect, v3, {b.op(spv::OpIEqual, tBool, {face, b.cU32((uint32_t)f)}), dirs[f], dir});
			if (tn.arrayed)
				dir = append(dir, 3, b.op(spv::OpConvertUToF, f32, {cubeIdx}), f32);
			Id si = b.op(spv::OpSampledImage, b.tSampledImage(it),
			             {img, loadSampler(b.cU64(0), ANA_SAMPLER_UNCLAMPED + (k == 'f' ? ANA_SAMPLER_PLAIN : ANA_SAMPLER_INTEGER), false)});
			if (nu) b.decorate(si, spv::DecorationNonUniform);
			Id rType = b.tVec(compType(k), 4);
			Id r = b.op(spv::OpImageSampleExplicitLod, rType, {si, dir, spv::ImageOperandsLodMask, b.op(spv::OpConvertUToF, f32, {lod})});
			return finish(r, k, rType);
		}
		Id layer = tn.arrayed ? u32of(A(i++)) : 0;
		// the offset of the current form: 2D/3D, not multisampled; the layout tells by its length
		Value *offV = nullptr;
		if (withSampler && !tn.ms && tn.dim != spv::Dim1D && nargs - i == 3)
			offV = A(i++);
		Value *lodV = A(i++);
		int64_t access = constInt(A(i++));
		if (i != nargs)
			throw Unsupported("unexpected operand layout of " + name);
		if (offV && !isZero(offV))
			coord = b.op(spv::OpIAdd, tn.coords == 1 ? tU32 : b.tVec(tU32, tn.coords), {coord, u32of(offV)});
		if (layer)
			coord = append(coord, tn.coords, layer, tU32);
		char k = classOf(texelT);
		bool storage = access == 3;
		Id it = imageType(k, 0, storage, tn.dim, tn.arrayed);
		Id rType = b.tVec(compType(k), 4);
		Id r;
		if (storage) {
			b.capability(spv::CapabilityStorageImageReadWithoutFormat);
			Id img = loadImage(tex, true, it, keyOf(it), nu);
			if (tn.ms)
				r = b.op(spv::OpImageRead, rType, {img, coord, spv::ImageOperandsSampleMask, u32of(lodV)});
			else
				r = b.op(spv::OpImageRead, rType, {img, coord});
		} else {
			Id img = loadImage(tex, false, it, keyOf(it), nu);
			r = b.op(spv::OpImageFetch, rType, {img, coord, tn.ms ? spv::ImageOperandsSampleMask : spv::ImageOperandsLodMask, u32of(lodV)});
		}
		return finish(r, k, rType);
	}

	// ---- samples and gathers (03 §10.6)
	bool gather = tn.op == "gather" || tn.op == "gather_compare";
	bool compare = tn.op == "sample_compare" || tn.op == "gather_compare";
	if (tn.op != "sample" && !compare && !gather && tn.op != "calculate_clamped_lod" && tn.op != "calculate_unclamped_lod")
		throw Unsupported("texture operation " + name);
	Value *smpV = A(1);
	Id smp = value(smpV);
	bool snu = !uniform(smpV);
	const ConstSampler *cs = nullptr;
	if (auto *g = dyn_cast<GlobalVariable>(smpV->stripPointerCasts()))
		if (constSampler(g))
			cs = &info.constSamplers[constSamplerIdx.at(g)];
	unsigned i = 2;
	if (tn.depth && tn.op != "calculate_clamped_lod" && tn.op != "calculate_unclamped_lod") i++; // depth word
	Value *coordV = A(i++);
	Id coord = f32of(coordV);
	char k = classOf(texelT);
	if (tn.op == "calculate_clamped_lod" || tn.op == "calculate_unclamped_lod") {
		if (stage != Stage::Fragment)
			throw Unsupported(name + " outside a fragment function");
		b.capability(spv::CapabilityImageQuery);
		Id it = imageType('f', 0, false, tn.dim, tn.arrayed);
		Id img = loadImage(tex, false, it, keyOf(it), nu);
		Id si = b.op(spv::OpSampledImage, b.tSampledImage(it), {img, loadSampler(smp, ANA_SAMPLER_PLAIN, snu)});
		if (nu || snu) b.decorate(si, spv::DecorationNonUniform);
		Id q = b.op(spv::OpImageQueryLod, b.tVec(f32, 2), {si, coord});
		return b.op(spv::OpCompositeExtract, f32, {q, tn.op == "calculate_clamped_lod" ? 0u : 1u});
	}
	Id layer = tn.arrayed ? u32of(A(i++)) : 0;
	Id dref = compare ? f32of(A(i++)) : 0;
	Value *dxV = nullptr, *dyV = nullptr, *minLodV = nullptr, *offPresentV = nullptr, *offV = nullptr, *lodModeV = nullptr, *lodV = nullptr;
	Value *compV = nullptr;
	if (tn.grad) {
		dxV = A(i++);
		dyV = A(i++);
		minLodV = A(i++);
	}
	if (!tn.cube) {
		offPresentV = A(i++);
		offV = A(i++);
	}
	if (gather) {
		if (!tn.depth)
			compV = A(i++);
	} else if (!tn.grad) {
		lodModeV = A(i++);
		lodV = A(i++);
		if (nargs - i == 2) // AIR 2.1 and older have no min-LOD-clamp operand (T-AIR-76)
			minLodV = A(i++);
	}
	(void)A(i++); // access
	if (i != nargs)
		throw Unsupported("unexpected operand layout of " + name);

	// pixel coordinates of a constexpr sampler: divide by the level-0 size, sample normalized (03 §11.3)
	auto normalizedCoord = [&](Id img, Id c) {
		if (!cs || !cs->pixelCoordinates)
			return c;
		b.capability(spv::CapabilityImageQuery);
		unsigned n = tn.coords;
		Id sz = b.op(spv::OpImageQuerySizeLod, n == 1 ? tU32 : b.tVec(tU32, n + (tn.arrayed ? 1 : 0)), {img, b.cU32(0)});
		if (tn.arrayed)
			sz = n == 1 ? b.op(spv::OpCompositeExtract, tU32, {sz, 0}) : b.op(spv::OpVectorShuffle, b.tVec(tU32, n), {sz, sz, 0, 1});
		Id fsz = b.op(spv::OpConvertUToF, n == 1 ? f32 : b.tVec(f32, n), {sz});
		return fop(spv::OpFDiv, n == 1 ? f32 : b.tVec(f32, n), {c, fsz});
	};

	bool levelMode = false;
	if (lodModeV)
		levelMode = constInt(lodModeV) != 0; // 0: bias (implicit LOD in fragments), 1: level
	bool explicitLod = tn.grad ? false : (levelMode || stage != Stage::Fragment);
	uint32_t variant = compare ? ANA_SAMPLER_COMPARE : k != 'f' ? ANA_SAMPLER_INTEGER : ANA_SAMPLER_PLAIN;
	if (explicitLod && !gather && !tn.grad)
		variant += ANA_SAMPLER_UNCLAMPED;
	Id it = imageType(k, compare ? 1 : 0, false, tn.dim, tn.arrayed);
	Id img = loadImage(tex, false, it, keyOf(it), nu);
	coord = normalizedCoord(img, coord);

	// image operands, in the order of their mask bits
	uint32_t mask = 0;
	std::vector<uint32_t> opnds;
	Id bias = 0, lod = 0, minLod = 0, offset = 0;
	bool constOffset = true;
	if (offPresentV && constInt(offPresentV) && offV && !isZero(offV)) {
		offset = value(offV);
		constOffset = isa<Constant>(offV);
		if (!constOffset && !gather && tn.grad)
			throw Unsupported("non-constant texel offset on a sample with gradients (03 §10.6)");
		if (!constOffset && gather) {
			if (!opt.gatherExtended)
				throw Unsupported("non-constant gather offset without shaderImageGatherExtended");
			b.capability(spv::CapabilityImageGatherExtended);
		}
	}
	if (minLodV && !isZero(minLodV)) {
		minLod = f32of(minLodV);
		if (!explicitLod) { // MinLod goes only with implicit LOD or gradients; explicit levels are clamped below
			if (!opt.minLod)
				throw Unsupported("min_lod_clamp without shaderResourceMinLod");
			b.capability(spv::CapabilityMinLod);
		}
	}
	if (!gather && !tn.grad) {
		Id v = lodV ? f32of(lodV) : b.cFloatBits(f32, 0);
		if (explicitLod) {
			lod = v; // bias(x) outside fragments is level x (03 §10.6)
			if (minLod) lod = b.op(spv::OpExtInst, f32, {b.glsl450(), 40 /* FMax */, lod, minLod});
			minLod = 0;
		} else if (!(lodV && isZero(lodV)))
			bias = v;
	}
	if (bias) { mask |= spv::ImageOperandsBiasMask; opnds.push_back(bias); }
	if (lod) { mask |= spv::ImageOperandsLodMask; opnds.push_back(lod); }
	if (tn.grad) {
		mask |= spv::ImageOperandsGradMask;
		opnds.push_back(f32of(dxV));
		opnds.push_back(f32of(dyV));
	}
	if (layer)
		layer = b.op(spv::OpConvertUToF, f32, {layer});

	Id rType = compare && !gather ? f32 : b.tVec(compType(k), 4);
	if (offset && !constOffset && !gather) {
		// Vulkan takes only constant offsets on samples: moved by hand instead, in texels of the level that is read
		// (rounded; MPS's Lanczos reads level 0)
		const Id tc = tn.coords == 1 ? f32 : b.tVec(f32, tn.coords), tu = tn.coords == 1 ? tU32 : b.tVec(tU32, tn.coords);
		Id by = b.op(spv::OpConvertSToF, tc, {offset});
		b.capability(spv::CapabilityImageQuery);
		Id level = b.cU32(0);
		if (!(explicitLod && lodV && isZero(lodV) && !minLodV)) {
			Id l = lod;
			if (!l) {
				Id q = b.op(spv::OpSampledImage, b.tSampledImage(it), {img, loadSampler(smp, variant, snu)});
				if (nu || snu) b.decorate(q, spv::DecorationNonUniform);
				l = b.op(spv::OpCompositeExtract, f32, {b.op(spv::OpImageQueryLod, b.tVec(f32, 2), {q, coord}), 0u});
			}
			l = b.op(spv::OpExtInst, f32, {b.glsl450(), 40 /* FMax */, l, b.cFloatBits(f32, 0)});
			level = b.op(spv::OpConvertFToU, tU32, {b.op(spv::OpExtInst, f32, {b.glsl450(), 1 /* Round */, l})});
			level = b.op(spv::OpExtInst, tU32, {b.glsl450(), 38 /* UMin */, level, b.op(spv::OpISub, tU32, {b.op(spv::OpImageQueryLevels, tU32, {img}), b.cU32(1)})});
		}
		Id size = b.op(spv::OpImageQuerySizeLod, tn.coords + tn.arrayed == 1 ? tU32 : b.tVec(tU32, tn.coords + tn.arrayed), {img, level});
		if (tn.arrayed)
			size = tn.coords == 1 ? b.op(spv::OpCompositeExtract, tU32, {size, 0u}) : b.op(spv::OpVectorShuffle, tu, {size, size, 0u, 1u});
		Id scaled = fop(spv::OpFDiv, tc, {by, b.op(spv::OpConvertUToF, tc, {size})});
		if (!cs) { // pixel coordinates (abi.h): the offset as it is
			Id px = b.op(spv::OpINotEqual, b.tBool(), {b.op(spv::OpBitwiseAnd, tU32, {b.op(spv::OpUConvert, tU32, {smp}), b.cU32(ANA_SAMPLER_PIXEL)}), b.cU32(0)});
			if (tn.coords > 1) px = b.op(spv::OpCompositeConstruct, b.tVec(b.tBool(), tn.coords), std::vector<uint32_t>(tn.coords, px));
			scaled = b.op(spv::OpSelect, tc, {px, by, scaled});
		}
		coord = fop(spv::OpFAdd, tc, {coord, scaled});
		offset = 0;
	}
	// the instruction itself; addOffset: the offset goes into the (pixel) coordinates
	auto sample = [&](bool addOffset) {
		Id c = coord;
		uint32_t m = mask;
		std::vector<uint32_t> tail = opnds;
		if (offset && addOffset) {
			Id tc = tn.coords == 1 ? f32 : b.tVec(f32, tn.coords);
			c = fop(spv::OpFAdd, tc, {c, b.op(spv::OpConvertSToF, tc, {offset})});
		} else if (offset) {
			m |= constOffset ? spv::ImageOperandsConstOffsetMask : spv::ImageOperandsOffsetMask;
			tail.push_back(offset);
		}
		if (minLod) { m |= spv::ImageOperandsMinLodMask; tail.push_back(minLod); }
		if (layer)
			c = append(c, tn.coords, layer, f32);
		// made here: a sampled image is only valid in the block that made it
		Id si = b.op(spv::OpSampledImage, b.tSampledImage(it), {img, loadSampler(smp, variant, snu)});
		if (nu || snu) {
			b.capability(spv::CapabilityShaderNonUniform);
			b.decorate(si, spv::DecorationNonUniform);
		}
		std::vector<uint32_t> ops{si, c};
		spv::Op o;
		if (gather) {
			o = compare ? spv::OpImageDrefGather : spv::OpImageGather;
			ops.push_back(compare ? dref : b.cU32(compV ? (uint32_t)constInt(compV) : 0));
		} else if (compare) {
			o = explicitLod || tn.grad ? spv::OpImageSampleDrefExplicitLod : spv::OpImageSampleDrefImplicitLod;
			ops.push_back(dref);
		} else
			o = explicitLod || tn.grad ? spv::OpImageSampleExplicitLod : spv::OpImageSampleImplicitLod;
		if (m) {
			ops.push_back(m);
			ops.insert(ops.end(), tail.begin(), tail.end());
		}
		return b.op(o, rType, ops);
	};
	if (!offset || cs || compare)
		return finish(sample(false), k, rType);
	// a sampler with pixel coordinates cannot take the offset, and only the sampler's handle tells (abi.h)
	Id pixel = b.op(spv::OpINotEqual, b.tBool(), {b.op(spv::OpBitwiseAnd, tU32, {b.op(spv::OpUConvert, tU32, {smp}), b.cU32(ANA_SAMPLER_PIXEL)}), b.cU32(0)});
	Id yes = b.newId(), no = b.newId(), after = b.newId();
	b.opNoResult(spv::OpSelectionMerge, {after, spv::SelectionControlMaskNone});
	b.opNoResult(spv::OpBranchConditional, {pixel, yes, no});
	b.label(yes);
	curLabel = yes;
	Id r1 = sample(true);
	b.opNoResult(spv::OpBranch, {after});
	b.label(no);
	curLabel = no;
	Id r2 = sample(false);
	b.opNoResult(spv::OpBranch, {after});
	b.label(after);
	curLabel = after;
	Id r = b.op(spv::OpPhi, rType, {r1, yes, r2, no});
	return finish(r, k, rType);
}

} // namespace air2spv
