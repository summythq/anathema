// SPDX-License-Identifier: MIT
// insts.cpp: LLVM instructions to SPIR-V, and memory access (spec 03 §2, §3, §5).
#include "internal.h"

#include <llvm/IR/Constants.h>
#include <llvm/IR/GetElementPtrTypeIterator.h>
#include <llvm/IR/Instructions.h>
#include <llvm/IR/IntrinsicInst.h>
#include <llvm/IR/Operator.h>
#include <algorithm>
#include <cmath>
#include "abi.h"

using namespace llvm;

namespace air2spv {

static bool isBoolish(Type *t) { return t->getScalarType()->isIntegerTy(1); }

// integers of a width SPIR-V has no type for (i3, i24...): carried zero-extended in 32 or 64 bits
static bool isOdd(Type *t)
{
	if (!t->getScalarType()->isIntegerTy()) return false;
	unsigned w = t->getScalarSizeInBits();
	return w != 1 && w != 8 && w != 16 && w != 32 && w != 64;
}
static unsigned carrier(unsigned w) { return w <= 8 ? (w == 8 ? 8 : 32) : w <= 16 ? (w == 16 ? 16 : 32) : w <= 32 ? 32 : 64; }

Id Translator::maskOdd(Id v, Type *t)
{
	unsigned w = t->getScalarSizeInBits();
	Id m = b.cInt(b.tInt(carrier(w)), (1ull << w) - 1);
	if (auto *vt = dyn_cast<FixedVectorType>(t))
		m = b.cComposite(mapType(t), std::vector<Id>(vt->getNumElements(), m));
	return b.op(spv::OpBitwiseAnd, mapType(t), {v, m});
}

Id Translator::sextOdd(Id v, Type *t)
{
	unsigned w = t->getScalarSizeInBits(), c = carrier(w);
	Id sh = b.cInt(b.tInt(c), c - w);
	if (auto *vt = dyn_cast<FixedVectorType>(t))
		sh = b.cComposite(mapType(t), std::vector<Id>(vt->getNumElements(), sh));
	return b.op(spv::OpShiftRightArithmetic, mapType(t), {b.op(spv::OpShiftLeftLogical, mapType(t), {v, sh}), sh});
}

// ---- memory ------------------------------------------------------------------------------------------------

Id Translator::wordPtr(unsigned as, Id idx)
{
	// out-of-range indices are clamped (spec 03 §3.3, §5.4: never corrupt other memory or fault)
	if (as == 3) {
		Id last = b.cSpecOp(tU32, spv::OpISub, {tgWords, b.cU32(1)});
		idx = b.op(spv::OpExtInst, tU32, {b.glsl450(), 38 /* UMin */, idx, last});
		return b.op(spv::OpAccessChain, b.tPtr(spv::StorageClassWorkgroup, tU32), {tgVar, idx});
	}
	if (!privVar)
		throw Unsupported("thread memory access with no stack");
	idx = b.op(spv::OpExtInst, tU32, {b.glsl450(), 38, idx, b.cU32(privWords - 1)});
	return b.op(spv::OpAccessChain, b.tPtr(spv::StorageClassFunction, tU32), {privVar, idx});
}

// a scalar or vector of the stored width, from the word array at a byte offset (spec 03 §2.4)
Id Translator::loadWords(Type *t, unsigned as, Id off)
{
	if (auto *vt = dyn_cast<FixedVectorType>(t)) {
		Type *et = vt->getElementType();
		uint64_t es = DL.getTypeStoreSize(et);
		std::vector<uint32_t> parts;
		for (unsigned i = 0; i < vt->getNumElements(); i++)
			parts.push_back(loadWords(et, as, b.op(spv::OpIAdd, tU32, {off, b.cU32((uint32_t)(i * es))})));
		return b.op(spv::OpCompositeConstruct, mapType(t), parts);
	}
	if (auto *st = dyn_cast<StructType>(t)) {
		const StructLayout *sl = DL.getStructLayout(st);
		std::vector<uint32_t> parts;
		for (unsigned i = 0; i < st->getNumElements(); i++)
			parts.push_back(loadWords(st->getElementType(i), as,
			                          b.op(spv::OpIAdd, tU32, {off, b.cU32((uint32_t)sl->getElementOffset(i))})));
		return b.op(spv::OpCompositeConstruct, mapType(t), parts);
	}
	if (auto *at = dyn_cast<ArrayType>(t)) {
		uint64_t es = DL.getTypeAllocSize(at->getElementType());
		std::vector<uint32_t> parts;
		for (uint64_t i = 0; i < at->getNumElements(); i++)
			parts.push_back(loadWords(at->getElementType(), as, b.op(spv::OpIAdd, tU32, {off, b.cU32((uint32_t)(i * es))})));
		return b.op(spv::OpCompositeConstruct, mapType(t), parts);
	}
	unsigned bits = (unsigned)DL.getTypeStoreSizeInBits(t);
	Id idx = b.op(spv::OpShiftRightLogical, tU32, {off, b.cU32(2)});
	Id w = b.op(spv::OpLoad, tU32, {wordPtr(as, idx)});
	Id raw; // the value's bits as an integer of its store width
	if (bits == 32)
		raw = w;
	else if (bits == 64) {
		Id hi = b.op(spv::OpLoad, tU32, {wordPtr(as, b.op(spv::OpIAdd, tU32, {idx, b.cU32(1)}))});
		raw = b.op(spv::OpBitcast, tU64, {b.op(spv::OpCompositeConstruct, b.tVec(tU32, 2), {w, hi})});
	} else if (bits == 8 || bits == 16) {
		Id sh = b.op(spv::OpShiftLeftLogical, tU32, {b.op(spv::OpBitwiseAnd, tU32, {off, b.cU32(3)}), b.cU32(3)});
		Id part = b.op(spv::OpShiftRightLogical, tU32, {w, sh});
		raw = b.op(spv::OpUConvert, b.tInt(bits), {part});
	} else
		throw Unsupported("memory access of " + typeName(t));
	if (t->isIntegerTy(1))
		return b.op(spv::OpINotEqual, tBool, {raw, b.cInt(b.tInt(8), 0)});
	Id ty = mapType(t);
	return ty == b.tInt(bits) ? raw : b.op(spv::OpBitcast, ty, {raw});
}

void Translator::storeWords(Type *t, unsigned as, Id off, Id v)
{
	if (auto *vt = dyn_cast<FixedVectorType>(t)) {
		Type *et = vt->getElementType();
		uint64_t es = DL.getTypeStoreSize(et);
		for (unsigned i = 0; i < vt->getNumElements(); i++)
			storeWords(et, as, b.op(spv::OpIAdd, tU32, {off, b.cU32((uint32_t)(i * es))}),
			           b.op(spv::OpCompositeExtract, mapType(et), {v, i}));
		return;
	}
	if (auto *st = dyn_cast<StructType>(t)) {
		const StructLayout *sl = DL.getStructLayout(st);
		for (unsigned i = 0; i < st->getNumElements(); i++)
			storeWords(st->getElementType(i), as, b.op(spv::OpIAdd, tU32, {off, b.cU32((uint32_t)sl->getElementOffset(i))}),
			           b.op(spv::OpCompositeExtract, mapType(st->getElementType(i)), {v, i}));
		return;
	}
	if (auto *at = dyn_cast<ArrayType>(t)) {
		uint64_t es = DL.getTypeAllocSize(at->getElementType());
		for (uint64_t i = 0; i < at->getNumElements(); i++)
			storeWords(at->getElementType(), as, b.op(spv::OpIAdd, tU32, {off, b.cU32((uint32_t)(i * es))}),
			           b.op(spv::OpCompositeExtract, mapType(at->getElementType()), {v, (uint32_t)i}));
		return;
	}
	unsigned bits = (unsigned)DL.getTypeStoreSizeInBits(t);
	Id raw = v;
	if (t->isIntegerTy(1))
		raw = b.op(spv::OpSelect, b.tInt(8), {v, b.cInt(b.tInt(8), 1), b.cInt(b.tInt(8), 0)});
	else if (mapType(t) != b.tInt(bits))
		raw = b.op(spv::OpBitcast, b.tInt(bits), {v});
	Id idx = b.op(spv::OpShiftRightLogical, tU32, {off, b.cU32(2)});
	if (bits == 32) {
		b.opNoResult(spv::OpStore, {wordPtr(as, idx), raw});
	} else if (bits == 64) {
		Id pair = b.op(spv::OpBitcast, b.tVec(tU32, 2), {raw});
		b.opNoResult(spv::OpStore, {wordPtr(as, idx), b.op(spv::OpCompositeExtract, tU32, {pair, 0})});
		b.opNoResult(spv::OpStore, {wordPtr(as, b.op(spv::OpIAdd, tU32, {idx, b.cU32(1)})), b.op(spv::OpCompositeExtract, tU32, {pair, 1})});
	} else if (bits == 8 || bits == 16) {
		Id sh = b.op(spv::OpShiftLeftLogical, tU32, {b.op(spv::OpBitwiseAnd, tU32, {off, b.cU32(3)}), b.cU32(3)});
		Id mask = b.op(spv::OpShiftLeftLogical, tU32, {b.cU32(bits == 8 ? 0xffu : 0xffffu), sh});
		Id bitsv = b.op(spv::OpShiftLeftLogical, tU32, {b.op(spv::OpUConvert, tU32, {raw}), sh});
		Id p = wordPtr(as, idx);
		if (as == 3) {
			// other threads may write the neighbouring bytes: two relaxed atomics (spec 03 §2.5)
			Id scope = b.cU32(spv::ScopeWorkgroup), sem = b.cU32(0);
			b.op(spv::OpAtomicAnd, tU32, {p, scope, sem, b.op(spv::OpNot, tU32, {mask})});
			b.op(spv::OpAtomicOr, tU32, {p, scope, sem, bitsv});
		} else {
			Id w = b.op(spv::OpLoad, tU32, {p});
			w = b.op(spv::OpBitwiseOr, tU32, {b.op(spv::OpBitwiseAnd, tU32, {w, b.op(spv::OpNot, tU32, {mask})}), bitsv});
			b.opNoResult(spv::OpStore, {p, w});
		}
	} else
		throw Unsupported("memory access of " + typeName(t));
}

// the bound buffer argument a pointer comes from, through GEPs, casts, selects and phis that all agree
int Translator::slotOf(const Value *p)
{
	auto it = slotCache.find(p);
	if (it != slotCache.end())
		return it->second;
	slotCache[p] = -2; // in progress (phi cycles)
	int r = -1;
	if (auto *a = dyn_cast<Argument>(p)) {
		const ArgRole &role = roles[a->getArgNo()];
		if ((role.role == "air.buffer" || role.role == "air.indirect_buffer") && role.has("air.location_index")) {
			auto *c = dyn_cast<ConstantAsMetadata>(role.keys.at("air.location_index")[0]);
			uint32_t slot = c ? (uint32_t)cast<ConstantInt>(c->getValue())->getZExtValue() : ~0u;
			if (slotBaseLen.count(slot))
				r = (int)slot;
		}
	} else if (auto *g = dyn_cast<GEPOperator>(p))
		r = slotOf(g->getPointerOperand());
	else if (auto *c = dyn_cast<CastInst>(p)) {
		if (c->getOpcode() == Instruction::BitCast || c->getOpcode() == Instruction::AddrSpaceCast)
			r = slotOf(c->getOperand(0));
	} else if (auto *ce = dyn_cast<ConstantExpr>(p)) {
		if (ce->getOpcode() == Instruction::BitCast || ce->getOpcode() == Instruction::AddrSpaceCast)
			r = slotOf(ce->getOperand(0));
	} else if (auto *sl = dyn_cast<SelectInst>(p)) {
		int x = slotOf(sl->getTrueValue()), y = slotOf(sl->getFalseValue());
		r = x == y || y == -2 ? x : x == -2 ? y : -1;
	} else if (auto *phi = dyn_cast<PHINode>(p)) {
		r = -2;
		for (Value *in : phi->incoming_values()) {
			int x = slotOf(in);
			if (x == -2) continue;
			if (r == -2) r = x;
			else if (r != x) { r = -1; break; }
		}
		if (r == -2) r = -1;
	}
	slotCache[p] = r;
	return r;
}

// whether `size` bytes at addr lie inside the buffer the access comes from (0: unchecked). Wrap-free:
// len >= size && off <= len - size (03 §3.8)
Id Translator::inRange(Id addr, uint64_t size)
{
	if (curSlot < 0 || !slotBaseLen.count((uint32_t)curSlot))
		return 0;
	auto bl = slotBaseLen.at((uint32_t)curSlot);
	Id off = b.op(spv::OpISub, tU64, {addr, bl.first});
	Id fits = b.op(spv::OpUGreaterThanEqual, tBool, {bl.second, b.cU64(size)});
	Id inside = b.op(spv::OpULessThanEqual, tBool, {off, b.op(spv::OpISub, tU64, {bl.second, b.cU64(size)})});
	return b.op(spv::OpLogicalAnd, tBool, {fits, inside});
}

// atomics: an address that is safe to access `size` bytes at: itself when inside its buffer, else the argument
// block's zero (loads) or sink (stores) area
Id Translator::checked(Id addr, uint64_t size, bool isStore)
{
	if (curSlot < 0 || !slotBaseLen.count((uint32_t)curSlot) || size > 64)
		return addr;
	auto bl = slotBaseLen.at((uint32_t)curSlot);
	Id off = b.op(spv::OpISub, tU64, {addr, bl.first});
	Id fits = b.op(spv::OpUGreaterThanEqual, tBool, {bl.second, b.cU64(size)});
	Id inside = b.op(spv::OpULessThanEqual, tBool, {off, b.op(spv::OpISub, tU64, {bl.second, b.cU64(size)})});
	Id ok = b.op(spv::OpLogicalAnd, tBool, {fits, inside});
	Id safe = b.op(spv::OpIAdd, tU64, {argsAddr, b.cU64(isStore ? ANA_ARGS_OFF_SINK : ANA_ARGS_OFF_ZEROS)});
	return b.op(spv::OpSelect, tU64, {ok, addr, safe});
}

// SPIR-V wants a PhysicalStorageBuffer access aligned to its largest scalar; AIR may promise less (mlx copies a complex
// float, two aligned floats, as one i64). Such a vector goes element by element, a scalar as two integers of half its width
Type *Translator::halves(Type *t, uint64_t align)
{
	uint64_t bytes = DL.getTypeStoreSize(t->getScalarType());
	if (align >= bytes || !isPowerOf2_64(bytes))
		return nullptr;
	if (auto *vt = dyn_cast<FixedVectorType>(t))
		return ArrayType::get(vt->getElementType(), vt->getNumElements());
	return ArrayType::get(IntegerType::get(t->getContext(), (unsigned)bytes * 4), 2);
}

// AIR's alignment as an Aligned operand: LLVM says 2^32 for a null pointer, which does not fit
static uint32_t alignedOperand(uint64_t align)
{
	return (uint32_t)std::clamp<uint64_t>(align, 1, 1u << 16);
}

// device/constant memory: typed PhysicalStorageBuffer access at the address; aggregates are split
Id Translator::load(Type *t, unsigned as, Id addr, uint64_t align)
{
	if (!wide(as))
		return loadWords(t, as, addr);
	if (auto *st = dyn_cast<StructType>(t)) {
		const StructLayout *sl = DL.getStructLayout(st);
		std::vector<uint32_t> parts;
		for (unsigned i = 0; i < st->getNumElements(); i++) {
			uint64_t o = sl->getElementOffset(i);
			parts.push_back(load(st->getElementType(i), as, b.op(spv::OpIAdd, tU64, {addr, b.cU64(o)}),
			                     MinAlign(align, o)));
		}
		return b.op(spv::OpCompositeConstruct, mapType(t), parts);
	}
	if (auto *at = dyn_cast<ArrayType>(t)) {
		uint64_t es = DL.getTypeAllocSize(at->getElementType());
		std::vector<uint32_t> parts;
		for (uint64_t i = 0; i < at->getNumElements(); i++)
			parts.push_back(load(at->getElementType(), as, b.op(spv::OpIAdd, tU64, {addr, b.cU64(i * es)}), MinAlign(align, i * es)));
		return b.op(spv::OpCompositeConstruct, mapType(t), parts);
	}
	if (isBoolish(t)) {
		// bool is one byte in memory (spec 03 §2.7)
		Type *bt = t->isVectorTy() ? (Type *)FixedVectorType::get(Type::getInt8Ty(t->getContext()), cast<FixedVectorType>(t)->getNumElements())
		                           : Type::getInt8Ty(t->getContext());
		Id v = load(bt, as, addr, align);
		return b.op(spv::OpINotEqual, mapType(t), {v, b.cNull(mapType(bt))});
	}
	if (auto *parts = cast_or_null<ArrayType>(halves(t, align))) {
		Type *et = parts->getElementType();
		uint64_t step = DL.getTypeStoreSize(et);
		std::vector<uint32_t> p;
		for (uint64_t i = 0; i < parts->getNumElements(); i++)
			p.push_back(load(et, as, b.op(spv::OpIAdd, tU64, {addr, b.cU64(i * step)}), MinAlign(align, i * step)));
		if (t->isVectorTy())
			return b.op(spv::OpCompositeConstruct, mapType(t), p);
		return b.op(spv::OpBitcast, mapType(t), {b.op(spv::OpCompositeConstruct, b.tVec(mapType(et), 2), p)});
	}
	unsigned es = (unsigned)DL.getTypeStoreSizeInBits(t->getScalarType());
	if (es == 8) b.capability(spv::CapabilityStorageBuffer8BitAccess);
	if (es == 16) b.capability(spv::CapabilityStorageBuffer16BitAccess);
	Id ty = mapType(t);
	Id ok = inRange(addr, DL.getTypeStoreSize(t));
	auto doLoad = [&] {
		Id p = b.op(spv::OpConvertUToPtr, b.tPtr(spv::StorageClassPhysicalStorageBuffer, ty), {addr});
		return b.op(spv::OpLoad, ty, {p, spv::MemoryAccessAlignedMask, alignedOperand(align)});
	};
	if (!ok)
		return doLoad();
	// a branch, not a select on the address: a selected address kept lavapipe from vectorizing the access (9x
	// slower vector add); out of range reads 0
	Id doIt = b.newId(), after = b.newId(), before = curLabel;
	b.opNoResult(spv::OpSelectionMerge, {after, spv::SelectionControlMaskNone});
	b.opNoResult(spv::OpBranchConditional, {ok, doIt, after});
	b.label(doIt);
	curLabel = doIt;
	Id v = doLoad();
	b.opNoResult(spv::OpBranch, {after});
	b.label(after);
	curLabel = after;
	return b.op(spv::OpPhi, ty, {v, doIt, b.cNull(ty), before});
}

void Translator::store(Type *t, unsigned as, Id addr, Id v, uint64_t align)
{
	if (as == 2)
		throw Unsupported("a store to constant memory");
	if (!wide(as)) {
		storeWords(t, as, addr, v);
		return;
	}
	if (auto *st = dyn_cast<StructType>(t)) {
		const StructLayout *sl = DL.getStructLayout(st);
		for (unsigned i = 0; i < st->getNumElements(); i++) {
			uint64_t o = sl->getElementOffset(i);
			store(st->getElementType(i), as, b.op(spv::OpIAdd, tU64, {addr, b.cU64(o)}),
			      b.op(spv::OpCompositeExtract, mapType(st->getElementType(i)), {v, i}), MinAlign(align, o));
		}
		return;
	}
	if (auto *at = dyn_cast<ArrayType>(t)) {
		uint64_t es = DL.getTypeAllocSize(at->getElementType());
		for (uint64_t i = 0; i < at->getNumElements(); i++)
			store(at->getElementType(), as, b.op(spv::OpIAdd, tU64, {addr, b.cU64(i * es)}),
			      b.op(spv::OpCompositeExtract, mapType(at->getElementType()), {v, (uint32_t)i}), MinAlign(align, i * es));
		return;
	}
	if (isBoolish(t)) {
		Type *bt = t->isVectorTy() ? (Type *)FixedVectorType::get(Type::getInt8Ty(t->getContext()), cast<FixedVectorType>(t)->getNumElements())
		                           : Type::getInt8Ty(t->getContext());
		Id one = b.cInt(b.tInt(8), 1), zero = b.cInt(b.tInt(8), 0);
		if (t->isVectorTy()) {
			unsigned n = cast<FixedVectorType>(t)->getNumElements();
			one = b.cComposite(mapType(bt), std::vector<Id>(n, one));
			zero = b.cNull(mapType(bt));
		}
		store(bt, as, addr, b.op(spv::OpSelect, mapType(bt), {v, one, zero}), align);
		return;
	}
	if (auto *parts = cast_or_null<ArrayType>(halves(t, align))) {
		Type *et = parts->getElementType();
		uint64_t step = DL.getTypeStoreSize(et);
		Id from = t->isVectorTy() ? v : b.op(spv::OpBitcast, b.tVec(mapType(et), 2), {v});
		for (uint64_t i = 0; i < parts->getNumElements(); i++)
			store(et, as, b.op(spv::OpIAdd, tU64, {addr, b.cU64(i * step)}),
			      b.op(spv::OpCompositeExtract, mapType(et), {from, (uint32_t)i}), MinAlign(align, i * step));
		return;
	}
	unsigned es = (unsigned)DL.getTypeStoreSizeInBits(t->getScalarType());
	if (es == 8) b.capability(spv::CapabilityStorageBuffer8BitAccess);
	if (es == 16) b.capability(spv::CapabilityStorageBuffer16BitAccess);
	Id ty = mapType(t);
	Id ok = inRange(addr, DL.getTypeStoreSize(t));
	Id doIt = 0, after = 0;
	if (ok) { // out of range: dropped
		doIt = b.newId();
		after = b.newId();
		b.opNoResult(spv::OpSelectionMerge, {after, spv::SelectionControlMaskNone});
		b.opNoResult(spv::OpBranchConditional, {ok, doIt, after});
		b.label(doIt);
		curLabel = doIt;
	}
	Id p = b.op(spv::OpConvertUToPtr, b.tPtr(spv::StorageClassPhysicalStorageBuffer, ty), {addr});
	b.opNoResult(spv::OpStore, {p, v, spv::MemoryAccessAlignedMask, alignedOperand(align)});
	if (ok) {
		b.opNoResult(spv::OpBranch, {after});
		b.label(after);
		curLabel = after;
	}
}

// ---- address arithmetic ------------------------------------------------------------------------------------

Id Translator::gep(GEPOperator *g)
{
	unsigned as = g->getPointerAddressSpace();
	bool w = wide(as);
	Id it = w ? tU64 : tU32;
	Id addr = value(g->getPointerOperand());
	if (g->getType()->isVectorTy())
		throw Unsupported("vector GEP");
	uint64_t constOff = 0;
	for (gep_type_iterator gi = gep_type_begin(g), ge = gep_type_end(g); gi != ge; ++gi) {
		Value *idx = gi.getOperand();
		if (StructType *st = gi.getStructTypeOrNull()) {
			unsigned fi = (unsigned)cast<ConstantInt>(idx)->getZExtValue();
			constOff += DL.getStructLayout(st)->getElementOffset(fi);
			continue;
		}
		uint64_t es = gi.getSequentialElementStride(DL);
		if (auto *ci = dyn_cast<ConstantInt>(idx)) {
			constOff += (uint64_t)ci->getSExtValue() * es;
			continue;
		}
		Type *itTy = idx->getType();
		Id iv = value(idx);
		unsigned iw = itTy->getIntegerBitWidth();
		unsigned pw = w ? 64 : 32;
		if (iw < pw)
			iv = b.op(spv::OpSConvert, it, {iv});
		else if (iw > pw)
			iv = b.op(spv::OpUConvert, it, {iv});
		else if (b.tInt(iw) != it)
			iv = b.op(spv::OpBitcast, it, {iv});
		Id scaled = es == 1 ? iv : b.op(spv::OpIMul, it, {iv, b.cInt(it, es)});
		addr = b.op(spv::OpIAdd, it, {addr, scaled});
	}
	if (constOff)
		addr = b.op(spv::OpIAdd, it, {addr, b.cInt(it, constOff)});
	return addr;
}

// ---- conversions -------------------------------------------------------------------------------------------

Id Translator::boolToInt(Id v, Type *t)
{
	Id ty = mapType(t);
	Id one = b.cInt(mapType(t->getScalarType()), 1), zero = b.cInt(mapType(t->getScalarType()), 0);
	if (auto *vt = dyn_cast<FixedVectorType>(t)) {
		one = b.cComposite(ty, std::vector<Id>(vt->getNumElements(), one));
		zero = b.cNull(ty);
	}
	return b.op(spv::OpSelect, ty, {v, one, zero});
}

Id Translator::convertInt(Id v, Type *from, Type *to, bool sign)
{
	if (isBoolish(from))
		return boolToInt(v, to); // zext of i1; sext of i1 is handled by the caller
	if (isBoolish(to)) {
		Id one = b.cInt(mapType(from->getScalarType()), 1);
		Id zero = b.cInt(mapType(from->getScalarType()), 0);
		if (auto *vt = dyn_cast<FixedVectorType>(from)) {
			one = b.cComposite(mapType(from), std::vector<Id>(vt->getNumElements(), one));
			zero = b.cNull(mapType(from));
		}
		return b.op(spv::OpINotEqual, mapType(to), {b.op(spv::OpBitwiseAnd, mapType(from), {v, one}), zero});
	}
	if (sign && isOdd(from))
		v = sextOdd(v, from);
	unsigned fw = b.scalarWidth(mapType(from->getScalarType())), tw = b.scalarWidth(mapType(to->getScalarType()));
	if (fw != tw)
		v = b.op(sign ? spv::OpSConvert : spv::OpUConvert, mapType(to), {v});
	if (isOdd(to) && to->getScalarSizeInBits() < from->getScalarSizeInBits())
		v = maskOdd(v, to);
	return v;
}

Id Translator::castInst(CastInst *c, Id src)
{
	Type *from = c->getSrcTy(), *to = c->getDestTy();
	Id ty = mapType(to);
	switch (c->getOpcode()) {
	case Instruction::Trunc:
	case Instruction::ZExt:
		return convertInt(src, from, to, false);
	case Instruction::SExt:
		if (isBoolish(from)) {
			Id one = b.cInt(mapType(to->getScalarType()), ~0ull), zero = b.cInt(mapType(to->getScalarType()), 0);
			if (auto *vt = dyn_cast<FixedVectorType>(to)) {
				one = b.cComposite(ty, std::vector<Id>(vt->getNumElements(), one));
				zero = b.cNull(ty);
			}
			return b.op(spv::OpSelect, ty, {src, one, zero});
		}
		return convertInt(src, from, to, true);
	case Instruction::FPTrunc:
	case Instruction::FPExt:
		return b.op(spv::OpFConvert, ty, {src});
	case Instruction::FPToUI:
	case Instruction::FPToSI: {
		// Metal float->int conversion saturates and NaN gives 0 (spec 02 §9.1, MSL §2.23)
		bool s = c->getOpcode() == Instruction::FPToSI;
		unsigned w = to->getScalarSizeInBits();
		Id ft = mapType(from);
		double lo = s ? -std::ldexp(1.0, w - 1) : 0.0, hi = s ? std::ldexp(1.0, w - 1) : std::ldexp(1.0, w);
		auto fc = [&](double d) {
			Type *st = from->getScalarType();
			APFloat af(d);
			bool lost;
			af.convert(st->getFltSemantics(), APFloat::rmTowardZero, &lost);
			Id sc = b.cFloatBits(mapType(st), af.bitcastToAPInt().getZExtValue());
			if (auto *vt = dyn_cast<FixedVectorType>(from))
				return b.cComposite(ft, std::vector<Id>(vt->getNumElements(), sc));
			return sc;
		};
		// clamp to [lo, largest representable below hi]; values at or past hi saturate below
		Id cl = b.op(spv::OpExtInst, ft, {b.glsl450(), 40 /* NMax */, src, fc(lo)});
		Id r = b.op(s ? spv::OpConvertFToS : spv::OpConvertFToU, ty, {b.op(spv::OpExtInst, ft, {b.glsl450(), 37 /* FMin */, cl, fc(hi * 0.9999999)})});
		Id big = b.op(spv::OpFOrdGreaterThanEqual, mapType(CmpInst::makeCmpResultType(from)), {src, fc(hi)});
		uint64_t maxv = s ? (1ull << (w - 1)) - 1 : (w == 64 ? ~0ull : (1ull << w) - 1);
		Id mx = b.cInt(mapType(to->getScalarType()), maxv);
		if (auto *vt = dyn_cast<FixedVectorType>(to))
			mx = b.cComposite(ty, std::vector<Id>(vt->getNumElements(), mx));
		r = b.op(spv::OpSelect, ty, {big, mx, r});
		// NaN -> 0
		return b.op(spv::OpSelect, ty, {b.op(spv::OpIsNan, mapType(CmpInst::makeCmpResultType(from)), {src}), b.cNull(ty), r});
	}
	case Instruction::UIToFP:
	case Instruction::SIToFP: {
		bool sg = c->getOpcode() == Instruction::SIToFP;
		if (sg && isOdd(from))
			src = sextOdd(src, from);
		if (isBoolish(from)) {
			Type *i32 = Type::getInt32Ty(c->getContext());
			if (auto *vt = dyn_cast<FixedVectorType>(from))
				i32 = FixedVectorType::get(i32, vt->getNumElements());
			Id iv = boolToInt(src, i32);
			if (sg) // i1 true is -1 as a signed value
				iv = b.op(spv::OpSNegate, mapType(i32), {iv});
			src = iv;
		}
		return b.op(sg ? spv::OpConvertSToF : spv::OpConvertUToF, ty, {src});
	}
	case Instruction::BitCast:
		if (from == to)
			return src;
		if (from->isPointerTy() && to->isPointerTy())
			return src;
		return b.op(spv::OpBitcast, ty, {src});
	case Instruction::PtrToInt:
	case Instruction::IntToPtr: {
		unsigned fw = from->isPointerTy() ? (wide(from->getPointerAddressSpace()) ? 64 : 32) : from->getIntegerBitWidth();
		unsigned tw = to->isPointerTy() ? (wide(to->getPointerAddressSpace()) ? 64 : 32) : to->getIntegerBitWidth();
		if (fw == tw)
			return src;
		return b.op(spv::OpUConvert, ty, {src});
	}
	case Instruction::AddrSpaceCast:
		if (wide(from->getPointerAddressSpace()) == wide(to->getPointerAddressSpace()))
			return src;
		throw Unsupported("address space cast " + std::to_string(from->getPointerAddressSpace()) + " -> " +
		                  std::to_string(to->getPointerAddressSpace()));
	default:
		throw Unsupported(std::string("cast ") + c->getOpcodeName());
	}
}

// ---- instructions --------------------------------------------------------------------------------------------

static spv::Op icmpOp(CmpInst::Predicate p)
{
	switch (p) {
	case CmpInst::ICMP_EQ: return spv::OpIEqual;
	case CmpInst::ICMP_NE: return spv::OpINotEqual;
	case CmpInst::ICMP_UGT: return spv::OpUGreaterThan;
	case CmpInst::ICMP_UGE: return spv::OpUGreaterThanEqual;
	case CmpInst::ICMP_ULT: return spv::OpULessThan;
	case CmpInst::ICMP_ULE: return spv::OpULessThanEqual;
	case CmpInst::ICMP_SGT: return spv::OpSGreaterThan;
	case CmpInst::ICMP_SGE: return spv::OpSGreaterThanEqual;
	case CmpInst::ICMP_SLT: return spv::OpSLessThan;
	case CmpInst::ICMP_SLE: return spv::OpSLessThanEqual;
	default: throw Unsupported("icmp predicate");
	}
}

static spv::Op fcmpOp(CmpInst::Predicate p)
{
	switch (p) {
	case CmpInst::FCMP_OEQ: return spv::OpFOrdEqual;
	case CmpInst::FCMP_ONE: return spv::OpFOrdNotEqual;
	case CmpInst::FCMP_OGT: return spv::OpFOrdGreaterThan;
	case CmpInst::FCMP_OGE: return spv::OpFOrdGreaterThanEqual;
	case CmpInst::FCMP_OLT: return spv::OpFOrdLessThan;
	case CmpInst::FCMP_OLE: return spv::OpFOrdLessThanEqual;
	case CmpInst::FCMP_UEQ: return spv::OpFUnordEqual;
	case CmpInst::FCMP_UNE: return spv::OpFUnordNotEqual;
	case CmpInst::FCMP_UGT: return spv::OpFUnordGreaterThan;
	case CmpInst::FCMP_UGE: return spv::OpFUnordGreaterThanEqual;
	case CmpInst::FCMP_ULT: return spv::OpFUnordLessThan;
	case CmpInst::FCMP_ULE: return spv::OpFUnordLessThanEqual;
	default: return spv::OpNop;
	}
}

Id Translator::fop(spv::Op o, Id type, std::vector<uint32_t> ops)
{
	Id r = b.op(o, type, ops);
	if (precise)
		b.decorate(r, spv::DecorationNoContraction);
	return r;
}

Id Translator::binaryInt(unsigned opc, Type *t, Id x, Id y)
{
	Id ty = mapType(t);
		switch (opc) {
	case Instruction::Add: return b.op(spv::OpIAdd, ty, {x, y});
	case Instruction::Sub: return b.op(spv::OpISub, ty, {x, y});
	case Instruction::Mul: return b.op(spv::OpIMul, ty, {x, y});
	case Instruction::Shl: return b.op(spv::OpShiftLeftLogical, ty, {x, y});
	case Instruction::LShr: return b.op(spv::OpShiftRightLogical, ty, {x, y});
	case Instruction::AShr: return b.op(spv::OpShiftRightArithmetic, ty, {x, y});
	case Instruction::And: return b.op(spv::OpBitwiseAnd, ty, {x, y});
	case Instruction::Or: return b.op(spv::OpBitwiseOr, ty, {x, y});
	case Instruction::Xor: return b.op(spv::OpBitwiseXor, ty, {x, y});
	default: break;
	}
	// division: a zero divisor (and INT_MIN / -1) would trap on a CPU device (lavapipe runs in the client
	// process); Metal leaves the result undefined, so divide by 1 instead (spec 07 R6)
	Type *st = t->getScalarType();
	Id zero = b.cNull(ty), one = b.cInt(mapType(st), 1);
	if (auto *vt = dyn_cast<FixedVectorType>(t))
		one = b.cComposite(ty, std::vector<Id>(vt->getNumElements(), one));
	Id bt = mapType(CmpInst::makeCmpResultType(t));
	Id bad = b.op(spv::OpIEqual, bt, {y, zero});
	bool sdiv = opc == Instruction::SDiv || opc == Instruction::SRem;
	if (sdiv) {
		Id m1 = b.cInt(mapType(st), ~0ull);
		if (auto *vt = dyn_cast<FixedVectorType>(t))
			m1 = b.cComposite(ty, std::vector<Id>(vt->getNumElements(), m1));
		bad = b.op(spv::OpLogicalOr, bt, {bad, b.op(spv::OpIEqual, bt, {y, m1})});
	}
	Id ys = b.op(spv::OpSelect, ty, {bad, one, y});
	switch (opc) {
	case Instruction::UDiv: return b.op(spv::OpUDiv, ty, {x, ys});
	case Instruction::URem: return b.op(spv::OpUMod, ty, {x, ys});
	case Instruction::SDiv: {
		// x / -1 = -x (wrapping); x / 0 left as x / 1
		Id q = b.op(spv::OpSDiv, ty, {x, ys});
		Id m1 = b.cInt(mapType(st), ~0ull);
		if (auto *vt = dyn_cast<FixedVectorType>(t))
			m1 = b.cComposite(ty, std::vector<Id>(vt->getNumElements(), m1));
		Id isM1 = b.op(spv::OpIEqual, bt, {y, m1});
		return b.op(spv::OpSelect, ty, {isM1, b.op(spv::OpSNegate, ty, {x}), q});
	}
	default: { // SRem: sign of the dividend (C, LLVM); x % -1 = 0
		// as x - (x / y) * y: OpSRem gave the divisor's sign on NVIDIA (03-T1-17, -7 % 2)
		Id r = b.op(spv::OpISub, ty, {x, b.op(spv::OpIMul, ty, {b.op(spv::OpSDiv, ty, {x, ys}), ys})});
		Id m1 = b.cInt(mapType(st), ~0ull);
		if (auto *vt = dyn_cast<FixedVectorType>(t))
			m1 = b.cComposite(ty, std::vector<Id>(vt->getNumElements(), m1));
		return b.op(spv::OpSelect, ty, {b.op(spv::OpIEqual, bt, {y, m1}), zero, r});
	}
	}
	
}

Id Translator::instruction(Instruction *in)
{
	Type *t = in->getType();
	switch (in->getOpcode()) {
	case Instruction::Add: case Instruction::Sub: case Instruction::Mul:
	case Instruction::Shl: case Instruction::LShr: case Instruction::AShr:
	case Instruction::And: case Instruction::Or: case Instruction::Xor:
	case Instruction::UDiv: case Instruction::SDiv: case Instruction::URem: case Instruction::SRem: {
		Id x = value(in->getOperand(0)), y = value(in->getOperand(1)), ty = mapType(t);
		if (isOdd(t)) {
			unsigned opc = in->getOpcode();
			bool sgnOp = opc == Instruction::SDiv || opc == Instruction::SRem || opc == Instruction::AShr;
			if (sgnOp) {
				x = sextOdd(x, t);
				if (opc != Instruction::AShr) y = sextOdd(y, t);
			}
			// computed in the carrier width, then cut back to the odd width
			Id r = binaryInt(opc, t, x, y);
			return maskOdd(r, t);
		}
		if (isBoolish(t)) {
			switch (in->getOpcode()) {
			case Instruction::And: case Instruction::Mul: return b.op(spv::OpLogicalAnd, ty, {x, y});
			case Instruction::Or: return b.op(spv::OpLogicalOr, ty, {x, y});
			case Instruction::Xor: case Instruction::Add: case Instruction::Sub: return b.op(spv::OpLogicalNotEqual, ty, {x, y});
			default: throw Unsupported(std::string("i1 ") + in->getOpcodeName());
			}
		}
		return binaryInt(in->getOpcode(), t, x, y);
	}
	case Instruction::FAdd: return fop(spv::OpFAdd, mapType(t), {value(in->getOperand(0)), value(in->getOperand(1))});
	case Instruction::FSub: return fop(spv::OpFSub, mapType(t), {value(in->getOperand(0)), value(in->getOperand(1))});
	case Instruction::FMul: return fop(spv::OpFMul, mapType(t), {value(in->getOperand(0)), value(in->getOperand(1))});
	case Instruction::FDiv: {
		Id x = value(in->getOperand(0)), y = value(in->getOperand(1)), ty = mapType(t);
		if (!precise || !t->getScalarType()->isFloatTy())
			return fop(spv::OpFDiv, ty, {x, y});
		// correctly rounded for every divisor: a GPU's division may go through a reciprocal that underflows for
		// |y| > 2^126 (seen on NVIDIA: 1e30 / 2^127 gave 0); scale both by 1/4 there (03 §9.2, 03-T1-18)
		Type *st = t->getScalarType();
		auto fc = [&](float v) {
			Id c = b.cFloatBits(mapType(st), APFloat(v).bitcastToAPInt().getZExtValue());
			if (auto *vt = dyn_cast<FixedVectorType>(t)) return b.cComposite(ty, std::vector<Id>(vt->getNumElements(), c));
			return c;
		};
		Id big = b.op(spv::OpFOrdGreaterThan, mapType(CmpInst::makeCmpResultType(t)),
		              {b.op(spv::OpExtInst, ty, {b.glsl450(), 4 /* FAbs */, y}), fc(8.5070592e37f /* 2^126 */)});
		Id xs = fop(spv::OpFMul, ty, {x, fc(0.25f)}), ys = fop(spv::OpFMul, ty, {y, fc(0.25f)});
		Id q = fop(spv::OpFDiv, ty, {b.op(spv::OpSelect, ty, {big, xs, x}), b.op(spv::OpSelect, ty, {big, ys, y})});
		// 0/0 is NaN (03-T1-22); lavapipe folded it to 0
		Id bt = mapType(CmpInst::makeCmpResultType(t));
		Id zz = b.op(spv::OpLogicalAnd, bt, {b.op(spv::OpFOrdEqual, bt, {x, fc(0.0f)}), b.op(spv::OpFOrdEqual, bt, {y, fc(0.0f)})});
		return b.op(spv::OpSelect, ty, {zz, fc(__builtin_nanf("")), q});
	}
	case Instruction::FRem: return b.op(spv::OpFRem, mapType(t), {value(in->getOperand(0)), value(in->getOperand(1))});
	case Instruction::FNeg: return b.op(spv::OpFNegate, mapType(t), {value(in->getOperand(0))});
	case Instruction::ICmp: {
		auto *c = cast<ICmpInst>(in);
		Type *ot = c->getOperand(0)->getType();
		Id x = value(c->getOperand(0)), y = value(c->getOperand(1));
		if (isBoolish(ot)) {
			if (c->getPredicate() == CmpInst::ICMP_EQ) return b.op(spv::OpLogicalEqual, mapType(t), {x, y});
			if (c->getPredicate() == CmpInst::ICMP_NE) return b.op(spv::OpLogicalNotEqual, mapType(t), {x, y});
			Type *i32 = Type::getInt32Ty(in->getContext());
			if (auto *vt = dyn_cast<FixedVectorType>(ot))
				i32 = FixedVectorType::get(i32, vt->getNumElements());
			x = boolToInt(x, i32);
			y = boolToInt(y, i32);
			// i1 as signed is 0 / -1
			if (c->isSigned())
				std::swap(x, y);
			CmpInst::Predicate p = c->isSigned() ? ICmpInst::getUnsignedPredicate(c->getPredicate()) : c->getPredicate();
			return b.op(icmpOp(p), mapType(t), {x, y});
		}
		if (isOdd(ot) && c->isSigned()) {
			x = sextOdd(x, ot);
			y = sextOdd(y, ot);
		}
		return b.op(icmpOp(c->getPredicate()), mapType(t), {x, y});
	}
	case Instruction::FCmp: {
		auto *c = cast<FCmpInst>(in);
		Id x = value(c->getOperand(0)), y = value(c->getOperand(1)), ty = mapType(t);
		switch (c->getPredicate()) {
		case CmpInst::FCMP_TRUE: return t->isVectorTy() ? b.cComposite(ty, std::vector<Id>(cast<FixedVectorType>(t)->getNumElements(), b.cBool(true))) : b.cBool(true);
		case CmpInst::FCMP_FALSE: return b.cNull(ty);
		case CmpInst::FCMP_ORD:
			return b.op(spv::OpLogicalNot, ty, {b.op(spv::OpLogicalOr, ty, {b.op(spv::OpIsNan, ty, {x}), b.op(spv::OpIsNan, ty, {y})})});
		case CmpInst::FCMP_UNO:
			return b.op(spv::OpLogicalOr, ty, {b.op(spv::OpIsNan, ty, {x}), b.op(spv::OpIsNan, ty, {y})});
		default: return b.op(fcmpOp(c->getPredicate()), ty, {x, y});
		}
	}
	case Instruction::Select: {
		Id c = value(in->getOperand(0)), x = value(in->getOperand(1)), y = value(in->getOperand(2));
		Type *ct = in->getOperand(0)->getType();
		Id ty = mapType(t);
		if (!ct->isVectorTy() && (t->isVectorTy() || t->isStructTy() || t->isArrayTy())) {
			if (t->isVectorTy()) {
				unsigned n = cast<FixedVectorType>(t)->getNumElements();
				std::vector<uint32_t> cs(n, c);
				c = b.op(spv::OpCompositeConstruct, b.tVec(tBool, n), cs);
			}
		}
		return b.op(spv::OpSelect, ty, {c, x, y});
	}
	case Instruction::Trunc: case Instruction::ZExt: case Instruction::SExt: case Instruction::FPTrunc:
	case Instruction::FPExt: case Instruction::FPToUI: case Instruction::FPToSI: case Instruction::UIToFP:
	case Instruction::SIToFP: case Instruction::BitCast: case Instruction::PtrToInt: case Instruction::IntToPtr:
	case Instruction::AddrSpaceCast:
		return castInst(llvm::cast<CastInst>(in), value(in->getOperand(0)));
	case Instruction::GetElementPtr:
		return gep(llvm::cast<GEPOperator>(in));
	case Instruction::Alloca:
		return b.cU32(allocaOff.at(llvm::cast<AllocaInst>(in)));
	case Instruction::Load: {
		auto *l = llvm::cast<LoadInst>(in);
		if (l->isAtomic())
			throw Unsupported("LLVM atomic load (use air.atomic)");
		unsigned as = l->getPointerAddressSpace();
		Id addr = value(l->getPointerOperand());
		curSlot = wide(as) ? slotOf(l->getPointerOperand()) : -1;
		Id r = load(t, as, addr, l->getAlign().value());
		curSlot = -1;
		return r;
	}
	case Instruction::Store: {
		auto *s = llvm::cast<StoreInst>(in);
		if (s->isAtomic())
			throw Unsupported("LLVM atomic store (use air.atomic)");
		unsigned as = s->getPointerAddressSpace();
		Id addr = value(s->getPointerOperand()), v = value(s->getValueOperand());
		Type *vt = s->getValueOperand()->getType();
		uint64_t al = s->getAlign().value();
		int slot = wide(as) ? slotOf(s->getPointerOperand()) : -1;
		struct SlotScope { int &c; SlotScope(int &x, int v) : c(x) { c = v; } ~SlotScope() { c = -1; } } scope(curSlot, slot);
		if (as == 0) // thread memory is private: no grid guard needed
			store(vt, as, addr, v, al);
		else
			guarded([&] { store(vt, as, addr, v, al); });
		return 0;
	}
	case Instruction::ExtractElement: {
		Id v = value(in->getOperand(0));
		if (auto *ci = dyn_cast<ConstantInt>(in->getOperand(1)))
			return b.op(spv::OpCompositeExtract, mapType(t), {v, (uint32_t)ci->getZExtValue()});
		return b.op(spv::OpVectorExtractDynamic, mapType(t), {v, value(in->getOperand(1))});
	}
	case Instruction::InsertElement: {
		Id v = value(in->getOperand(0)), e = value(in->getOperand(1));
		if (auto *ci = dyn_cast<ConstantInt>(in->getOperand(2)))
			return b.op(spv::OpCompositeInsert, mapType(t), {e, v, (uint32_t)ci->getZExtValue()});
		return b.op(spv::OpVectorInsertDynamic, mapType(t), {v, e, value(in->getOperand(2))});
	}
	case Instruction::ShuffleVector: {
		auto *sv = llvm::cast<ShuffleVectorInst>(in);
		Id x = value(sv->getOperand(0)), y = value(sv->getOperand(1));
		std::vector<uint32_t> ops{x, y};
		for (int m : sv->getShuffleMask())
			ops.push_back(m < 0 ? 0xffffffffu : (uint32_t)m);
		if (!t->isVectorTy()) // a 1-element result is not a SPIR-V vector
			throw Unsupported("shuffle to a single element");
		return b.op(spv::OpVectorShuffle, mapType(t), ops);
	}
	case Instruction::ExtractValue: {
		auto *ev = llvm::cast<ExtractValueInst>(in);
		std::vector<uint32_t> ops{value(ev->getAggregateOperand())};
		for (unsigned i : ev->indices())
			ops.push_back(i);
		return b.op(spv::OpCompositeExtract, mapType(t), ops);
	}
	case Instruction::InsertValue: {
		auto *iv = llvm::cast<InsertValueInst>(in);
		std::vector<uint32_t> ops{value(iv->getInsertedValueOperand()), value(iv->getAggregateOperand())};
		for (unsigned i : iv->indices())
			ops.push_back(i);
		return b.op(spv::OpCompositeInsert, mapType(t), ops);
	}
	case Instruction::Freeze:
		return value(in->getOperand(0));
	case Instruction::Call:
		return call(llvm::cast<CallInst>(in));
	default:
		throw Unsupported(std::string("instruction ") + in->getOpcodeName());
	}
}

} // namespace air2spv
