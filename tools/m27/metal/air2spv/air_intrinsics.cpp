// SPDX-License-Identifier: MIT
// air_intrinsics.cpp: the air.* families of spec 02 §9.1 used by T1: math (precise and fast_ names; Apple's compiler
// emitted fast_ names for our sources even with fast math off, so both get the precise implementation where it
// costs little), integer, conversions, atomics, barriers, SIMD-group and quad-group operations.
#include "internal.h"
#include <map>

#include <llvm/IR/Constants.h>
#include <llvm/IR/Instructions.h>
#include <cmath>

using namespace llvm;

namespace air2spv {

namespace {
enum G : uint32_t {
	Round = 1, RoundEven = 2, Trunc = 3, FAbs = 4, SAbs = 5, FSign = 6, Floor = 8, Ceil = 9, Fract = 10,
	Sin = 13, Cos = 14, Tan = 15, Asin = 16, Acos = 17, Atan = 18, Sinh = 19, Cosh = 20, Tanh = 21, Asinh = 22,
	Acosh = 23, Atanh = 24, Atan2 = 25, Pow = 26, Exp = 27, Log = 28, Exp2 = 29, Log2 = 30, Sqrt = 31,
	InverseSqrt = 32, FMin = 37, UMin = 38, SMin = 39, FMax = 40, UMax = 41, SMax = 42, FClamp = 43, UClamp = 44,
	SClamp = 45, FMix = 46, Step = 48, SmoothStep = 49, Fma = 50, Frexp = 51, Ldexp = 53, Length = 66,
	Distance = 67, Cross = 68, Normalize = 69, FindILsb = 73, FindSMsb = 74, FindUMsb = 75, NMin = 79, NMax = 80,
	NClamp = 81,
};

// memory semantics for an AIR order (0 relaxed, 2 acquire, 3 release, 4 acq_rel, 5 seq_cst) on a storage class
uint32_t semantics(int64_t order, bool workgroup)
{
	uint32_t s = 0;
	switch (order) {
	case 0: return 0;
	case 1: case 2: s = spv::MemorySemanticsAcquireMask; break;
	case 3: s = spv::MemorySemanticsReleaseMask; break;
	default: s = spv::MemorySemanticsAcquireReleaseMask; break;
	}
	return s | (workgroup ? spv::MemorySemanticsWorkgroupMemoryMask : spv::MemorySemanticsUniformMemoryMask);
}
} // namespace

static int64_t constArg(CallInst *ci, unsigned i)
{
	auto *c = dyn_cast<ConstantInt>(ci->getArgOperand(i));
	if (!c)
		throw Unsupported(ci->getCalledFunction()->getName().str() + ": operand " + std::to_string(i) + " must be a constant");
	return c->getSExtValue();
}

// a float constant splatted to t's shape
static Id fconst(Translator &T, Type *t, double v)
{
	Type *st = t->getScalarType();
	APFloat af(v);
	bool lost;
	af.convert(st->getFltSemantics(), APFloat::rmNearestTiesToEven, &lost);
	Id c = T.b.cFloatBits(T.mapType(st), af.bitcastToAPInt().getZExtValue());
	if (auto *vt = dyn_cast<FixedVectorType>(t))
		return T.b.cComposite(T.mapType(t), std::vector<Id>(vt->getNumElements(), c));
	return c;
}

static Id iconst(Translator &T, Type *t, uint64_t v)
{
	Id c = T.b.cInt(T.mapType(t->getScalarType()), v);
	if (auto *vt = dyn_cast<FixedVectorType>(t))
		return T.b.cComposite(T.mapType(t), std::vector<Id>(vt->getNumElements(), c));
	return c;
}

static Type *boolsLike(Type *t)
{
	Type *b = Type::getInt1Ty(t->getContext());
	if (auto *vt = dyn_cast<FixedVectorType>(t))
		return FixedVectorType::get(b, vt->getNumElements());
	return b;
}

// Vulkan's OpBitCount takes 32 bits
Id Translator::bitCount(Id x, Type *t)
{
	unsigned w = t->getScalarSizeInBits();
	auto *vt = dyn_cast<FixedVectorType>(t);
	Id u = vt ? b.tVec(tU32, vt->getNumElements()) : tU32;
	if (w == 32)
		return b.op(spv::OpBitCount, mapType(t), {x});
	Id n = b.op(spv::OpBitCount, u, {b.op(spv::OpUConvert, u, {x})});
	if (w == 64) {
		Id hi = b.op(spv::OpUConvert, u, {b.op(spv::OpShiftRightLogical, mapType(t), {x, iconst(*this, t, 32)})});
		n = b.op(spv::OpIAdd, u, {n, b.op(spv::OpBitCount, u, {hi})});
	}
	return b.op(spv::OpUConvert, mapType(t), {n});
}

Id Translator::airCall(CallInst *ci, const std::string &full)
{
	Type *t = ci->getType();
	auto arg = [&](unsigned i) { return value(ci->getArgOperand(i)); };
	auto ty = [&] { return mapType(t); };
	auto glsl = [&](uint32_t inst, std::vector<uint32_t> ops) {
		std::vector<uint32_t> all{b.glsl450(), inst};
		all.insert(all.end(), ops.begin(), ops.end());
		return b.op(spv::OpExtInst, ty(), all);
	};
	auto sel = [&](Id c, Id x, Id y) { return b.op(spv::OpSelect, ty(), {c, x, y}); };
	auto bt = [&] { return mapType(boolsLike(t)); };

	if (isTextureCall(full))
		return textureCall(ci, full); // textures.cpp
	// pack/unpack of normalized integers (MSL §6.15): air.unpack.unorm4x8[_srgb].v4f32 / .v4f16, air.pack.snorm2x16.v2f32, ...
	if (full.rfind("air.unpack.", 0) == 0 || full.rfind("air.pack.", 0) == 0) {
		bool unpack = full[4] == 'u';
		std::string rest = full.substr(unpack ? 11 : 9);
		std::string kind = rest.substr(0, rest.find('.'));
		bool srgb = kind.size() > 5 && kind.compare(kind.size() - 5, 5, "_srgb") == 0;
		if (srgb) kind = kind.substr(0, kind.size() - 5);
		if (unpack && rest.rfind("unorm.rg", 0) == 0) { // packed formats that GLSL.std.450 lacks
			Id f32 = b.tFloat(32), x = value(ci->getArgOperand(0));
			auto field = [&](uint32_t at, uint32_t bits) { return b.op(spv::OpBitFieldUExtract, tU32, {x, b.cU32(at), b.cU32(bits)}); };
			std::vector<uint32_t> c;
			if (kind = rest.substr(6, rest.rfind('.') - 6); kind == "rgb9e5") { // m * 2^(e - 24)
				// the scale from its exponent bits, e - 24 + 127: always a normal number
				Id scale = b.op(spv::OpBitcast, f32, {b.op(spv::OpShiftLeftLogical, tU32, {b.op(spv::OpIAdd, tU32, {field(27, 5), b.cU32(103)}), b.cU32(23)})});
				for (uint32_t k = 0; k < 3; k++)
					c.push_back(fop(spv::OpFMul, f32, {b.op(spv::OpConvertUToF, f32, {field(9 * k, 9)}), scale}));
			} else if (kind == "rg11b10f") { // halves without a sign and with a shorter mantissa
				for (uint32_t k = 0; k < 3; k++) {
					Id half = b.op(spv::OpShiftLeftLogical, tU32, {field(11 * k, k < 2 ? 11 : 10), b.cU32(k < 2 ? 4 : 5)});
					c.push_back(b.op(spv::OpCompositeExtract, f32, {b.op(spv::OpExtInst, b.tVec(f32, 2), {b.glsl450(), 62 /* UnpackHalf2x16 */, half}), 0}));
				}
			} else if (kind == "rgb10a2") {
				for (uint32_t k = 0; k < 4; k++)
					c.push_back(fop(spv::OpFDiv, f32, {b.op(spv::OpConvertUToF, f32, {field(10 * k, k < 3 ? 10 : 2)}), b.cFloatBits(f32, k < 3 ? 0x447fc000 /* 1023 */ : 0x40400000 /* 3 */)}));
			}
			auto *vt = dyn_cast<FixedVectorType>(t);
			if (!vt || c.size() != vt->getNumElements())
				throw Unsupported("AIR intrinsic " + full);
			Id r = b.op(spv::OpCompositeConstruct, b.tVec(f32, (unsigned)c.size()), c);
			return t->getScalarType()->isHalfTy() ? b.op(spv::OpFConvert, mapType(t), {r}) : r;
		}
		static const std::map<std::string, std::pair<uint32_t, uint32_t>> ops = {
			// GLSL.std.450 (pack, unpack) and component count
			{"snorm4x8", {54, 63}}, {"unorm4x8", {55, 64}}, {"snorm2x16", {56, 60}}, {"unorm2x16", {57, 61}}};
		auto it = ops.find(kind);
		if (it == ops.end() || (srgb && kind != "unorm4x8"))
			throw Unsupported("AIR intrinsic " + full);
		unsigned n = kind[5] == '4' ? 4 : 2;
		Id f32 = b.tFloat(32), vf = b.tVec(f32, n);
		auto srgbMap = [&](Id v, bool toLinear) { // rgb only; alpha stays linear
			Id c[4];
			for (unsigned k = 0; k < 4; k++) c[k] = b.op(spv::OpCompositeExtract, f32, {v, k});
			for (unsigned k = 0; k < 3; k++) {
				Id x = c[k];
				Id lo, hi, cond;
				if (toLinear) {
					lo = fop(spv::OpFDiv, f32, {x, b.cFloatBits(f32, 0x414eb852)}); // 12.92
					Id t = fop(spv::OpFDiv, f32, {fop(spv::OpFAdd, f32, {x, b.cFloatBits(f32, 0x3d6147ae)}), b.cFloatBits(f32, 0x3f870a3d)}); // (x+0.055)/1.055
					hi = b.op(spv::OpExtInst, f32, {b.glsl450(), 26 /* Pow */, t, b.cFloatBits(f32, 0x4019999a)}); // 2.4
					cond = b.op(spv::OpFOrdLessThanEqual, tBool, {x, b.cFloatBits(f32, 0x3d25aee6)}); // 0.04045
				} else {
					lo = fop(spv::OpFMul, f32, {x, b.cFloatBits(f32, 0x414eb852)});
					Id p = b.op(spv::OpExtInst, f32, {b.glsl450(), 26, x, b.cFloatBits(f32, 0x3ed55555)}); // 1/2.4
					hi = fop(spv::OpFSub, f32, {fop(spv::OpFMul, f32, {p, b.cFloatBits(f32, 0x3f870a3d)}), b.cFloatBits(f32, 0x3d6147ae)});
					cond = b.op(spv::OpFOrdLessThanEqual, tBool, {x, b.cFloatBits(f32, 0x3b4d2e1c)}); // 0.0031308
				}
				c[k] = b.op(spv::OpSelect, f32, {cond, lo, hi});
			}
			return b.op(spv::OpCompositeConstruct, vf, {c[0], c[1], c[2], c[3]});
		};
		if (unpack) {
			Id r = b.op(spv::OpExtInst, vf, {b.glsl450(), it->second.second, value(ci->getArgOperand(0))});
			if (srgb) r = srgbMap(r, true);
			return t->getScalarType()->isHalfTy() ? b.op(spv::OpFConvert, mapType(t), {r}) : r;
		}
		Value *x = ci->getArgOperand(0);
		Id v = value(x);
		if (x->getType()->getScalarType()->isHalfTy()) v = b.op(spv::OpFConvert, vf, {v});
		if (srgb) v = srgbMap(v, false);
		return b.op(spv::OpExtInst, tU32, {b.glsl450(), it->second.first, v});
	}
	// any/all of a boolean vector (air.any.v4i1); a scalar is itself
	if (full.rfind("air.any.", 0) == 0 || full.rfind("air.all.", 0) == 0) {
		Value *x = ci->getArgOperand(0);
		Id v = value(x);
		if (!x->getType()->getScalarType()->isIntegerTy(1))
			throw Unsupported("AIR intrinsic " + full + " on non-boolean");
		if (!isa<FixedVectorType>(x->getType()))
			return v;
		return b.op(full[4] == 'a' && full[5] == 'n' ? spv::OpAny : spv::OpAll, tBool, {v});
	}
	// name: air.<op>[.<s|u>][.<suffix>...]; "fast_" (and "precise_") prefixes name precision variants
	std::string n = full.substr(4);
	std::string op = n.substr(0, n.find('.'));
	std::string rest = n.find('.') == std::string::npos ? "" : n.substr(n.find('.') + 1);
	bool fast = false;
	if (op.rfind("fast_", 0) == 0) { op = op.substr(5); fast = true; }
	else if (op.rfind("precise_", 0) == 0) op = op.substr(8);
	(void)fast;
	bool sgn = rest.rfind("s.", 0) == 0, uns = rest.rfind("u.", 0) == 0;

	// ---- fragment functions (03 §16.3, §16.4) ----
	if (op == "discard_fragment") {
		if (stage != Stage::Fragment)
			throw Unsupported("discard_fragment outside a fragment function");
		// demote: the invocation stays a helper for derivatives, with no further side effects
		b.extension("SPV_EXT_demote_to_helper_invocation");
		b.capability(spv::CapabilityDemoteToHelperInvocation);
		info.usesDiscard = true;
		b.opNoResult(spv::OpDemoteToHelperInvocation, {});
		return 0;
	}
	if (op == "dfdx" || op == "dfdy" || op == "fwidth") {
		if (stage != Stage::Fragment)
			throw Unsupported("derivatives outside a fragment function");
		spv::Op o = op == "dfdx" ? spv::OpDPdx : op == "dfdy" ? spv::OpDPdy : spv::OpFwidth;
		Type *s = t->getScalarType();
		if (s->isHalfTy()) { // derivatives are 32-bit only in Vulkan
			unsigned n = isa<FixedVectorType>(t) ? cast<FixedVectorType>(t)->getNumElements() : 1;
			Id f32 = n == 1 ? b.tFloat(32) : b.tVec(b.tFloat(32), n);
			Id w = b.op(spv::OpFConvert, f32, {arg(0)});
			return b.op(spv::OpFConvert, ty(), {b.op(o, f32, {w})});
		}
		return b.op(o, ty(), {arg(0)});
	}

	// ---- barriers and fences (02 §9.1; 03 §4) ----
	if (op == "wg") { // air.wg.barrier(mem_flags, order, scope)
		int64_t flags = constArg(ci, 0);
		uint32_t sem = 0;
		if (flags) {
			sem = spv::MemorySemanticsAcquireReleaseMask;
			if (flags & 1) sem |= spv::MemorySemanticsUniformMemoryMask;   // device
			if (flags & 2) sem |= spv::MemorySemanticsWorkgroupMemoryMask; // threadgroup
			if (flags & 4) sem |= spv::MemorySemanticsImageMemoryMask;     // texture
		}
		b.opNoResult(spv::OpControlBarrier, {b.cU32(spv::ScopeWorkgroup), b.cU32((flags & 1) ? spv::ScopeQueueFamily : spv::ScopeWorkgroup), b.cU32(sem)});
		return 0;
	}
	if (op == "simdgroup" || op == "simd_barrier") {
		b.capability(spv::CapabilityGroupNonUniform);
		b.opNoResult(spv::OpControlBarrier, {b.cU32(spv::ScopeSubgroup), b.cU32(spv::ScopeSubgroup),
			b.cU32(spv::MemorySemanticsAcquireReleaseMask | spv::MemorySemanticsWorkgroupMemoryMask | spv::MemorySemanticsUniformMemoryMask)});
		return 0;
	}
	if (op == "atomic" && rest.rfind("fence", 0) == 0) {
		int64_t flags = constArg(ci, 0);
		uint32_t sem = spv::MemorySemanticsAcquireReleaseMask;
		if (flags & 1) sem |= spv::MemorySemanticsUniformMemoryMask;
		if (flags & 2) sem |= spv::MemorySemanticsWorkgroupMemoryMask;
		b.opNoResult(spv::OpMemoryBarrier, {b.cU32(spv::ScopeQueueFamily), b.cU32(sem)});
		return 0;
	}

	// ---- atomics: air.atomic.{global,local}.<op>[.s|.u].<type> ----
	if (op == "atomic") {
		std::string space = rest.substr(0, rest.find('.'));
		std::string r2 = rest.substr(rest.find('.') + 1);
		std::string aop = r2.substr(0, r2.find('.'));
		if (aop == "cmpxchg") aop = "cmpxchg";
		bool asg = r2.find(".s.") != std::string::npos, aun = r2.find(".u.") != std::string::npos;
		bool local = space == "local";
		if (space != "global" && space != "local")
			throw Unsupported("atomic in '" + space + "' memory");
		Value *pv = ci->getArgOperand(0);
		unsigned as = pv->getType()->getPointerAddressSpace();
		Type *vt = aop == "load" ? t : (aop == "store" ? ci->getArgOperand(1)->getType() : (aop == "cmpxchg" ? ci->getArgOperand(2)->getType() : ci->getArgOperand(1)->getType()));
		unsigned w = (unsigned)DL.getTypeStoreSizeInBits(vt);
		bool isFloat = vt->isFloatingPointTy();
		if (w != 32 && !(w == 64 && !local))
			throw Unsupported(full + ": " + std::to_string(w) + "-bit atomics");
		if (w == 64) b.capability(spv::CapabilityInt64Atomics);
		Id st = isFloat ? mapType(vt) : b.tInt(w);
		Id ptr;
		if (as == 3) {
			if (w != 32) throw Unsupported("64-bit threadgroup atomics");
			ptr = wordPtr(3, b.op(spv::OpShiftRightLogical, tU32, {arg(0), b.cU32(2)}));
			if (isFloat) throw Unsupported("float atomics on threadgroup memory");
		} else if (wide(as)) {
			curSlot = slotOf(pv);
			Id a = checked(arg(0), w / 8, aop != "load");
			curSlot = -1;
			ptr = b.op(spv::OpConvertUToPtr, b.tPtr(spv::StorageClassPhysicalStorageBuffer, st), {a});
		} else
			throw Unsupported("atomic on thread memory");
		Id scope = b.cU32(local ? spv::ScopeWorkgroup : spv::ScopeQueueFamily);
		info.usesAtomics = true;
		auto order = [&](unsigned i) { return b.cU32(semantics(constArg(ci, i), local)); };
		Id res = 0;
		auto rmw = [&](spv::Op o) { res = b.op(o, st, {ptr, scope, order(2), arg(1)}); };
		auto body = [&] {
			if (aop == "load") res = b.op(spv::OpAtomicLoad, st, {ptr, scope, order(1)});
			else if (aop == "store") b.opNoResult(spv::OpAtomicStore, {ptr, scope, order(2), arg(1)});
			else if (aop == "xchg") rmw(spv::OpAtomicExchange);
			else if (aop == "add" && isFloat) {
				b.extension("SPV_EXT_shader_atomic_float_add");
				b.capability(spv::CapabilityAtomicFloat32AddEXT);
				rmw(spv::OpAtomicFAddEXT);
			} else if (aop == "add") rmw(spv::OpAtomicIAdd);
			else if (aop == "sub") rmw(spv::OpAtomicISub);
			else if (aop == "and") rmw(spv::OpAtomicAnd);
			else if (aop == "or") rmw(spv::OpAtomicOr);
			else if (aop == "xor") rmw(spv::OpAtomicXor);
			else if (aop == "min") rmw(asg ? spv::OpAtomicSMin : spv::OpAtomicUMin);
			else if (aop == "max") rmw(asg ? spv::OpAtomicSMax : spv::OpAtomicUMax);
			else if (aop == "cmpxchg") {
				// (ptr, expected* (thread), desired, success order, failure order, scope, ...) -> the old value
				Id expected = load(vt, ci->getArgOperand(1)->getType()->getPointerAddressSpace(), arg(1), w / 8);
				uint32_t s1 = semantics(constArg(ci, 3), local), s2 = semantics(constArg(ci, 4), local);
				s2 &= ~(uint32_t)(spv::MemorySemanticsReleaseMask | spv::MemorySemanticsAcquireReleaseMask);
				res = b.op(spv::OpAtomicCompareExchange, st, {ptr, scope, b.cU32(s1), b.cU32(s2), arg(2), expected});
				store(vt, ci->getArgOperand(1)->getType()->getPointerAddressSpace(), arg(1), res, w / 8);
			} else
				throw Unsupported("atomic operation " + full);
		};
		(void)aun;
		if (aop == "load") {
			body();
		} else {
			// out-of-grid invocations do nothing observable; their result is undefined (zero)
			if (predicate && aop != "load") {
				Id doIt = b.newId(), after = b.newId(), before = curLabel;
				b.opNoResult(spv::OpSelectionMerge, {after, spv::SelectionControlMaskNone});
				b.opNoResult(spv::OpBranchConditional, {inactive, after, doIt});
				b.label(doIt);
				curLabel = doIt;
				body();
				Id inside = curLabel;
				b.opNoResult(spv::OpBranch, {after});
				b.label(after);
				curLabel = after;
				if (res)
					res = b.op(spv::OpPhi, st, {res, inside, b.cNull(st), before});
			} else
				body();
		}
		if (res && mapType(t) != st && !t->isVoidTy())
			res = b.op(spv::OpBitcast, mapType(t), {res});
		return t->isVoidTy() ? 0 : res;
	}

	// ---- SIMD-group and quad-group (03 §8): 32-wide; native subgroups only when they are 32 wide ----
	if (stage == Stage::Kernel && op == "get_simdgroup_size") return fitScalarBuiltin(b.cU32(32), t);
	if (stage == Stage::Kernel && op == "get_thread_index_in_simdgroup") return fitScalarBuiltin(laneId(), t);
	if (op.rfind("simd_", 0) == 0 || op.rfind("quad_", 0) == 0)
		return simdCall(ci, full, op, rest);

	// ---- conversions: air.convert.<d>.<dtype>.<s>.<stype>[.mods] (MSL: float->int saturates, NaN -> 0) ----
	if (op == "convert") {
		std::vector<std::string> parts;
		size_t p = 0;
		while (p <= rest.size()) {
			size_t q = rest.find('.', p);
			parts.push_back(rest.substr(p, q == std::string::npos ? std::string::npos : q - p));
			if (q == std::string::npos) break;
			p = q + 1;
		}
		if (parts.size() < 4)
			throw Unsupported("malformed " + full);
		char d = parts[0][0], s = parts[2][0];
		Type *st = ci->getArgOperand(0)->getType();
		for (size_t i = 4; i < parts.size(); i++)
			if (parts[i] != "rtz" || s != 'f') // float->int truncates anyway; other rounding modes: later
				throw Unsupported(full + ": rounding/saturation modifier '" + parts[i] + "'");
		// float to bool (MSL bool(x), C++ rules): true for every x != 0, negative and fractional ones included, and for
		// NaN; false only for +0 and -0. A float-to-unsigned conversion first would make -1 false.
		if (s == 'f' && t->getScalarType()->isIntegerTy(1))
			return b.op(spv::OpFUnordNotEqual, ty(), {arg(0), fconst(*this, st, 0.0)});
		Instruction::CastOps cop;
		if (s == 'f' && d == 'f')
			cop = t->getScalarSizeInBits() < st->getScalarSizeInBits() ? Instruction::FPTrunc : Instruction::FPExt;
		else if (s == 'f')
			cop = d == 's' ? Instruction::FPToSI : Instruction::FPToUI;
		else if (d == 'f')
			cop = s == 's' ? Instruction::SIToFP : Instruction::UIToFP;
		else
			cop = t->getScalarSizeInBits() < st->getScalarSizeInBits() ? Instruction::Trunc
			      : t->getScalarSizeInBits() == st->getScalarSizeInBits() ? Instruction::BitCast
			      : (s == 's' ? Instruction::SExt : Instruction::ZExt);
		if (cop == Instruction::BitCast)
			return arg(0);
		CastInst *tmp = CastInst::Create(cop, ci->getArgOperand(0), t);
		Id r = castInst(tmp, arg(0));
		tmp->deleteValue();
		return r;
	}

	// ---- integer (02 §9.1) ----
	if (op == "abs" && sgn) return glsl(SAbs, {arg(0)});
	if (op == "min") return glsl(sgn ? SMin : UMin, {arg(0), arg(1)});
	if (op == "max") return glsl(sgn ? SMax : UMax, {arg(0), arg(1)});
	if (op == "min3") return glsl(sgn ? SMin : UMin, {glsl(sgn ? SMin : UMin, {arg(0), arg(1)}), arg(2)});
	if (op == "max3") return glsl(sgn ? SMax : UMax, {glsl(sgn ? SMax : UMax, {arg(0), arg(1)}), arg(2)});
	if (op == "clamp" && (sgn || uns)) return glsl(sgn ? SClamp : UClamp, {arg(0), arg(1), arg(2)});
	if (op == "clz") {
		// 31 - FindUMsb for 32-bit; clz(0) = width
		unsigned w = t->getScalarSizeInBits();
		if ((w == 16 || w == 64) && t->isIntegerTy()) {
			auto below = [&](uint32_t top, Id x) { return b.op(spv::OpISub, tU32, {b.cU32(top), b.op(spv::OpExtInst, tU32, {b.glsl450(), FindUMsb, x})}); };
			if (w == 16)
				return b.op(spv::OpUConvert, ty(), {below(15, b.op(spv::OpUConvert, tU32, {arg(0)}))});
			Id lo = b.op(spv::OpUConvert, tU32, {arg(0)}), hi = b.op(spv::OpUConvert, tU32, {b.op(spv::OpShiftRightLogical, tU64, {arg(0), b.cU32(32)})});
			return b.op(spv::OpUConvert, ty(), {b.op(spv::OpSelect, tU32, {b.op(spv::OpIEqual, tBool, {hi, b.cU32(0)}), below(63, lo), below(31, hi)})});
		}
		if (w != 32) throw Unsupported(full);
		Id msb = glsl(FindUMsb, {arg(0)}); // -1 for 0
		return b.op(spv::OpISub, ty(), {iconst(*this, t, 31), msb});
	}
	if (op == "ctz") {
		unsigned w = t->getScalarSizeInBits();
		if ((w == 16 || w == 64) && t->isIntegerTy()) { // FindILsb takes 32 bits; one bit past the top makes ctz(0) the width
			auto lsb = [&](Id x) { return b.op(spv::OpExtInst, tU32, {b.glsl450(), FindILsb, x}); };
			if (w == 16)
				return b.op(spv::OpUConvert, ty(), {lsb(b.op(spv::OpBitwiseOr, tU32, {b.op(spv::OpUConvert, tU32, {arg(0)}), b.cU32(1u << 16)}))});
			Id lo = b.op(spv::OpUConvert, tU32, {arg(0)}), hi = b.op(spv::OpUConvert, tU32, {b.op(spv::OpShiftRightLogical, tU64, {arg(0), b.cU32(32)})});
			Id none = b.op(spv::OpIEqual, tBool, {hi, b.cU32(0)});
			Id top = b.op(spv::OpSelect, tU32, {none, b.cU32(64), b.op(spv::OpIAdd, tU32, {lsb(hi), b.cU32(32)})});
			return b.op(spv::OpUConvert, ty(), {b.op(spv::OpSelect, tU32, {b.op(spv::OpIEqual, tBool, {lo, b.cU32(0)}), top, lsb(lo)})});
		}
		if (w != 32) throw Unsupported(full);
		Id lsb = glsl(FindILsb, {arg(0)});
		return sel(b.op(spv::OpIEqual, bt(), {arg(0), iconst(*this, t, 0)}), iconst(*this, t, 32), lsb);
	}
	if (op == "popcount") return bitCount(arg(0), t);
	if (op == "reverse_bits") return b.op(spv::OpBitReverse, ty(), {arg(0)});
	if (op == "rotate") {
		unsigned w = t->getScalarSizeInBits();
		Id k = b.op(spv::OpBitwiseAnd, ty(), {arg(1), iconst(*this, t, w - 1)});
		Id l = b.op(spv::OpShiftLeftLogical, ty(), {arg(0), k});
		Id r = b.op(spv::OpShiftRightLogical, ty(), {arg(0), b.op(spv::OpISub, ty(), {iconst(*this, t, w), k})});
		// a shift by the full width is undefined in SPIR-V: k == 0 keeps x
		return sel(b.op(spv::OpIEqual, bt(), {k, iconst(*this, t, 0)}), arg(0), b.op(spv::OpBitwiseOr, ty(), {l, r}));
	}
	if (op == "extract_bits") {
		Id off = arg(1), cnt = arg(2);
		if (ci->getArgOperand(1)->getType()->getScalarSizeInBits() != 32) {
			off = b.op(spv::OpUConvert, tU32, {off});
			cnt = b.op(spv::OpUConvert, tU32, {cnt});
		}
		return b.op(sgn ? spv::OpBitFieldSExtract : spv::OpBitFieldUExtract, ty(), {arg(0), off, cnt});
	}
	if (op == "insert_bits") return b.op(spv::OpBitFieldInsert, ty(), {arg(0), arg(1), arg(2), arg(3)});
	if (op == "mul_hi" || op == "add_sat" || op == "sub_sat" || op == "hadd" || op == "rhadd" || op == "abs_diff" || op == "mad_hi" || op == "mad_sat") {
		// in twice the width (64-bit for 32-bit operands)
		unsigned w = t->getScalarSizeInBits();
		if (w > 32) throw Unsupported(full + " on 64-bit integers");
		Type *wt = IntegerType::get(t->getContext(), 2 * w);
		if (auto *vt = dyn_cast<FixedVectorType>(t)) wt = FixedVectorType::get(wt, vt->getNumElements());
		Id W = mapType(wt);
		auto widen = [&](Id x) { return b.op(sgn ? spv::OpSConvert : spv::OpUConvert, W, {x}); };
		Id x = widen(arg(0)), y = widen(arg(1)), r;
		if (op == "mul_hi") r = b.op(sgn ? spv::OpShiftRightArithmetic : spv::OpShiftRightLogical, W, {b.op(spv::OpIMul, W, {x, y}), iconst(*this, wt, w)});
		else if (op == "mad_hi") r = b.op(spv::OpIAdd, W, {b.op(sgn ? spv::OpShiftRightArithmetic : spv::OpShiftRightLogical, W, {b.op(spv::OpIMul, W, {x, y}), iconst(*this, wt, w)}), widen(arg(2))});
		else if (op == "hadd") r = b.op(sgn ? spv::OpShiftRightArithmetic : spv::OpShiftRightLogical, W, {b.op(spv::OpIAdd, W, {x, y}), iconst(*this, wt, 1)});
		else if (op == "rhadd") r = b.op(sgn ? spv::OpShiftRightArithmetic : spv::OpShiftRightLogical, W, {b.op(spv::OpIAdd, W, {b.op(spv::OpIAdd, W, {x, y}), iconst(*this, wt, 1)}), iconst(*this, wt, 1)});
		else if (op == "abs_diff") {
			Id d = b.op(spv::OpISub, W, {x, y});
			Id nd = b.op(spv::OpISub, W, {y, x});
			r = b.op(spv::OpSelect, W, {b.op(sgn ? spv::OpSGreaterThan : spv::OpUGreaterThan, mapType(boolsLike(wt)), {x, y}), d, nd});
		} else {
			// saturating add/sub: clamp the wide result to the narrow range
			// (the product of two 32-bit values and a third one still fits in 64 bits)
			r = op == "mad_sat" ? b.op(spv::OpIAdd, W, {b.op(spv::OpIMul, W, {x, y}), widen(arg(2))}) : b.op(op == "add_sat" ? spv::OpIAdd : spv::OpISub, W, {x, y});
			uint64_t lo = sgn ? (uint64_t)-(int64_t)(1ull << (w - 1)) : 0, hi = sgn ? (1ull << (w - 1)) - 1 : (1ull << w) - 1;
			if (sgn) {
				std::vector<uint32_t> a{b.glsl450(), SClamp, r, iconst(*this, wt, lo), iconst(*this, wt, hi)};
				r = b.op(spv::OpExtInst, W, a);
			} else if (op == "mad_sat") {
				r = b.op(spv::OpExtInst, W, {b.glsl450(), UMin, r, iconst(*this, wt, hi)});
			} else {
				// unsigned sub can go below 0 in the wide type: as signed 64-bit, clamp to [0, max]
				std::vector<uint32_t> a{b.glsl450(), SClamp, r, iconst(*this, wt, 0), iconst(*this, wt, hi)};
				r = b.op(spv::OpExtInst, W, a);
			}
		}
		return b.op(spv::OpUConvert, ty(), {r});
	}

	// ---- float math (02 §9.1; precision: 03 §9) ----
	if (!t->getScalarType()->isFloatingPointTy() && op != "frexp")
		throw Unsupported("AIR intrinsic " + full);
	Type *ft = t;
	auto x = [&] { return arg(0); };
	bool own = ft->getScalarType()->isFloatTy() && precise; // our own sequences where drivers miss MSL Table 8.1
	auto F = [&](double v) { return fconst(*this, ft, v); };
	auto mul = [&](Id a, Id c) { return fop(spv::OpFMul, ty(), {a, c}); };
	auto add = [&](Id a, Id c) { return fop(spv::OpFAdd, ty(), {a, c}); };
	auto fma3 = [&](Id a, Id c, Id d) { return glsl(Fma, {a, c, d}); };
	auto lt = [&](Id a, Id c) { return b.op(spv::OpFOrdLessThan, bt(), {a, c}); };
	auto gt = [&](Id a, Id c) { return b.op(spv::OpFOrdGreaterThan, bt(), {a, c}); };
	// atan of a value, single-precision minimax after a reduction to |t| <= tan(pi/8) (lavapipe's atan: 331 ULP)
	auto ownAtan = [&](Id v) {
		Id a = glsl(FAbs, {v});
		Id big = gt(a, F(2.414213562373095)), mid = gt(a, F(0.4142135623730950));
		Id t = sel(big, fop(spv::OpFDiv, ty(), {F(-1.0), a}), sel(mid, fop(spv::OpFDiv, ty(), {fop(spv::OpFSub, ty(), {a, F(1.0)}), add(a, F(1.0))}), a));
		Id base = sel(big, F(M_PI_2), sel(mid, F(M_PI_4), F(0.0)));
		Id z = mul(t, t);
		Id p = fma3(fma3(fma3(F(8.05374449538e-2), z, F(-1.38776856032e-1)), z, F(1.99777106478e-1)), z, F(-3.33329491539e-1));
		Id r = add(base, fma3(mul(p, z), t, t));
		return sel(lt(v, F(0.0)), b.op(spv::OpFNegate, ty(), {r}), r);
	};
	// e^v (lavapipe's exp: 5 ULP): v = n ln2 + r, polynomial in r, scaled by 2^n built in the exponent bits
	auto ownExp = [&](Id v) {
		Type *ity = IntegerType::get(ft->getContext(), 32);
		if (auto *vt = dyn_cast<FixedVectorType>(ft)) ity = FixedVectorType::get(ity, vt->getNumElements());
		Id I = mapType(ity);
		Id vc = glsl(NClamp, {v, F(-103.0), F(88.8)});
		Id n = glsl(RoundEven, {mul(vc, F(1.4426950408889634))});
		Id r = fma3(n, F(-0.693359375), vc);
		r = fma3(n, F(2.12194440e-4), r);
		Id p = fma3(fma3(fma3(fma3(fma3(F(1.9875691500e-4), r, F(1.3981999507e-3)), r, F(8.3334519073e-3)), r, F(4.1665795894e-2)), r, F(1.6666665459e-1)), r, F(5.0000001201e-1));
		Id e = add(fma3(mul(p, r), r, r), F(1.0));
		// 2^n in two exact factors (n down to -150 for denormal results)
		Id ni = b.op(spv::OpConvertFToS, I, {n});
		Id n1 = b.op(spv::OpShiftRightArithmetic, I, {ni, iconst(*this, ity, 1)});
		Id n2 = b.op(spv::OpISub, I, {ni, n1});
		auto p2 = [&](Id k) { return b.op(spv::OpBitcast, ty(), {b.op(spv::OpShiftLeftLogical, I, {b.op(spv::OpIAdd, I, {k, iconst(*this, ity, 127)}), iconst(*this, ity, 23)})}); };
		Id res = mul(mul(e, p2(n1)), p2(n2));
		res = sel(gt(v, F(88.72283)), F(INFINITY), res);
		res = sel(lt(v, F(-103.97)), F(0.0), res);
		return sel(b.op(spv::OpIsNan, bt(), {v}), v, res);
	};
	if (op == "fabs" || op == "abs") return glsl(FAbs, {x()});
	if (op == "sqrt" && own) {
		// correctly rounded (Table 8.1): one correction step from the residual (NVIDIA's sqrt was 1 ULP off)
		Id xv = x(), r = glsl(Sqrt, {xv});
		Id res = fma3(b.op(spv::OpFNegate, ty(), {r}), r, xv);
		Id c = fma3(res, fop(spv::OpFDiv, ty(), {F(0.5), r}), r);
		Id ok = b.op(spv::OpLogicalAnd, bt(), {gt(xv, F(0.0)), lt(xv, F(INFINITY))});
		return sel(ok, c, r);
	}
	if (op == "sqrt") return glsl(Sqrt, {x()});
	if (op == "rsqrt" && own && opt.float64) {
		// correctly rounded (Table 8.1; drivers' inversesqrt is 1 ULP off): 1 / sqrt in double, then one rounding
		// (MSL has no double: the type is made here, not from the module)
		Id D = b.tFloat(64), one = b.cFloatBits(D, 0x3ff0000000000000ull);
		if (auto *vt = dyn_cast<FixedVectorType>(ft)) {
			D = b.tVec(D, vt->getNumElements());
			one = b.cComposite(D, std::vector<Id>(vt->getNumElements(), one));
		}
		Id xd = b.op(spv::OpFConvert, D, {x()});
		Id r = fop(spv::OpFDiv, D, {one, b.op(spv::OpExtInst, D, {b.glsl450(), 31 /* Sqrt */, xd})});
		return b.op(spv::OpFConvert, ty(), {r});
	}
	if (op == "rsqrt") return glsl(InverseSqrt, {x()});
	if (op == "floor") return glsl(Floor, {x()});
	if (op == "ceil") return glsl(Ceil, {x()});
	if (op == "trunc") return glsl(Trunc, {x()});
	if (op == "rint") return glsl(RoundEven, {x()});
	if (op == "round") {
		// half-way cases away from zero (MSL), not GLSL's implementation-defined Round
		Id tr = glsl(Trunc, {x()});
		Id diff = glsl(FAbs, {b.op(spv::OpFSub, ty(), {x(), tr})});
		Id up = b.op(spv::OpFOrdGreaterThanEqual, bt(), {diff, fconst(*this, ft, 0.5)});
		return sel(up, b.op(spv::OpFAdd, ty(), {tr, glsl(FSign, {x()})}), tr);
	}
	if (op == "fract") // below 1.0 always: fract(-1e-10) is the largest float below 1 (03-T1-20)
		return glsl(FMin, {b.op(spv::OpFSub, ty(), {x(), glsl(Floor, {x()})}), fconst(*this, ft, std::nextafter(1.0f, 0.0f))});
	if (op == "sign") return glsl(FSign, {x()});
	if ((op == "sin" || op == "cos" || op == "tan") && ft->getScalarType()->isFloatTy() && precise) {
		// NVIDIA's sin/cos are off by up to thousands of ULP (MSL allows 4): octant reduction with pi/4 in three
		// parts (Cody-Waite) and the classic single-precision minimax polynomials; |x| > 8192 keeps the driver's
		Type *ity = IntegerType::get(ft->getContext(), 32);
		if (auto *vt = dyn_cast<FixedVectorType>(ft)) ity = FixedVectorType::get(ity, vt->getNumElements());
		Id I = mapType(ity), xv = x();
		Id ax = glsl(FAbs, {xv});
		Id j = b.op(spv::OpConvertFToS, I, {fop(spv::OpFMul, ty(), {ax, fconst(*this, ft, 4.0 / M_PI)})});
		j = b.op(spv::OpIAdd, I, {j, b.op(spv::OpBitwiseAnd, I, {j, iconst(*this, ity, 1)})}); // odd octants round up
		Id y = b.op(spv::OpConvertSToF, ty(), {j});
		j = b.op(spv::OpBitwiseAnd, I, {j, iconst(*this, ity, 7)});
		Id z = glsl(Fma, {y, fconst(*this, ft, -0.78515625), ax});
		z = glsl(Fma, {y, fconst(*this, ft, -2.4187564849853515625e-4), z});
		z = glsl(Fma, {y, fconst(*this, ft, -3.77489497744594108e-8), z});
		Id zz = fop(spv::OpFMul, ty(), {z, z});
		Id sp = glsl(Fma, {glsl(Fma, {fconst(*this, ft, -1.9515295891e-4), zz, fconst(*this, ft, 8.3321608736e-3)}), zz, fconst(*this, ft, -1.6666654611e-1)});
		Id sinz = glsl(Fma, {fop(spv::OpFMul, ty(), {sp, zz}), z, z});
		Id cp = glsl(Fma, {glsl(Fma, {fconst(*this, ft, 2.443315711809948e-5), zz, fconst(*this, ft, -1.388731625493765e-3)}), zz, fconst(*this, ft, 4.166664568298827e-2)});
		Id cosz = glsl(Fma, {fop(spv::OpFMul, ty(), {cp, zz}), zz, glsl(Fma, {zz, fconst(*this, ft, -0.5), fconst(*this, ft, 1.0)})});
		Id ib = mapType(boolsLike(ity));
		auto jIs = [&](int v) { return b.op(spv::OpIEqual, ib, {j, iconst(*this, ity, (uint64_t)v)}); };
		auto bor = [&](Id a, Id c) { return b.op(spv::OpLogicalOr, ib, {a, c}); };
		Id j12 = bor(bor(jIs(1), jIs(2)), bor(jIs(5), jIs(6))); // the octants where the other polynomial applies
		Id ssin = sel(j12, cosz, sinz), scos = sel(j12, sinz, cosz);
		// signs: sin flips in octants 4-7 and for negative x; cos flips in octants 2-5
		Id hi = b.op(spv::OpSGreaterThan, ib, {j, iconst(*this, ity, 3)});
		Id sinNeg = b.op(spv::OpLogicalNotEqual, ib, {hi, b.op(spv::OpFOrdLessThan, bt(), {xv, fconst(*this, ft, 0.0)})});
		Id cosNeg = b.op(spv::OpLogicalAnd, ib, {b.op(spv::OpSGreaterThan, ib, {j, iconst(*this, ity, 1)}), b.op(spv::OpSLessThan, ib, {j, iconst(*this, ity, 6)})});
		Id sinv = sel(sinNeg, b.op(spv::OpFNegate, ty(), {ssin}), ssin);
		Id cosv = sel(cosNeg, b.op(spv::OpFNegate, ty(), {scos}), scos);
		Id r = op == "sin" ? sinv : op == "cos" ? cosv : fop(spv::OpFDiv, ty(), {sinv, cosv});
		Id driver = glsl(op == "sin" ? Sin : op == "cos" ? Cos : Tan, {xv});
		return sel(b.op(spv::OpFOrdLessThanEqual, bt(), {ax, fconst(*this, ft, 8192.0)}), r, driver);
	}
	if (op == "sin") return glsl(Sin, {x()});
	if (op == "cos") return glsl(Cos, {x()});
	if (op == "tan") return glsl(Tan, {x()});
	if (own && (op == "asin" || op == "acos")) {
		// asin x = atan(x / sqrt((1 - x)(1 + x))); acos x = pi/2 - asin x, the latter through atan2 for accuracy near 1
		Id xv = x();
		Id c = glsl(Sqrt, {mul(fop(spv::OpFSub, ty(), {F(1.0), xv}), add(F(1.0), xv))});
		Id r;
		if (op == "asin")
			r = sel(b.op(spv::OpFOrdEqual, bt(), {c, F(0.0)}), mul(F(M_PI_2), glsl(FSign, {xv})), ownAtan(fop(spv::OpFDiv, ty(), {xv, c})));
		else {
			Id at = ownAtan(fop(spv::OpFDiv, ty(), {c, xv})); // acos = atan2(c, x)
			r = sel(lt(xv, F(0.0)), add(at, F(M_PI)), sel(b.op(spv::OpFOrdEqual, bt(), {xv, F(0.0)}), F(M_PI_2), at));
		}
		return sel(gt(glsl(FAbs, {xv}), F(1.0)), F(NAN), r);
	}
	if (own && op == "atan") return ownAtan(x());
	if (op == "asin") return glsl(Asin, {x()});
	if (op == "acos") return glsl(Acos, {x()});
	if (op == "atan") return glsl(Atan, {x()});
	if (op == "sinh") return glsl(Sinh, {x()});
	if (op == "cosh") return glsl(Cosh, {x()});
	if (own && op == "tanh") {
		// lavapipe's tanh: 510 ULP. Small |x|: odd polynomial; else 1 - 2 / (e^2|x| + 1)
		Id xv = x(), a = glsl(FAbs, {xv}), z = mul(xv, xv);
		Id p = fma3(fma3(fma3(fma3(F(-5.70498872745e-3), z, F(2.06390887954e-2)), z, F(-5.37397155531e-2)), z, F(1.33314422036e-1)), z, F(-3.33332819422e-1));
		Id small = fma3(mul(p, z), xv, xv);
		Id large = fop(spv::OpFSub, ty(), {F(1.0), fop(spv::OpFDiv, ty(), {F(2.0), add(ownExp(mul(a, F(2.0))), F(1.0))})});
		large = sel(lt(xv, F(0.0)), b.op(spv::OpFNegate, ty(), {large}), large);
		return sel(gt(a, F(0.625)), large, small);
	}
	if (op == "tanh") return glsl(Tanh, {x()});
	if (op == "asinh") return glsl(Asinh, {x()});
	if (op == "acosh") return glsl(Acosh, {x()});
	if (op == "atanh") return glsl(Atanh, {x()});
	if (op == "atan2") {
		// atan2(±0, x) pinned by C99 Annex F (03-T1-20): ±π for x < 0 or x = -0, else ±0; lavapipe gave 3π/4
		Id y = arg(0), xx = arg(1), r;
		if (own) { // atan(y / x) placed in its quadrant (lavapipe's atan2: 331 ULP)
			Id at = ownAtan(fop(spv::OpFDiv, ty(), {y, xx}));
			Id negx = lt(xx, F(0.0));
			Id piSigned = sel(lt(y, F(0.0)), F(-M_PI), F(M_PI));
			r = sel(negx, add(at, piSigned), at);
			// x = 0: +-pi/2; both infinite: the driver's answer
			r = sel(b.op(spv::OpFOrdEqual, bt(), {xx, F(0.0)}), mul(F(M_PI_2), glsl(FSign, {y})), r);
			r = sel(b.op(spv::OpLogicalAnd, bt(), {b.op(spv::OpIsInf, bt(), {xx}), b.op(spv::OpIsInf, bt(), {y})}), glsl(Atan2, {y, xx}), r);
		} else
			r = glsl(Atan2, {y, xx});
		Type *ity = IntegerType::get(ft->getContext(), ft->getScalarSizeInBits());
		if (auto *vt = dyn_cast<FixedVectorType>(ft)) ity = FixedVectorType::get(ity, vt->getNumElements());
		Id I = mapType(ity);
		Id signX = b.op(spv::OpSLessThan, bt(), {b.op(spv::OpBitcast, I, {xx}), iconst(*this, ity, 0)}); // x < 0 or -0
		Id zeroY = b.op(spv::OpFOrdEqual, bt(), {y, fconst(*this, ft, 0.0)});
		Id sgnBit = iconst(*this, ity, 1ull << (ft->getScalarSizeInBits() - 1));
		auto withSignOfY = [&](Id v) {
			Id vi = b.op(spv::OpBitcast, I, {v}), yi = b.op(spv::OpBitcast, I, {y});
			return b.op(spv::OpBitcast, ty(), {b.op(spv::OpBitwiseOr, I, {vi, b.op(spv::OpBitwiseAnd, I, {yi, sgnBit})})});
		};
		Id special = sel(signX, withSignOfY(fconst(*this, ft, M_PI)), withSignOfY(fconst(*this, ft, 0.0)));
		return sel(zeroY, special, r);
	}
	if (own && op == "exp") return ownExp(x());
	if (own && op == "exp10") {
		// e^(x ln10) with the product's rounding error carried: x ln10 = hi + lo, e^hi (1 + lo)
		Id xv = x(), hi = mul(xv, F(2.302585092994046));
		Id lo = fma3(xv, F(2.302585092994046), b.op(spv::OpFNegate, ty(), {hi}));
		lo = fma3(xv, F(-8.7660917e-8), lo);
		Id e = ownExp(hi);
		return fma3(e, lo, e);
	}
	if (op == "exp") return glsl(Exp, {x()});
	if (op == "exp2") return glsl(Exp2, {x()});
	if (op == "exp10") return glsl(Exp2, {b.op(spv::OpFMul, ty(), {x(), fconst(*this, ft, std::log2(10.0))})});
	if ((op == "log" || op == "log2" || op == "log10") && ft->getScalarType()->isFloatTy() && precise) {
		// drivers' log2 loses hundreds of ULP near 1 (NVIDIA 305, lavapipe 364; MSL allows 3): x = m * 2^e with m in
		// [sqrt(1/2), sqrt(2)), log(m) = 2 atanh(s) with s = (m - 1) / (m + 1), a short odd series (|s| <= 0.1716)
		Type *ity = IntegerType::get(ft->getContext(), 32);
		if (auto *vt = dyn_cast<FixedVectorType>(ft)) ity = FixedVectorType::get(ity, vt->getNumElements());
		Id I = mapType(ity), xv = x();
		Id bits = b.op(spv::OpBitcast, I, {xv});
		// normal inputs only here; zero, negative, inf, NaN and denormals keep the driver's answer below
		Id e = b.op(spv::OpISub, I, {b.op(spv::OpShiftRightLogical, I, {bits, iconst(*this, ity, 23)}), iconst(*this, ity, 127)});
		Id mbits = b.op(spv::OpBitwiseOr, I, {b.op(spv::OpBitwiseAnd, I, {bits, iconst(*this, ity, 0x007fffff)}), iconst(*this, ity, 0x3f800000)});
		Id m = b.op(spv::OpBitcast, ty(), {mbits}); // [1, 2)
		Id big = b.op(spv::OpFOrdGreaterThan, bt(), {m, fconst(*this, ft, 1.41421356)});
		m = sel(big, fop(spv::OpFMul, ty(), {m, fconst(*this, ft, 0.5)}), m);
		e = b.op(spv::OpSelect, I, {big, b.op(spv::OpIAdd, I, {e, iconst(*this, ity, 1)}), e});
		Id f = fop(spv::OpFSub, ty(), {m, fconst(*this, ft, 1.0)});
		Id sv = fop(spv::OpFDiv, ty(), {f, fop(spv::OpFAdd, ty(), {m, fconst(*this, ft, 1.0)})});
		Id s2 = fop(spv::OpFMul, ty(), {sv, sv});
		// 2 atanh(s) = 2s + 2s^3/3 + 2s^5/5 + ... ; Horner in s^2
		Id poly = fconst(*this, ft, 2.0 / 13);
		for (double c : {2.0 / 11, 2.0 / 9, 2.0 / 7, 2.0 / 5, 2.0 / 3})
			poly = glsl(Fma, {poly, s2, fconst(*this, ft, c)});
		// log(m) = 2s + s * s2 * poly
		Id lnm = glsl(Fma, {fop(spv::OpFMul, ty(), {sv, s2}), poly, fop(spv::OpFMul, ty(), {sv, fconst(*this, ft, 2.0)})});
		Id ef = b.op(spv::OpConvertSToF, ty(), {e});
		Id r;
		if (op == "log")
			r = glsl(Fma, {ef, fconst(*this, ft, 0.693145751953125), glsl(Fma, {ef, fconst(*this, ft, 1.428606765330187e-06), lnm})});
		else if (op == "log2")
			r = fop(spv::OpFAdd, ty(), {ef, fop(spv::OpFMul, ty(), {lnm, fconst(*this, ft, 1.4426950408889634)})});
		else
			r = glsl(Fma, {ef, fconst(*this, ft, 0.30102999566398120), fop(spv::OpFMul, ty(), {lnm, fconst(*this, ft, 0.43429448190325182)})});
		Id driver = op == "log" ? glsl(Log, {xv}) : op == "log2" ? glsl(Log2, {xv}) : fop(spv::OpFMul, ty(), {glsl(Log2, {xv}), fconst(*this, ft, std::log10(2.0))});
		Id normal = b.op(spv::OpLogicalAnd, bt(), {b.op(spv::OpFOrdGreaterThanEqual, bt(), {xv, fconst(*this, ft, 1.17549435e-38)}),
		                                         b.op(spv::OpFOrdLessThan, bt(), {xv, fconst(*this, ft, 3.4028234e38)})});
		return sel(normal, r, driver);
	}
	if (op == "log") return glsl(Log, {x()});
	if (op == "log2") return glsl(Log2, {x()});
	if (op == "log10") return b.op(spv::OpFMul, ty(), {glsl(Log2, {x()}), fconst(*this, ft, std::log10(2.0))});
	if (op == "sinpi" || op == "cospi") {
		// exact reduction first: r = x - 2 round(x / 2) in [-1, 1], then into [-1/2, 1/2] by symmetry, so integer
		// and half-integer inputs give exact zeros (sin(pi * x) of a large x was off by whole periods)
		Id xv = x();
		Id half = fop(spv::OpFMul, ty(), {xv, fconst(*this, ft, 0.5)});
		Id r = fop(spv::OpFSub, ty(), {xv, fop(spv::OpFMul, ty(), {glsl(RoundEven, {half}), fconst(*this, ft, 2.0)})});
		if (op == "cospi") // cos(pi r) = sin(pi (1/2 - |r|))
			r = fop(spv::OpFSub, ty(), {fconst(*this, ft, 0.5), glsl(FAbs, {r})});
		Id sg = glsl(FSign, {r});
		Id folded = sel(b.op(spv::OpFOrdGreaterThan, bt(), {glsl(FAbs, {r}), fconst(*this, ft, 0.5)}), fop(spv::OpFSub, ty(), {sg, r}), r);
		Id a = fop(spv::OpFMul, ty(), {folded, fconst(*this, ft, M_PI)}); // |a| <= pi/2
		if (!ft->getScalarType()->isFloatTy() || !precise)
			return glsl(Sin, {a});
		// the minimax polynomials directly (no reduction needed): sin for |a| <= pi/4, cos(pi/2 - |a|) above
		auto F2 = [&](double v) { return fconst(*this, ft, v); };
		Id aa = glsl(FAbs, {a});
		Id useCos = b.op(spv::OpFOrdGreaterThan, bt(), {aa, F2(M_PI_4)});
		Id z = sel(useCos, fop(spv::OpFSub, ty(), {F2(M_PI_2), aa}), aa);
		Id zz = fop(spv::OpFMul, ty(), {z, z});
		Id sp = glsl(Fma, {glsl(Fma, {F2(-1.9515295891e-4), zz, F2(8.3321608736e-3)}), zz, F2(-1.6666654611e-1)});
		Id sinz = glsl(Fma, {fop(spv::OpFMul, ty(), {sp, zz}), z, z});
		Id cp = glsl(Fma, {glsl(Fma, {F2(2.443315711809948e-5), zz, F2(-1.388731625493765e-3)}), zz, F2(4.166664568298827e-2)});
		Id cosz = glsl(Fma, {fop(spv::OpFMul, ty(), {cp, zz}), zz, glsl(Fma, {zz, F2(-0.5), F2(1.0)})});
		Id m = sel(useCos, cosz, sinz);
		return sel(b.op(spv::OpFOrdLessThan, bt(), {a, F2(0.0)}), b.op(spv::OpFNegate, ty(), {m}), m);
	}
	if (op == "tanpi") return glsl(Tan, {b.op(spv::OpFMul, ty(), {x(), fconst(*this, ft, M_PI)})});
	if (op == "pow" || op == "powr") {
		// C99 Annex F pinned cases (03-T1-20): pow(1, y) = 1 and pow(x, 0) = 1 even for NaN; negative x: NaN
		Id p = glsl(Exp2, {b.op(spv::OpFMul, ty(), {arg(1), glsl(Log2, {arg(0)})})});
		Id one = fconst(*this, ft, 1.0);
		Id c = b.op(spv::OpLogicalOr, bt(), {b.op(spv::OpFOrdEqual, bt(), {arg(0), one}), b.op(spv::OpFOrdEqual, bt(), {arg(1), fconst(*this, ft, 0.0)})});
		return sel(c, one, p);
	}
	if (op == "fmin") return glsl(NMin, {arg(0), arg(1)});
	if (op == "fmax") return glsl(NMax, {arg(0), arg(1)});
	if (op == "fmin3") return glsl(NMin, {glsl(NMin, {arg(0), arg(1)}), arg(2)});
	if (op == "fmax3") return glsl(NMax, {glsl(NMax, {arg(0), arg(1)}), arg(2)});
	if (op == "fmedian3") // max(min(a,b), min(max(a,b),c)) with NaN-ignoring min/max (03 §9.4)
		return glsl(NMax, {glsl(NMin, {arg(0), arg(1)}), glsl(NMin, {glsl(NMax, {arg(0), arg(1)}), arg(2)})});
	if (op == "clamp") return glsl(NMin, {glsl(NMax, {arg(0), arg(1)}), arg(2)});
	if (op == "saturate") return glsl(NMin, {glsl(NMax, {x(), fconst(*this, ft, 0.0)}), fconst(*this, ft, 1.0)});
	if (op == "mix") return glsl(FMix, {arg(0), arg(1), arg(2)});
	if (op == "fma" || op == "mad") return glsl(Fma, {arg(0), arg(1), arg(2)});
	if (op == "ldexp" && ft->getScalarType()->isFloatTy()) {
		// x * 2^e as two exact power-of-two factors: GLSL's Ldexp is undefined past the range (lavapipe gave 0
		// for ldexp(1, 128) instead of +inf, 03-T1-20)
		Type *it = ci->getArgOperand(1)->getType();
		Id I = mapType(it);
		auto sclamp = [&](Id v, int64_t lo, int64_t hi) {
			return b.op(spv::OpExtInst, I, {b.glsl450(), SClamp, v, iconst(*this, it, (uint64_t)lo), iconst(*this, it, (uint64_t)hi)});
		};
		Id e = sclamp(arg(1), -300, 300);
		Id e1 = b.op(spv::OpShiftRightArithmetic, I, {e, iconst(*this, it, 1)});
		Id e2 = b.op(spv::OpISub, I, {e, e1});
		auto pow2 = [&](Id k) { // 2^k for k in [-150, 150], clamped to the normal range
			Id kc = sclamp(k, -126, 127);
			Id bits = b.op(spv::OpShiftLeftLogical, I, {b.op(spv::OpIAdd, I, {kc, iconst(*this, it, 127)}), iconst(*this, it, 23)});
			return b.op(spv::OpBitcast, ty(), {bits});
		};
		return fop(spv::OpFMul, ty(), {fop(spv::OpFMul, ty(), {x(), pow2(e1)}), pow2(e2)});
	}
	if (op == "ldexp") return glsl(Ldexp, {x(), arg(1)});
	if (op == "fmod") return b.op(spv::OpFRem, ty(), {arg(0), arg(1)});
	if (op == "copysign") {
		unsigned w = ft->getScalarSizeInBits();
		Type *it = IntegerType::get(ft->getContext(), w);
		if (auto *vt = dyn_cast<FixedVectorType>(ft)) it = FixedVectorType::get(it, vt->getNumElements());
		Id I = mapType(it), sign = iconst(*this, it, 1ull << (w - 1));
		Id a = b.op(spv::OpBitcast, I, {arg(0)}), c = b.op(spv::OpBitcast, I, {arg(1)});
		Id r = b.op(spv::OpBitwiseOr, I, {b.op(spv::OpBitwiseAnd, I, {a, b.op(spv::OpNot, I, {sign})}), b.op(spv::OpBitwiseAnd, I, {c, sign})});
		return b.op(spv::OpBitcast, ty(), {r});
	}
	if (op == "step") return glsl(Step, {arg(0), arg(1)});
	if (op == "smoothstep") return glsl(SmoothStep, {arg(0), arg(1), arg(2)});
	if (op == "dot") return b.op(spv::OpDot, ty(), {arg(0), arg(1)});
	if (op == "length") return glsl(Length, {x()});
	if (op == "distance") return glsl(Distance, {arg(0), arg(1)});
	if (op == "normalize") return glsl(Normalize, {x()});
	if (op == "cross") return glsl(Cross, {arg(0), arg(1)});
	throw Unsupported("AIR intrinsic " + full);
}

} // namespace air2spv
