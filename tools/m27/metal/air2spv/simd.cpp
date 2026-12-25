// SPDX-License-Identifier: MIT
// simd.cpp: SIMD-group and quad-group functions (spec 03 §8). SIMD-groups are 32 lanes of consecutive linear
// thread indices on every device. With 32-wide Vulkan subgroups (the runtime asks for exactly 32 and full subgroups
// where the device allows it) they map to GroupNonUniform operations. Narrower subgroups (lavapipe: 8) are emulated
// through a per-SIMD-group scratch area in threadgroup memory (simdEmulated).
#include "internal.h"

#include <llvm/IR/Constants.h>
#include <llvm/IR/Instructions.h>
#include <functional>

using namespace llvm;

namespace air2spv {

Id Translator::laneId()
{
	if (!laneCache) {
		Id idx = b.op(spv::OpLoad, tU32, {inLocalIndex});
		laneCache = b.op(spv::OpBitwiseAnd, tU32, {idx, b.cU32(31)});
	}
	return laneCache;
}

Id Translator::simdCall(CallInst *ci, const std::string &full, const std::string &op, const std::string &rest)
{
	if (opt.subgroupSize != 32)
		return simdEmulated(ci, full, op, rest);
	Type *t = ci->getType();
	Id ty = t->isVoidTy() ? 0 : mapType(t);
	auto arg = [&](unsigned i) { return value(ci->getArgOperand(i)); };
	Id sg = b.cU32(spv::ScopeSubgroup);
	b.capability(spv::CapabilityGroupNonUniform);
	info.usesSimdgroup = true;
	bool isF = t->isVoidTy() ? false : t->getScalarType()->isFloatingPointTy();
	bool sgn = rest.rfind("s.", 0) == 0;
	auto lane32 = [&](unsigned i) { // a lane operand (i16 or i32) as u32
		Value *v = ci->getArgOperand(i);
		Id x = value(v);
		return v->getType()->getIntegerBitWidth() == 32 ? x : b.op(spv::OpUConvert, tU32, {x});
	};
	auto shuffle = [&](Id v, Id lane) {
		b.capability(spv::CapabilityGroupNonUniformShuffle);
		return b.op(spv::OpGroupNonUniformShuffle, ty, {sg, v, lane});
	};
	auto reduce = [&](spv::GroupOperation g, spv::Op fop, spv::Op iop, spv::Op sop, spv::Op uop) {
		b.capability(spv::CapabilityGroupNonUniformArithmetic);
		spv::Op o = isF ? fop : (sop != spv::OpNop && sgn ? sop : (uop != spv::OpNop && !sgn ? uop : iop));
		return b.op(o, ty, {sg, (uint32_t)g, arg(0)});
	};
	std::string o = op;
	Id lane = laneId();
	if (o == "simd_shuffle" || o == "simd_broadcast") return shuffle(arg(0), lane32(1));
	if (o == "simd_shuffle_xor") return shuffle(arg(0), b.op(spv::OpBitwiseXor, tU32, {lane, lane32(1)}));
	if (o == "simd_shuffle_up") {
		Id d = lane32(1);
		Id src = b.op(spv::OpISub, tU32, {lane, d});
		Id v = shuffle(arg(0), b.op(spv::OpBitwiseAnd, tU32, {src, b.cU32(31)}));
		return b.op(spv::OpSelect, ty, {b.op(spv::OpULessThan, tBool, {lane, d}), arg(0), v}); // lanes < d keep theirs
	}
	if (o == "simd_shuffle_down") {
		Id d = lane32(1);
		Id src = b.op(spv::OpIAdd, tU32, {lane, d});
		Id v = shuffle(arg(0), b.op(spv::OpBitwiseAnd, tU32, {src, b.cU32(31)}));
		return b.op(spv::OpSelect, ty, {b.op(spv::OpUGreaterThanEqual, tBool, {src, b.cU32(32)}), arg(0), v});
	}
	if (o == "simd_shuffle_rotate_down") return shuffle(arg(0), b.op(spv::OpBitwiseAnd, tU32, {b.op(spv::OpIAdd, tU32, {lane, lane32(1)}), b.cU32(31)}));
	if (o == "simd_shuffle_rotate_up") return shuffle(arg(0), b.op(spv::OpBitwiseAnd, tU32, {b.op(spv::OpISub, tU32, {lane, lane32(1)}), b.cU32(31)}));
	if (o == "simd_shuffle_and_fill_down" || o == "simd_shuffle_and_fill_up") {
		// (data, filling, delta, modulo): within blocks of `modulo` lanes
		bool down = o == "simd_shuffle_and_fill_down";
		Id d = lane32(2), m = ci->arg_size() > 3 ? lane32(3) : b.cU32(32);
		Id inBlock = b.op(spv::OpUMod, tU32, {lane, m});
		Id base = b.op(spv::OpISub, tU32, {lane, inBlock});
		Id j = down ? b.op(spv::OpIAdd, tU32, {inBlock, d}) : b.op(spv::OpISub, tU32, {b.op(spv::OpIAdd, tU32, {inBlock, m}), d});
		// down: j < m takes data from base+j, else filling from base+j-m; up: j >= m takes data from base+j-m
		Id jm = b.op(spv::OpUMod, tU32, {j, m});
		Id fromData = b.op(down ? spv::OpULessThan : spv::OpUGreaterThanEqual, tBool, {j, m});
		Id src = b.op(spv::OpIAdd, tU32, {base, jm});
		Id dv = shuffle(arg(0), src), fv = shuffle(arg(1), src);
		return b.op(spv::OpSelect, ty, {fromData, dv, fv});
	}
	if (o == "simd_ballot") {
		b.capability(spv::CapabilityGroupNonUniformBallot);
		Id v4 = b.op(spv::OpGroupNonUniformBallot, b.tVec(tU32, 4), {sg, arg(0)});
		Id lo = b.op(spv::OpCompositeExtract, tU32, {v4, 0});
		return b.op(spv::OpUConvert, tU64, {lo}); // 32 lanes: the high half is 0
	}
	if (o == "simd_active_threads_mask") {
		b.capability(spv::CapabilityGroupNonUniformBallot);
		Id v4 = b.op(spv::OpGroupNonUniformBallot, b.tVec(tU32, 4), {sg, b.cBool(true)});
		return b.op(spv::OpUConvert, tU64, {b.op(spv::OpCompositeExtract, tU32, {v4, 0})});
	}
	if (o == "simd_all" || o == "simd_any") {
		b.capability(spv::CapabilityGroupNonUniformVote);
		return b.op(o == "simd_all" ? spv::OpGroupNonUniformAll : spv::OpGroupNonUniformAny, ty, {sg, arg(0)});
	}
	if (o == "simd_is_first") return b.op(spv::OpGroupNonUniformElect, ty, {sg});
	if (o == "simd_broadcast_first") {
		b.capability(spv::CapabilityGroupNonUniformBallot);
		return b.op(spv::OpGroupNonUniformBroadcastFirst, ty, {sg, arg(0)});
	}
	if ((o == "simd_sum" || o == "simd_product") && isF) {
		// floats: a fixed butterfly (xor 16, 8, 4, 2, 1), the same order as the emulated path, so every device
		// gives the same bits (03-T1-11)
		Id v = arg(0);
		for (uint32_t m = 16; m; m >>= 1)
			v = b.op(o == "simd_sum" ? spv::OpFAdd : spv::OpFMul, ty, {v, shuffle(v, b.op(spv::OpBitwiseXor, tU32, {lane, b.cU32(m)}))});
		return v;
	}
	if (o == "simd_sum") return reduce(spv::GroupOperationReduce, spv::OpGroupNonUniformFAdd, spv::OpGroupNonUniformIAdd, spv::OpNop, spv::OpNop);
	if (o == "simd_product") return reduce(spv::GroupOperationReduce, spv::OpGroupNonUniformFMul, spv::OpGroupNonUniformIMul, spv::OpNop, spv::OpNop);
	if (o == "simd_min") return reduce(spv::GroupOperationReduce, spv::OpGroupNonUniformFMin, spv::OpGroupNonUniformUMin, spv::OpGroupNonUniformSMin, spv::OpGroupNonUniformUMin);
	if (o == "simd_max") return reduce(spv::GroupOperationReduce, spv::OpGroupNonUniformFMax, spv::OpGroupNonUniformUMax, spv::OpGroupNonUniformSMax, spv::OpGroupNonUniformUMax);
	if (o == "simd_and") return reduce(spv::GroupOperationReduce, spv::OpNop, spv::OpGroupNonUniformBitwiseAnd, spv::OpNop, spv::OpNop);
	if (o == "simd_or") return reduce(spv::GroupOperationReduce, spv::OpNop, spv::OpGroupNonUniformBitwiseOr, spv::OpNop, spv::OpNop);
	if (o == "simd_xor") return reduce(spv::GroupOperationReduce, spv::OpNop, spv::OpGroupNonUniformBitwiseXor, spv::OpNop, spv::OpNop);
	if (o == "simd_prefix_inclusive_sum") return reduce(spv::GroupOperationInclusiveScan, spv::OpGroupNonUniformFAdd, spv::OpGroupNonUniformIAdd, spv::OpNop, spv::OpNop);
	if (o == "simd_prefix_exclusive_sum") return reduce(spv::GroupOperationExclusiveScan, spv::OpGroupNonUniformFAdd, spv::OpGroupNonUniformIAdd, spv::OpNop, spv::OpNop);
	if (o == "simd_prefix_inclusive_product") return reduce(spv::GroupOperationInclusiveScan, spv::OpGroupNonUniformFMul, spv::OpGroupNonUniformIMul, spv::OpNop, spv::OpNop);
	if (o == "simd_prefix_exclusive_product") return reduce(spv::GroupOperationExclusiveScan, spv::OpGroupNonUniformFMul, spv::OpGroupNonUniformIMul, spv::OpNop, spv::OpNop);
	// quad-groups: 4 consecutive lanes
	if (o == "quad_shuffle" || o == "quad_broadcast")
		return shuffle(arg(0), b.op(spv::OpBitwiseOr, tU32, {b.op(spv::OpBitwiseAnd, tU32, {lane, b.cU32(~3u)}), b.op(spv::OpBitwiseAnd, tU32, {lane32(1), b.cU32(3)})}));
	if (o == "quad_shuffle_xor") return shuffle(arg(0), b.op(spv::OpBitwiseXor, tU32, {lane, b.op(spv::OpBitwiseAnd, tU32, {lane32(1), b.cU32(3)})}));
	if (o.rfind("quad_shuffle_", 0) == 0 && (StringRef(o).ends_with("_down") || StringRef(o).ends_with("_up"))) {
		// within the four lanes; without "rotate" the lanes that would wrap keep their own value
		Id at = b.op(spv::OpBitwiseAnd, tU32, {lane, b.cU32(3)}), d = lane32(1);
		bool down = StringRef(o).ends_with("_down");
		Id from = b.op(down ? spv::OpIAdd : spv::OpISub, tU32, {at, d});
		Id v = shuffle(arg(0), b.op(spv::OpBitwiseOr, tU32, {b.op(spv::OpBitwiseAnd, tU32, {lane, b.cU32(~3u)}), b.op(spv::OpBitwiseAnd, tU32, {from, b.cU32(3)})}));
		if (o.find("_rotate_") != std::string::npos)
			return v;
		Id wraps = down ? b.op(spv::OpUGreaterThanEqual, tBool, {from, b.cU32(4)}) : b.op(spv::OpULessThan, tBool, {at, d});
		return b.op(spv::OpSelect, ty, {wraps, arg(0), v});
	}
	if (o == "quad_sum" || o == "quad_product" || o == "quad_min" || o == "quad_max" || o == "quad_and" || o == "quad_or" || o == "quad_xor") {
		b.capability(spv::CapabilityGroupNonUniformClustered);
		b.capability(spv::CapabilityGroupNonUniformArithmetic);
		std::string k = o.substr(5);
		spv::Op op2 = k == "sum" ? (isF ? spv::OpGroupNonUniformFAdd : spv::OpGroupNonUniformIAdd)
		              : k == "product" ? (isF ? spv::OpGroupNonUniformFMul : spv::OpGroupNonUniformIMul)
		              : k == "min" ? (isF ? spv::OpGroupNonUniformFMin : sgn ? spv::OpGroupNonUniformSMin : spv::OpGroupNonUniformUMin)
		              : k == "max" ? (isF ? spv::OpGroupNonUniformFMax : sgn ? spv::OpGroupNonUniformSMax : spv::OpGroupNonUniformUMax)
		              : k == "and" ? spv::OpGroupNonUniformBitwiseAnd : k == "or" ? spv::OpGroupNonUniformBitwiseOr : spv::OpGroupNonUniformBitwiseXor;
		return b.op(op2, ty, {sg, (uint32_t)spv::GroupOperationClusteredReduce, arg(0), b.cU32(4)});
	}
	throw Unsupported("SIMD-group function " + full);
}

// ---- emulation (subgroups narrower than 32: lavapipe's are 8) ------------------------------------------------
// Each lane writes its value to its word of a scratch area in threadgroup memory, a workgroup barrier makes them
// visible, and each lane reads the lanes it needs. Correct where Metal code calls SIMD functions in uniform control
// flow (reductions, scans, shuffles in straight-line code). In divergent code the barrier is not a real
// synchronization point and lanes that did not take part contribute stale values (Metal: undefined anyway for
// inactive source lanes). Recorded as a known difference (03 §8).

void Translator::emuBarrier()
{
	b.opNoResult(spv::OpControlBarrier, {b.cU32(spv::ScopeWorkgroup), b.cU32(spv::ScopeWorkgroup),
		b.cU32(spv::MemorySemanticsAcquireReleaseMask | spv::MemorySemanticsWorkgroupMemoryMask)});
}

void Translator::emuStore(Id bits)
{
	Id idx = b.op(spv::OpLoad, tU32, {inLocalIndex});
	b.opNoResult(spv::OpStore, {wordPtr(3, b.op(spv::OpIAdd, tU32, {simdScratch, idx})), bits});
}

Id Translator::emuLoad(Id lane)
{
	Id idx = b.op(spv::OpLoad, tU32, {inLocalIndex});
	Id base = b.op(spv::OpBitwiseAnd, tU32, {idx, b.cU32(~31u)});
	Id w = b.op(spv::OpIAdd, tU32, {simdScratch, b.op(spv::OpIAdd, tU32, {base, b.op(spv::OpBitwiseAnd, tU32, {lane, b.cU32(31)})})});
	return b.op(spv::OpLoad, tU32, {wordPtr(3, w)});
}

Id Translator::emuExchange(Id bits, Id srcLane)
{
	emuBarrier(); // the previous exchange's reads are done
	emuStore(bits);
	emuBarrier();
	return emuLoad(srcLane);
}

Id Translator::simdEmulated(CallInst *ci, const std::string &full, const std::string &op, const std::string &rest)
{
	Type *t = ci->getType();
	info.usesSimdgroup = true;
	if (!info.simdEmulated || !simdScratch)
		throw Unsupported("SIMD-group emulation not prepared for " + full);
	auto arg = [&](unsigned i) { return value(ci->getArgOperand(i)); };
	auto lane32 = [&](unsigned i) {
		Value *v = ci->getArgOperand(i);
		Id x = value(v);
		return v->getType()->getIntegerBitWidth() == 32 ? x : b.op(spv::OpUConvert, tU32, {x});
	};
	Id lane = laneId();
	// values travel as 32-bit words: element by element for vectors
	auto toBits = [&](Id v, Type *et) -> Id {
		unsigned w = et->getPrimitiveSizeInBits();
		if (et->isIntegerTy(1)) return b.op(spv::OpSelect, tU32, {v, b.cU32(1), b.cU32(0)});
		if (w == 32) return et->isFloatingPointTy() ? b.op(spv::OpBitcast, tU32, {v}) : v;
		if (w == 16) return b.op(spv::OpUConvert, tU32, {et->isFloatingPointTy() ? b.op(spv::OpBitcast, b.tInt(16), {v}) : v});
		if (w == 8) return b.op(spv::OpUConvert, tU32, {v});
		throw Unsupported(full + " on " + std::to_string(w) + "-bit values (emulated SIMD-groups)");
	};
	auto fromBits = [&](Id u, Type *et) -> Id {
		unsigned w = et->getPrimitiveSizeInBits();
		if (et->isIntegerTy(1)) return b.op(spv::OpINotEqual, tBool, {u, b.cU32(0)});
		if (w == 32) return et->isFloatingPointTy() ? b.op(spv::OpBitcast, mapType(et), {u}) : u;
		Id n = b.op(spv::OpUConvert, b.tInt(w), {u});
		return et->isFloatingPointTy() ? b.op(spv::OpBitcast, mapType(et), {n}) : n;
	};
	// applies fn(element value, element type) -> element result to each element of argument 0
	auto perElement = [&](Value *v, std::function<Id(Id, Type *)> fn) -> Id {
		Type *vt = v->getType();
		Id x = value(v);
		auto *fv = dyn_cast<FixedVectorType>(vt);
		if (!fv) return fn(x, vt);
		std::vector<uint32_t> parts;
		for (unsigned i = 0; i < fv->getNumElements(); i++)
			parts.push_back(fn(b.op(spv::OpCompositeExtract, mapType(fv->getElementType()), {x, i}), fv->getElementType()));
		return b.op(spv::OpCompositeConstruct, mapType(vt), parts);
	};
	auto shuffleTo = [&](Value *v, Id src) {
		return perElement(v, [&](Id e, Type *et) { return fromBits(emuExchange(toBits(e, et), src), et); });
	};
	std::string o = op;
	bool sgn = rest.rfind("s.", 0) == 0;
	if (o == "simd_shuffle" || o == "simd_broadcast") return shuffleTo(ci->getArgOperand(0), lane32(1));
	if (o == "simd_shuffle_xor") return shuffleTo(ci->getArgOperand(0), b.op(spv::OpBitwiseXor, tU32, {lane, lane32(1)}));
	if (o == "simd_shuffle_up") {
		Id d = lane32(1);
		Id v = shuffleTo(ci->getArgOperand(0), b.op(spv::OpISub, tU32, {lane, d}));
		return b.op(spv::OpSelect, mapType(t), {b.op(spv::OpULessThan, tBool, {lane, d}), arg(0), v});
	}
	if (o == "simd_shuffle_down") {
		Id d = lane32(1);
		Id src = b.op(spv::OpIAdd, tU32, {lane, d});
		Id v = shuffleTo(ci->getArgOperand(0), src);
		return b.op(spv::OpSelect, mapType(t), {b.op(spv::OpUGreaterThanEqual, tBool, {src, b.cU32(32)}), arg(0), v});
	}
	if (o == "simd_shuffle_rotate_down") return shuffleTo(ci->getArgOperand(0), b.op(spv::OpIAdd, tU32, {lane, lane32(1)}));
	if (o == "simd_shuffle_rotate_up") return shuffleTo(ci->getArgOperand(0), b.op(spv::OpISub, tU32, {lane, lane32(1)}));
	if (o == "simd_shuffle_and_fill_down" || o == "simd_shuffle_and_fill_up") {
		bool down = o == "simd_shuffle_and_fill_down";
		Id d = lane32(2), m = ci->arg_size() > 3 ? lane32(3) : b.cU32(32);
		Id inBlock = b.op(spv::OpUMod, tU32, {lane, m});
		Id base = b.op(spv::OpISub, tU32, {lane, inBlock});
		Id j = down ? b.op(spv::OpIAdd, tU32, {inBlock, d}) : b.op(spv::OpISub, tU32, {b.op(spv::OpIAdd, tU32, {inBlock, m}), d});
		Id fromData = b.op(down ? spv::OpULessThan : spv::OpUGreaterThanEqual, tBool, {j, m});
		Id src = b.op(spv::OpIAdd, tU32, {base, b.op(spv::OpUMod, tU32, {j, m})});
		Id dv = shuffleTo(ci->getArgOperand(0), src), fv = shuffleTo(ci->getArgOperand(1), src);
		return b.op(spv::OpSelect, mapType(t), {fromData, dv, fv});
	}
	if (o == "quad_shuffle" || o == "quad_broadcast")
		return shuffleTo(ci->getArgOperand(0), b.op(spv::OpBitwiseOr, tU32, {b.op(spv::OpBitwiseAnd, tU32, {lane, b.cU32(~3u)}), b.op(spv::OpBitwiseAnd, tU32, {lane32(1), b.cU32(3)})}));
	if (o == "quad_shuffle_xor")
		return shuffleTo(ci->getArgOperand(0), b.op(spv::OpBitwiseXor, tU32, {lane, b.op(spv::OpBitwiseAnd, tU32, {lane32(1), b.cU32(3)})}));
	if (o.rfind("quad_shuffle_", 0) == 0 && (StringRef(o).ends_with("_down") || StringRef(o).ends_with("_up"))) {
		// within the four lanes; without "rotate" the lanes that would wrap keep their own value
		Id at = b.op(spv::OpBitwiseAnd, tU32, {lane, b.cU32(3)}), d = lane32(1);
		bool down = StringRef(o).ends_with("_down");
		Id from = b.op(down ? spv::OpIAdd : spv::OpISub, tU32, {at, d});
		Id v = shuffleTo(ci->getArgOperand(0), b.op(spv::OpBitwiseOr, tU32, {b.op(spv::OpBitwiseAnd, tU32, {lane, b.cU32(~3u)}), b.op(spv::OpBitwiseAnd, tU32, {from, b.cU32(3)})}));
		if (o.find("_rotate_") != std::string::npos)
			return v;
		Id wraps = down ? b.op(spv::OpUGreaterThanEqual, tBool, {from, b.cU32(4)}) : b.op(spv::OpULessThan, tBool, {at, d});
		return b.op(spv::OpSelect, mapType(t), {wraps, arg(0), v});
	}

	// folds over lanes: all 32 (reductions), lanes below (scans), the 4 of the quad
	auto fold = [&](Value *v, unsigned from, unsigned count, int scan /* 0 reduce, 1 inclusive, 2 exclusive */,
	                std::function<Id(Id, Id, Type *)> combine, std::function<Id(Type *)> identity) {
		return perElement(v, [&](Id e, Type *et) {
			emuBarrier();
			emuStore(toBits(e, et));
			emuBarrier();
			Id acc = identity(et);
			Id idx = b.op(spv::OpLoad, tU32, {inLocalIndex});
			Id threads = tgThreadsThis;
			for (unsigned k = 0; k < count; k++) {
				Id lk = from == 32 ? b.op(spv::OpBitwiseOr, tU32, {b.op(spv::OpBitwiseAnd, tU32, {lane, b.cU32(~3u)}), b.cU32(k)}) : b.cU32(k);
				Id val = fromBits(emuLoad(lk), et);
				// lanes past the end of the threadgroup do not exist
				Id gidx = b.op(spv::OpIAdd, tU32, {b.op(spv::OpBitwiseAnd, tU32, {idx, b.cU32(~31u)}), lk});
				Id use = b.op(spv::OpULessThan, tBool, {gidx, threads});
				if (scan == 1) use = b.op(spv::OpLogicalAnd, tBool, {use, b.op(spv::OpULessThanEqual, tBool, {lk, lane})});
				if (scan == 2) use = b.op(spv::OpLogicalAnd, tBool, {use, b.op(spv::OpULessThan, tBool, {lk, lane})});
				acc = b.op(spv::OpSelect, mapType(et), {use, combine(acc, val, et), acc});
			}
			return acc;
		});
	};
	bool isF = t->getScalarType()->isFloatingPointTy();
	auto zeroOf = [&](Type *et) { return b.cNull(mapType(et)); };
	auto oneOf = [&](Type *et) -> Id {
		if (!et->isFloatingPointTy()) return b.cInt(mapType(et), 1);
		APFloat one(1.0);
		bool lost;
		one.convert(et->getFltSemantics(), APFloat::rmNearestTiesToEven, &lost);
		return b.cFloatBits(mapType(et), one.bitcastToAPInt().getZExtValue());
	};
	auto add = [&](Id a, Id c, Type *et) { return b.op(et->isFloatingPointTy() ? spv::OpFAdd : spv::OpIAdd, mapType(et), {a, c}); };
	auto mul = [&](Id a, Id c, Type *et) { return b.op(et->isFloatingPointTy() ? spv::OpFMul : spv::OpIMul, mapType(et), {a, c}); };
	auto ext = [&](uint32_t inst, Id a, Id c, Type *et) { return b.op(spv::OpExtInst, mapType(et), {b.glsl450(), inst, a, c}); };
	if (t->getScalarType()->isHalfTy() && (o == "simd_product" || o == "simd_prefix_inclusive_product" || o == "simd_prefix_exclusive_product"))
		throw Unsupported(full + " on half (emulated)");
	auto bigOf = [&](Type *et, bool max) -> Id {
		if (et->isFloatingPointTy()) return b.cFloatBits(mapType(et), APFloat::getInf(et->getFltSemantics(), max).bitcastToAPInt().getZExtValue());
		unsigned w = et->getIntegerBitWidth();
		uint64_t v = sgn ? (max ? (1ull << (w - 1)) : ((1ull << (w - 1)) - 1)) : (max ? 0 : (w == 64 ? ~0ull : (1ull << w) - 1));
		return b.cInt(mapType(et), v);
	};
	Value *v0 = ci->arg_size() ? ci->getArgOperand(0) : nullptr; // simd_is_first and the masks take nothing
	if ((o == "simd_sum" || o == "simd_product") && isF) {
		bool sum = o == "simd_sum";
		return perElement(v0, [&](Id e, Type *et) {
			emuBarrier();
			emuStore(toBits(e, et));
			emuBarrier();
			Id idx = b.op(spv::OpLoad, tU32, {inLocalIndex});
			std::vector<Id> lv(32);
			for (unsigned k = 0; k < 32; k++) {
				Id gidx = b.op(spv::OpIAdd, tU32, {b.op(spv::OpBitwiseAnd, tU32, {idx, b.cU32(~31u)}), b.cU32(k)});
				Id use = b.op(spv::OpULessThan, tBool, {gidx, tgThreadsThis});
				lv[k] = b.op(spv::OpSelect, mapType(et), {use, fromBits(emuLoad(b.cU32(k)), et), sum ? zeroOf(et) : oneOf(et)});
			}
			// lane l at each level holds f(v[l], v[l ^ m]); every lane ends with the same value
			for (unsigned m = 16; m; m >>= 1) {
				std::vector<Id> nv(32);
				for (unsigned k = 0; k < 32; k++)
					nv[k] = (k & m) ? nv[k ^ m] : (sum ? add(lv[k], lv[k ^ m], et) : mul(lv[k], lv[k ^ m], et));
				// (k ^ m < k for the lanes with the bit set: their value was computed just before)
				lv = nv;
			}
			return lv[0];
		});
	}
	if (o == "simd_sum") return fold(v0, 0, 32, 0, add, zeroOf);
	if (o == "simd_prefix_inclusive_sum") return fold(v0, 0, 32, 1, add, zeroOf);
	if (o == "simd_prefix_exclusive_sum") return fold(v0, 0, 32, 2, add, zeroOf);
	if (o == "simd_product") return fold(v0, 0, 32, 0, mul, oneOf);
	if (o == "simd_prefix_inclusive_product") return fold(v0, 0, 32, 1, mul, oneOf);
	if (o == "simd_prefix_exclusive_product") return fold(v0, 0, 32, 2, mul, oneOf);
	if (o == "simd_min") return fold(v0, 0, 32, 0, [&](Id a, Id c, Type *et) { return ext(et->isFloatingPointTy() ? 79 : sgn ? 39 : 38, a, c, et); }, [&](Type *et) { return bigOf(et, false); });
	if (o == "simd_max") return fold(v0, 0, 32, 0, [&](Id a, Id c, Type *et) { return ext(et->isFloatingPointTy() ? 80 : sgn ? 42 : 41, a, c, et); }, [&](Type *et) { return bigOf(et, true); });
	if (o == "simd_and") return fold(v0, 0, 32, 0, [&](Id a, Id c, Type *et) { return b.op(spv::OpBitwiseAnd, mapType(et), {a, c}); }, [&](Type *et) { return b.cInt(mapType(et), ~0ull); });
	if (o == "simd_or") return fold(v0, 0, 32, 0, [&](Id a, Id c, Type *et) { return b.op(spv::OpBitwiseOr, mapType(et), {a, c}); }, zeroOf);
	if (o == "simd_xor") return fold(v0, 0, 32, 0, [&](Id a, Id c, Type *et) { return b.op(spv::OpBitwiseXor, mapType(et), {a, c}); }, zeroOf);
	if (o == "quad_sum") return fold(v0, 32, 4, 0, add, zeroOf);
	if (o == "quad_product") return fold(v0, 32, 4, 0, mul, oneOf);
	if (o == "simd_ballot" || o == "simd_active_threads_mask") {
		Value *p = o == "simd_ballot" ? v0 : nullptr;
		Id bit = p ? b.op(spv::OpSelect, tU32, {value(p), b.cU32(1), b.cU32(0)}) : b.cU32(1);
		emuBarrier();
		emuStore(bit);
		emuBarrier();
		Id idx = b.op(spv::OpLoad, tU32, {inLocalIndex});
		Id acc = b.cU32(0);
		for (unsigned k = 0; k < 32; k++) {
			Id gidx = b.op(spv::OpIAdd, tU32, {b.op(spv::OpBitwiseAnd, tU32, {idx, b.cU32(~31u)}), b.cU32(k)});
			Id on = b.op(spv::OpLogicalAnd, tBool, {b.op(spv::OpULessThan, tBool, {gidx, tgThreadsThis}),
				b.op(spv::OpINotEqual, tBool, {emuLoad(b.cU32(k)), b.cU32(0)})});
			acc = b.op(spv::OpBitwiseOr, tU32, {acc, b.op(spv::OpSelect, tU32, {on, b.cU32(1u << k), b.cU32(0)})});
		}
		return b.op(spv::OpUConvert, tU64, {acc});
	}
	if (o == "simd_all" || o == "simd_any") {
		bool all = o == "simd_all";
		Id r = fold(v0, 0, 32, 0, [&](Id a, Id c, Type *et) { return b.op(all ? spv::OpLogicalAnd : spv::OpLogicalOr, tBool, {a, c}); },
		            [&](Type *et) { return b.cBool(all); });
		return r;
	}
	if (o == "simd_is_first") return b.op(spv::OpIEqual, tBool, {lane, b.cU32(0)});
	if (o == "simd_broadcast_first") return shuffleTo(v0, b.cU32(0)); // the lane simd_is_first names
	(void)isF;
	throw Unsupported("SIMD-group function " + full + " (emulated)");
}

} // namespace air2spv
