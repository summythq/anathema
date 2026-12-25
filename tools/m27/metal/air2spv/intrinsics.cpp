// SPDX-License-Identifier: MIT
// intrinsics.cpp: calls to air.* and llvm.* declarations (spec 02 §9, 03 §4-§9).
#include "internal.h"

#include <llvm/IR/Constants.h>
#include <llvm/IR/Instructions.h>
#include <llvm/IR/IntrinsicInst.h>

using namespace llvm;

namespace air2spv {

namespace {
enum Glsl : uint32_t {
	Round = 1, RoundEven = 2, Trunc = 3, FAbs = 4, SAbs = 5, FSign = 6, SSign = 7, Floor = 8, Ceil = 9, Fract = 10,
	Sin = 13, Cos = 14, Tan = 15, Asin = 16, Acos = 17, Atan = 18, Sinh = 19, Cosh = 20, Tanh = 21, Asinh = 22,
	Acosh = 23, Atanh = 24, Atan2 = 25, Pow = 26, Exp = 27, Log = 28, Exp2 = 29, Log2 = 30, Sqrt = 31,
	InverseSqrt = 32, FMin = 37, UMin = 38, SMin = 39, FMax = 40, UMax = 41, SMax = 42, FClamp = 43, UClamp = 44,
	SClamp = 45, FMix = 46, Step = 48, SmoothStep = 49, Fma = 50, Ldexp = 53, FindILsb = 73, FindSMsb = 74,
	FindUMsb = 75, NMin = 79, NMax = 80, NClamp = 81,
};
}

static Id splatConst(SpvBuilder &b, Id scalar, Id type, Type *t)
{
	if (auto *vt = dyn_cast<FixedVectorType>(t))
		return b.cComposite(type, std::vector<Id>(vt->getNumElements(), scalar));
	return scalar;
}

Id Translator::call(CallInst *ci)
{
	Function *f = ci->getCalledFunction();
	std::string n = f->getName().str();
	Type *t = ci->getType();
	auto arg = [&](unsigned i) { return value(ci->getArgOperand(i)); };
	auto ext = [&](uint32_t inst, std::vector<uint32_t> ops) {
		std::vector<uint32_t> all{b.glsl450(), inst};
		all.insert(all.end(), ops.begin(), ops.end());
		return b.op(spv::OpExtInst, mapType(t), all);
	};

	// ---- llvm.* intrinsics Apple's optimizer leaves in AIR
	if (auto *ii = dyn_cast<IntrinsicInst>(ci)) {
		switch (ii->getIntrinsicID()) {
		case Intrinsic::lifetime_start: case Intrinsic::lifetime_end: case Intrinsic::assume:
		case Intrinsic::experimental_noalias_scope_decl: case Intrinsic::dbg_declare: case Intrinsic::dbg_value:
		case Intrinsic::dbg_label: case Intrinsic::donothing: case Intrinsic::sideeffect:
			return 0;
		case Intrinsic::fma: return ext(Fma, {arg(0), arg(1), arg(2)});
		case Intrinsic::fmuladd:
			// "fused or not": with fast math off, not (T1-G1 SAXPY is compared bit for bit without fusion)
			if (precise)
				return fop(spv::OpFAdd, mapType(t), {fop(spv::OpFMul, mapType(t), {arg(0), arg(1)}), arg(2)});
			return ext(Fma, {arg(0), arg(1), arg(2)});
		case Intrinsic::fabs: return ext(FAbs, {arg(0)});
		case Intrinsic::sqrt: return ext(Sqrt, {arg(0)});
		case Intrinsic::floor: return ext(Floor, {arg(0)});
		case Intrinsic::ceil: return ext(Ceil, {arg(0)});
		case Intrinsic::trunc: return ext(Trunc, {arg(0)});
		case Intrinsic::rint: case Intrinsic::roundeven: case Intrinsic::nearbyint: return ext(RoundEven, {arg(0)});
		case Intrinsic::round: return ext(Round, {arg(0)});
		case Intrinsic::minnum: return ext(NMin, {arg(0), arg(1)});
		case Intrinsic::maxnum: return ext(NMax, {arg(0), arg(1)});
		case Intrinsic::smin: return ext(SMin, {arg(0), arg(1)});
		case Intrinsic::smax: return ext(SMax, {arg(0), arg(1)});
		case Intrinsic::umin: return ext(UMin, {arg(0), arg(1)});
		case Intrinsic::umax: return ext(UMax, {arg(0), arg(1)});
		case Intrinsic::abs: return ext(SAbs, {arg(0)});
		case Intrinsic::ctpop: return bitCount(arg(0), t);
		case Intrinsic::usub_sat: // max(x, y) - y
			return b.op(spv::OpISub, mapType(t), {ext(UMax, {arg(0), arg(1)}), arg(1)});
		case Intrinsic::fshl: { // the high half of x:y shifted left by z % 32
			if (t->getScalarSizeInBits() != 32)
				throw Unsupported("LLVM intrinsic " + n);
			Id ty = mapType(t), c31 = splatConst(b, b.cU32(31), ty, t);
			Id k = b.op(spv::OpBitwiseAnd, ty, {arg(2), c31});
			// y goes right in two steps: SPIR-V leaves a shift by 32 undefined
			Id low = b.op(spv::OpShiftRightLogical, ty, {b.op(spv::OpShiftRightLogical, ty, {arg(1), splatConst(b, b.cU32(1), ty, t)}), b.op(spv::OpISub, ty, {c31, k})});
			return b.op(spv::OpBitwiseOr, ty, {b.op(spv::OpShiftLeftLogical, ty, {arg(0), k}), low});
		}
		case Intrinsic::bitreverse: return b.op(spv::OpBitReverse, mapType(t), {arg(0)});
		case Intrinsic::copysign: {
			// |x| with y's sign bit
			unsigned w = t->getScalarSizeInBits();
			Id it = b.tInt(w);
			if (auto *vt = dyn_cast<FixedVectorType>(t)) it = b.tVec(it, vt->getNumElements());
			Id sign = splatConst(b, b.cInt(b.tInt(w), 1ull << (w - 1)), it, t);
			Id x = b.op(spv::OpBitcast, it, {arg(0)}), y = b.op(spv::OpBitcast, it, {arg(1)});
			Id r = b.op(spv::OpBitwiseOr, it, {b.op(spv::OpBitwiseAnd, it, {x, b.op(spv::OpNot, it, {sign})}),
			                                  b.op(spv::OpBitwiseAnd, it, {y, sign})});
			return b.op(spv::OpBitcast, mapType(t), {r});
		}
		case Intrinsic::memcpy: case Intrinsic::memmove: case Intrinsic::memset: {
			auto *len = dyn_cast<ConstantInt>(ci->getArgOperand(2));
			if (!len || len->getZExtValue() > 4096)
				throw Unsupported("memcpy/memset of a run-time or large length");
			uint64_t nbytes = len->getZExtValue();
			unsigned das = ci->getArgOperand(0)->getType()->getPointerAddressSpace();
			Id dst = arg(0);
			Type *i8 = Type::getInt8Ty(ci->getContext());
			// word steps when both sides allow it (align >= 4 and length a multiple of 4), else bytes
			auto *mi = cast<MemIntrinsic>(ci);
			uint64_t dal = mi->getDestAlign() ? mi->getDestAlign()->value() : 1;
			uint64_t sal = dal;
			unsigned sas = 0;
			Id src = 0;
			if (auto *mt = dyn_cast<MemTransferInst>(ci)) {
				sas = mt->getSourceAddressSpace();
				src = arg(1);
				sal = mt->getSourceAlign() ? mt->getSourceAlign()->value() : 1;
			}
			bool words = dal >= 4 && sal >= 4 && nbytes % 4 == 0;
			Type *ut = words ? Type::getInt32Ty(ci->getContext()) : i8;
			uint64_t step = words ? 4 : 1;
			Id fill = 0;
			if (!src) {
				Id byte = arg(1);
				if (words) {
					Id b32 = b.op(spv::OpUConvert, tU32, {byte});
					fill = b.op(spv::OpIMul, tU32, {b32, b.cU32(0x01010101u)});
				} else
					fill = byte;
			}
			auto off = [&](Id base, unsigned as, uint64_t o) {
				return wide(as) ? b.op(spv::OpIAdd, tU64, {base, b.cU64(o)}) : b.op(spv::OpIAdd, tU32, {base, b.cU32((uint32_t)o)});
			};
			// memmove of overlapping ranges: load everything first
			std::vector<Id> loaded;
			if (src) {
				curSlot = wide(sas) ? slotOf(ci->getArgOperand(1)) : -1;
				for (uint64_t o = 0; o < nbytes; o += step)
					loaded.push_back(load(ut, sas, off(src, sas, o), MinAlign(sal, o)));
				curSlot = -1;
			}
			int dslot = wide(das) ? slotOf(ci->getArgOperand(0)) : -1;
			auto doStores = [&] {
				size_t k = 0;
				curSlot = dslot;
				for (uint64_t o = 0; o < nbytes; o += step)
					store(ut, das, off(dst, das, o), src ? loaded[k++] : fill, MinAlign(dal, o));
				curSlot = -1;
			};
			if (das == 0) doStores(); else guarded(doStores);
			return 0;
		}
		default:
			throw Unsupported("LLVM intrinsic " + n);
		}
	}

	if (n.rfind("air.", 0) != 0)
		throw Unsupported("call to undefined function '" + n + "'" +
		                  (StringRef(n).ends_with(".MTL_VISIBLE_FN_REF") ? " (a [[visible]] function none of the pipeline's linked functions defines)" : ""));
	return airCall(ci, n);
}

} // namespace air2spv
