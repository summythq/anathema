// SPDX-License-Identifier: MIT
// translate.cpp: AIR kernel -> SPIR-V (Vulkan 1.3, PhysicalStorageBuffer64, Vulkan memory model). Spec 02, 03.
//
// Memory model of the output (spec 03 §2.4, the "untyped memory" strategy):
//  - every pointer is an integer: device/constant pointers (AIR address spaces 1, 2) are 64-bit device addresses,
//    accessed through PhysicalStorageBuffer pointers made at each access (OpConvertUToPtr) with AIR's alignment;
//  - threadgroup (3) and thread (0) pointers are 32-bit byte offsets into one u32 word array each (Workgroup
//    and Function storage), so pointer casts, unions and memcpy of structs need nothing special;
//  - aggregates in registers are SPIR-V composites; in memory they are always split into scalars and vectors.
// Control flow: LLVM's own transforms make the CFG structured (switch lowering, irreducible-loop fixing, single loop
// exits, StructurizeCFG); the emitter then derives SPIR-V merge and continue blocks from loop info and post-dominators.
#include "air2spv.h"
#include "abi.h"
#include "internal.h"
#include "spvbuilder.h"

#include <llvm/Analysis/LoopInfo.h>
#include <llvm/Analysis/PostDominators.h>
#include <llvm/Bitcode/BitcodeReader.h>
#include <llvm/IR/Constants.h>
#include <llvm/IR/DataLayout.h>
#include <llvm/IR/DiagnosticInfo.h>
#include <llvm/IR/DiagnosticPrinter.h>
#include <llvm/IR/Dominators.h>
#include <llvm/IR/GetElementPtrTypeIterator.h>
#include <llvm/IR/InstIterator.h>
#include <llvm/IR/Instructions.h>
#include <llvm/IR/IntrinsicInst.h>
#include <llvm/IR/LLVMContext.h>
#include <llvm/IR/Metadata.h>
#include <llvm/IR/Module.h>
#include <llvm/IR/Operator.h>
#include <llvm/Linker/Linker.h>
#include <llvm/Support/MemoryBuffer.h>

#include <algorithm>
#include <map>
#include <set>

using namespace llvm;

namespace air2spv {

std::string mdString(const Metadata *m)
{
	if (auto *s = dyn_cast_or_null<MDString>(m))
		return s->getString().str();
	return "";
}

static int64_t mdInt(const Metadata *m)
{
	if (auto *c = dyn_cast_or_null<ConstantAsMetadata>(m))
		if (auto *ci = dyn_cast<ConstantInt>(c->getValue()))
			return ci->getSExtValue();
	throw Unsupported("malformed AIR metadata: expected an integer");
}

// ---- module loading and the kernel list -------------------------------------------------------------------

std::unique_ptr<Module> loadModule(LLVMContext &ctx, const void *data, size_t size)
{
	auto mb = MemoryBuffer::getMemBuffer(StringRef((const char *)data, size), "air", false);
	auto m = parseBitcodeFile(mb->getMemBufferRef(), ctx);
	if (!m) {
		std::string e;
		handleAllErrors(m.takeError(), [&](const ErrorInfoBase &ei) { e = ei.message(); });
		throw Unsupported("the AIR bitcode does not parse: " + e);
	}
	const std::string triple = (*m)->getTargetTriple().str();
	if (triple.rfind("air64", 0) != 0)
		throw Unsupported("not an AIR module (target triple '" + triple + "')");
	return std::move(*m);
}

bool listKernels(const void *bitcode, size_t size, std::vector<std::string> &names, std::string &error)
{
	try {
		LLVMContext ctx;
		auto m = loadModule(ctx, bitcode, size);
		if (NamedMDNode *k = m->getNamedMetadata("air.kernel"))
			for (MDNode *n : k->operands())
				if (n->getNumOperands() && n->getOperand(0))
					if (auto *f = dyn_cast<Function>(cast<ValueAsMetadata>(n->getOperand(0))->getValue()))
						names.push_back(f->getName().str());
		return true;
	} catch (const Unsupported &u) {
		error = u.what();
		return false;
	}
}

// ---- the interface metadata (spec 02 §7) --------------------------------------------------------------------



// operand counts of every key valid on a kernel argument (R-AIR-27: the vocabulary is closed)
static const std::map<std::string, int> kArgKeys = {
	{"air.location_index", 2}, {"air.read", 0}, {"air.write", 0}, {"air.read_write", 0}, {"air.sample", 0},
	{"air.address_space", 1}, {"air.buffer_size", 1}, {"air.arg_type_size", 1}, {"air.arg_type_align_size", 1},
	{"air.struct_type_info", 1}, {"air.arg_type_name", 1}, {"air.arg_name", 1}, {"air.arg_unused", 0},
	{"air.location_count", 1},
	// vertex and fragment interfaces (spec 02 §7.2)
	{"air.center", 0}, {"air.centroid", 0}, {"air.perspective", 0}, {"air.no_perspective", 0}, {"air.flat", 0},
	{"air.depth_qualifier", 1}, {"air.invariant", 0},
	{"air.shared", 0}, // [[shared]]: one value for all copies of an amplified vertex; without amplification it says nothing
};

ArgRole parseArgNode(const MDNode *n, unsigned first)
{
	ArgRole r;
	unsigned i = first;
	if (i < n->getNumOperands() && mdString(n->getOperand(i)) == "air.function_constant")
		throw Unsupported("function-constant-predicated arguments (T3)");
	r.role = mdString(n->getOperand(i++));
	if (r.role.empty())
		throw Unsupported("malformed AIR argument node: no role");
	// roles with operands of their own before the keys: the link key of a varying, the render target's index
	int lead = (r.role == "air.vertex_output" || r.role == "air.fragment_input") ? 1 : r.role == "air.render_target" ? 2 : 0;
	for (int j = 0; j < lead; j++) {
		if (i >= n->getNumOperands())
			throw Unsupported("malformed AIR: " + r.role + " lacks operands");
		// a render target's second index (dual-source blending) may be absent: indices are integers, keys strings
		if (j > 0 && r.role == "air.render_target" && isa<MDString>(n->getOperand(i)))
			break;
		r.keys["@"].push_back(n->getOperand(i++));
	}
	while (i < n->getNumOperands()) {
		std::string k = mdString(n->getOperand(i++));
		auto it = kArgKeys.find(k);
		if (it == kArgKeys.end())
			throw Unsupported("unknown AIR argument key '" + k + "' on " + r.role);
		if (r.keys.count(k))
			throw Unsupported("repeated AIR argument key '" + k + "'");
		std::vector<const Metadata *> ops;
		for (int j = 0; j < it->second; j++) {
			if (i >= n->getNumOperands())
				throw Unsupported("AIR argument key '" + k + "' lacks operands");
			ops.push_back(n->getOperand(i++));
		}
		r.keys[k] = ops;
	}
	return r;
}

// ---- the translator ---------------------------------------------------------------------------------------

Translator::Translator(Module &m, Function &f, const Options &o, KernelInfo &ki) : M(m), F(f), DL(m.getDataLayout()), opt(o), info(ki) {}

Id Translator::mapType(Type *t)
{
	auto it = typeIds.find(t);
	if (it != typeIds.end())
		return it->second;
	Id id = 0;
	if (t->isVoidTy())
		id = b.tVoid();
	else if (t->isIntegerTy(1))
		id = b.tBool();
	else if (t->isIntegerTy()) {
		unsigned w = t->getIntegerBitWidth();
		if (w > 64)
			throw Unsupported("integer width " + std::to_string(w));
		if (w != 8 && w != 16 && w != 32 && w != 64)
			w = w < 32 ? 32 : 64; // odd widths (i3 induction variables...) live zero-extended in a wider carrier
		if ((w == 8 && !opt.int8) || (w == 16 && !opt.int16))
			throw Unsupported("8/16-bit integer arithmetic without shaderInt8/Int16");
		id = b.tInt(w);
	} else if (t->isHalfTy()) {
		if (!opt.float16)
			throw Unsupported("half without shaderFloat16");
		usesHalf = true;
		id = b.tFloat(16);
	} else if (t->isFloatTy())
		id = b.tFloat(32);
	else if (t->isDoubleTy())
		throw Unsupported("double (no 64-bit float in MSL)");
	else if (t->isBFloatTy())
		throw Unsupported("bfloat (T3)");
	else if (auto *v = dyn_cast<FixedVectorType>(t))
		id = b.tVec(mapType(v->getElementType()), v->getNumElements());
	else if (auto *p = dyn_cast<PointerType>(t))
		id = wide(p->getAddressSpace()) ? b.tInt(64) : b.tInt(32);
	else if (auto *a = dyn_cast<ArrayType>(t))
		id = b.tArray(mapType(a->getElementType()), b.cU32((uint32_t)a->getNumElements()));
	else if (auto *s = dyn_cast<StructType>(t)) {
		std::vector<Id> ms;
		for (Type *e : s->elements())
			ms.push_back(mapType(e));
		id = b.tStruct(ms);
	} else
		throw Unsupported("LLVM type " + typeName(t));
	typeIds[t] = id;
	return id;
}

bool Translator::wide(unsigned as)
{
	switch (as) {
	case 1: case 2: return true;
	case 0: case 3: return false;
	default: throw Unsupported("address space " + std::to_string(as) + (as == 8 ? " (generic pointers, T3)" : ""));
	}
}

std::string typeName(Type *t)
{
	std::string s;
	raw_string_ostream os(s);
	t->print(os);
	return os.str();
}

// ---- constants ----------------------------------------------------------------------------------------------

Id Translator::constant(Constant *c)
{
	Type *t = c->getType();
	// LLVM's vector splats of one ConstantInt/ConstantFP (`splat (i32 1)`): a composite of the scalar
	if (auto *vt = dyn_cast<FixedVectorType>(t))
		if (isa<ConstantInt>(c) || isa<ConstantFP>(c)) {
			Id s = constant(c->getSplatValue());
			return b.cComposite(mapType(t), std::vector<Id>(vt->getNumElements(), s));
		}
	if (auto *ci = dyn_cast<ConstantInt>(c)) {
		if (t->isIntegerTy(1))
			return b.cBool(ci->isOne());
		return b.cInt(mapType(t), ci->getZExtValue());
	}
	if (auto *cf = dyn_cast<ConstantFP>(c))
		return b.cFloatBits(mapType(t), cf->getValueAPF().bitcastToAPInt().getZExtValue());
	if (isa<ConstantPointerNull>(c))
		return b.cInt(mapType(t), 0);
	if (isa<PoisonValue>(c) || isa<UndefValue>(c))
		return b.cUndef(mapType(t));
	if (isa<ConstantAggregateZero>(c))
		return b.cNull(mapType(t));
	if (auto *cds = dyn_cast<ConstantDataSequential>(c)) {
		std::vector<Id> parts;
		for (unsigned i = 0; i < cds->getNumElements(); i++)
			parts.push_back(constant(cds->getElementAsConstant(i)));
		return b.cComposite(mapType(t), parts);
	}
	if (isa<ConstantVector>(c) || isa<ConstantArray>(c) || isa<ConstantStruct>(c)) {
		std::vector<Id> parts;
		for (unsigned i = 0; i < c->getNumOperands(); i++)
			parts.push_back(constant(cast<Constant>(c->getOperand(i))));
		return b.cComposite(mapType(t), parts);
	}
	if (auto *g = dyn_cast<GlobalVariable>(c)) {
		if (Id h = constSampler(g))
			return h;
		return globalAddress(g);
	}
	throw Unsupported("constant " + std::string(c->getValueName() ? c->getName().str() : "expression"));
}

// a value that is not an instruction result: constant, argument, constant expression
Id Translator::value(Value *v)
{
	auto it = vals.find(v);
	if (it != vals.end())
		return it->second;
	if (auto *ce = dyn_cast<ConstantExpr>(v)) {
		// constant expressions (mostly GEPs of globals) become instructions where they are used
		Instruction *in = ce->getAsInstruction();
		Id r = instruction(in);
		in->deleteValue();
		return r;
	}
	if (auto *c = dyn_cast<Constant>(v))
		return constant(c);
	throw Unsupported("value used before its definition (unstructured input?)");
}

// ---- entry -------------------------------------------------------------------------------------------------

void Translator::run(std::vector<uint32_t> &out)
{
	MDNode *entry = nullptr;
	for (auto [md, st] : {std::pair{"air.kernel", Stage::Kernel}, {"air.vertex", Stage::Vertex}, {"air.fragment", Stage::Fragment}})
		if (NamedMDNode *list = M.getNamedMetadata(md))
			for (MDNode *n : list->operands())
				if (n->getNumOperands() >= 3 && n->getOperand(0) && cast<ValueAsMetadata>(n->getOperand(0))->getValue() == &F) {
					entry = n;
					stage = st;
				}
	if (!entry)
		throw Unsupported("'" + F.getName().str() + "' is not a kernel, vertex or fragment function");
	info.name = F.getName().str();
	info.stage = stage;
	if (stage != Stage::Kernel)
		parseOutputs(cast<MDNode>(entry->getOperand(1)));
	for (unsigned i = 3; i < entry->getNumOperands(); i++) {
		auto *attr = dyn_cast<MDNode>(entry->getOperand(i));
		std::string k = attr ? mdString(attr->getOperand(0)) : mdString(entry->getOperand(i));
		if ((k == "air.early_fragment_tests" || k == "early_fragment_tests") && stage == Stage::Fragment)
			earlyTests = true;
		else if (k == "air.max_work_group_size")
			info.maxTotalThreadsPerThreadgroup = (uint32_t)mdInt(attr->getOperand(1));
		else if (k == "air.work_group_size")
			for (int j = 0; j < 3; j++)
				info.requiredThreadsPerThreadgroup[j] = (uint32_t)mdInt(attr->getOperand(1 + j));
		else if (k != "air.user_annotation")
			throw Unsupported("kernel attribute '" + k + "'");
	}
	auto *inputs = cast<MDNode>(entry->getOperand(2));
	if (inputs->getNumOperands() != F.arg_size())
		throw Unsupported("malformed AIR: argument nodes do not match the parameters");
	for (unsigned i = 0; i < inputs->getNumOperands(); i++) {
		auto *n = cast<MDNode>(inputs->getOperand(i));
		if (mdInt(n->getOperand(0)) != (int64_t)i)
			throw Unsupported("malformed AIR: argument node order");
		roles.push_back(parseArgNode(n, 1));
	}

	// fast math: the compile options say whether IEEE semantics are required (03 §9)
	precise = false;
	if (NamedMDNode *co = M.getNamedMetadata("air.compile_options"))
		for (MDNode *n : co->operands())
			if (n->getNumOperands() && mdString(n->getOperand(0)) == "air.compile.fast_math_disable")
				precise = true;
	prepare();      // inlining, SROA, CFG structurization (passes.cpp)
	scan();         // features used, allocas, threadgroup globals

	setupModule();
	emitFunction();

	out = b.finish();
}

void Translator::setupModule()
{
	b.capability(spv::CapabilityShader);
	b.capability(spv::CapabilityPhysicalStorageBufferAddresses);
	b.capability(spv::CapabilityVulkanMemoryModel);
	b.capability(spv::CapabilityInt64);
	tU32 = b.tInt(32);
	tU64 = b.tInt(64);
	tBool = b.tBool();
	tV3 = b.tVec(tU32, 3);

	// push constant: the argument blocks' addresses (kernel and vertex: the first, fragment: the second)
	Id pc = b.tStruct({tU64, tU64}, "ana_push");
	b.decorate(pc, spv::DecorationBlock);
	b.memberDecorate(pc, 0, spv::DecorationOffset, {0});
	b.memberDecorate(pc, 1, spv::DecorationOffset, {8});
	pushVar = b.variable(b.tPtr(spv::StorageClassPushConstant, pc), spv::StorageClassPushConstant);
	b.name(pushVar, "ana_push");
	interface.push_back(pushVar);

	if (stage != Stage::Kernel) {
		fnId = b.newId();
		b.name(fnId, F.getName().str());
		return;
	}
	// threadgroup size: spec constants 0..2, also the dispatch's workgroup size
	Id sx = b.cSpec(tU32, 1, ANA_SPEC_TG_X), sy = b.cSpec(tU32, 1, ANA_SPEC_TG_Y), sz = b.cSpec(tU32, 1, ANA_SPEC_TG_Z);
	wgSize = b.cSpecComposite(tV3, {sx, sy, sz});
	b.decorate(wgSize, spv::DecorationBuiltIn, {spv::BuiltInWorkgroupSize});
	{
		Id rx = b.cSpec(tU32, 0, ANA_SPEC_REQ_X), ry = b.cSpec(tU32, 0, ANA_SPEC_REQ_Y), rz = b.cSpec(tU32, 0, ANA_SPEC_REQ_Z);
		flatSpec = b.cSpecOp(tBool, spv::OpINotEqual, {rx, b.cU32(0)});
		tgShape = b.cSpecComposite(tV3, {b.cSpecOp(tU32, spv::OpSelect, {flatSpec, rx, sx}),
		                                 b.cSpecOp(tU32, spv::OpSelect, {flatSpec, ry, sy}),
		                                 b.cSpecOp(tU32, spv::OpSelect, {flatSpec, rz, sz})});
	}

	auto input = [&](spv::BuiltIn bi, Id type, const char *nm) {
		Id v = b.variable(b.tPtr(spv::StorageClassInput, type), spv::StorageClassInput);
		b.decorate(v, spv::DecorationBuiltIn, {(uint32_t)bi});
		b.name(v, nm);
		interface.push_back(v);
		return v;
	};
	inLocalId = input(spv::BuiltInLocalInvocationId, tV3, "local_id");
	inGroupId = input(spv::BuiltInWorkgroupId, tV3, "group_id");
	inLocalIndex = input(spv::BuiltInLocalInvocationIndex, tU32, "local_index");

	if (needTg) {
		Id words = b.cSpec(tU32, std::max<uint32_t>(1, (staticTgBytes + 3) / 4), ANA_SPEC_TG_WORDS);
		tgWords = words;
		Id arr = b.tArray(tU32, words);
		tgVar = b.variable(b.tPtr(spv::StorageClassWorkgroup, arr), spv::StorageClassWorkgroup, b.cNull(arr));
		b.name(tgVar, "threadgroup_memory");
		interface.push_back(tgVar);
		for (auto &ta : info.threadgroupArgs)
			tgArgOff[ta.index] = b.cSpec(tU32, 0, ANA_SPEC_TG_ARG_OFF + ta.index);
		if (info.simdEmulated)
			simdScratch = b.cSpec(tU32, 0, ANA_SPEC_SIMD_SCRATCH);
	}
	fnId = b.newId();
	b.name(fnId, F.getName().str());
}

// ---- builtins and the argument block -------------------------------------------------------------------------

Id Translator::argsU32(uint32_t offset)
{
	Id p = b.op(spv::OpIAdd, tU64, {argsAddr, b.cU64(offset)});
	Id pp = b.op(spv::OpConvertUToPtr, b.tPtr(spv::StorageClassPhysicalStorageBuffer, tU32), {p});
	return b.op(spv::OpLoad, tU32, {pp, spv::MemoryAccessAlignedMask, 4});
}

Id Translator::argsU64(uint32_t offset)
{
	Id p = b.op(spv::OpIAdd, tU64, {argsAddr, b.cU64(offset)});
	Id pp = b.op(spv::OpConvertUToPtr, b.tPtr(spv::StorageClassPhysicalStorageBuffer, tU64), {p});
	return b.op(spv::OpLoad, tU64, {pp, spv::MemoryAccessAlignedMask, 8});
}

Id Translator::argsV3(uint32_t offset)
{
	Id x = argsU32(offset), y = argsU32(offset + 4), z = argsU32(offset + 8);
	return b.op(spv::OpCompositeConstruct, tV3, {x, y, z});
}

// a uint3 builtin converted to the parameter's declared type (uint, ushort, uint2, ushort3, ...)
Id Translator::fitBuiltin(Id v3, Type *t)
{
	unsigned n = 1;
	Type *et = t;
	if (auto *vt = dyn_cast<FixedVectorType>(t)) {
		n = vt->getNumElements();
		et = vt->getElementType();
	}
	if (!et->isIntegerTy(32) && !et->isIntegerTy(16))
		throw Unsupported("builtin of type " + typeName(t));
	Id src = v3;
	if (n == 1)
		src = b.op(spv::OpCompositeExtract, tU32, {v3, 0});
	else if (n == 2)
		src = b.op(spv::OpVectorShuffle, b.tVec(tU32, 2), {v3, v3, 0, 1});
	if (et->isIntegerTy(16))
		src = b.op(spv::OpUConvert, mapType(t), {src});
	return src;
}

Id Translator::fitScalarBuiltin(Id u32, Type *t)
{
	if (t->isIntegerTy(32))
		return u32;
	if (t->isIntegerTy(16))
		return b.op(spv::OpUConvert, mapType(t), {u32});
	throw Unsupported("builtin of type " + typeName(t));
}

void Translator::emitBuiltins()
{
	Id pcp = b.op(spv::OpAccessChain, b.tPtr(spv::StorageClassPushConstant, tU64), {pushVar, b.cU32(stage == Stage::Fragment ? 1 : 0)});
	argsAddr = b.op(spv::OpLoad, tU64, {pcp});
	if (stage != Stage::Kernel) {
		constAddr = argsU64(ANA_ARGS_OFF_CONST);
		inactive = b.cBool(false);
		emitStageInputs(); // graphics.cpp
		return;
	}
	Id local = b.op(spv::OpLoad, tV3, {inLocalId}); // replaced below by the index-derived position
	Id group = b.op(spv::OpLoad, tV3, {inGroupId});
	Id lindex = b.op(spv::OpLoad, tU32, {inLocalIndex});
	laneCache = b.op(spv::OpBitwiseAnd, tU32, {lindex, b.cU32(31)});
	Id tgsize = tgShape;
	Id tgcount = argsV3(ANA_ARGS_OFF_TGCOUNT);
	Id flags = argsU32(ANA_ARGS_OFF_FLAGS);
	Id fromCount = b.op(spv::OpINotEqual, tBool, {b.op(spv::OpBitwiseAnd, tU32, {flags, b.cU32(ANA_ARGS_GRID_FROM_COUNT)}), b.cU32(0)});
	Id grid = b.op(spv::OpSelect, tV3, {b.op(spv::OpCompositeConstruct, b.tVec(tBool, 3), {fromCount, fromCount, fromCount}),
		b.op(spv::OpIMul, tV3, {tgcount, tgsize}), argsV3(ANA_ARGS_OFF_GRID)});
	// the position in the threadgroup from the linear index: the runtime may launch a threadgroup deeper than the
	// device's per-axis limits as a flat one (03 §7.2), and then only the index is right
	{
		Id X = b.op(spv::OpCompositeExtract, tU32, {tgsize, 0}), Y = b.op(spv::OpCompositeExtract, tU32, {tgsize, 1});
		Id lx = b.op(spv::OpUMod, tU32, {lindex, X});
		Id rest = b.op(spv::OpUDiv, tU32, {lindex, X});
		Id ly = b.op(spv::OpUMod, tU32, {rest, Y});
		Id lz = b.op(spv::OpUDiv, tU32, {rest, Y});
		Id derived = b.op(spv::OpCompositeConstruct, tV3, {lx, ly, lz});
		local = b.op(spv::OpSelect, tV3, {b.op(spv::OpCompositeConstruct, b.tVec(tBool, 3), {flatSpec, flatSpec, flatSpec}), derived, local});
	}
	Id tgpos = b.op(spv::OpIAdd, tV3, {group, argsV3(ANA_ARGS_OFF_TGBASE)});
	Id gpos = b.op(spv::OpIAdd, tV3, {b.op(spv::OpIMul, tV3, {tgpos, tgsize}), local});
	constAddr = argsU64(ANA_ARGS_OFF_CONST);

	// dispatchThreads: invocations past the grid do nothing observable (spec 02 §10.5, 03 §7.4)
	Id nonuni = b.op(spv::OpINotEqual, tBool, {b.op(spv::OpBitwiseAnd, tU32, {flags, b.cU32(ANA_ARGS_NONUNIFORM)}), b.cU32(0)});
	Id outside = b.op(spv::OpAny, tBool, {b.op(spv::OpUGreaterThanEqual, b.tVec(tBool, 3), {gpos, grid})});
	inactive = b.op(spv::OpLogicalAnd, tBool, {nonuni, outside});
	// the size of this (possibly partial) threadgroup: min(L, grid - pos*L) per axis
	Id rem = b.op(spv::OpISub, tV3, {grid, b.op(spv::OpIMul, tV3, {tgpos, tgsize})});
	Id partial = b.op(spv::OpExtInst, tV3, {b.glsl450(), 38 /* UMin */, tgsize, rem});
	Id tgThis = b.op(spv::OpSelect, tV3, {b.op(spv::OpCompositeConstruct, b.tVec(tBool, 3), {nonuni, nonuni, nonuni}), partial, tgsize});
	if (info.usesBarrier || info.usesSimdgroup) {
		// Invocations past the grid take part in barriers, so they must reach the same ones as the threads that exist: with
		// their own positions they could leave early ("if (gid >= n) return;"), and a hardware thread that ends without its
		// barrier leaves the others waiting (Haswell: GPU hang). They run as the last thread of the grid; what they write is
		// dropped anyway
		Id one = b.cU32(1), ones = b.cComposite(tV3, {one, one, one});
		local = b.op(spv::OpExtInst, tV3, {b.glsl450(), 38 /* UMin */, local, b.op(spv::OpISub, tV3, {tgThis, ones})});
		gpos = b.op(spv::OpExtInst, tV3, {b.glsl450(), 38 /* UMin */, gpos, b.op(spv::OpISub, tV3, {grid, ones})});
	}
	tgThreadsThis = b.op(spv::OpIMul, tU32, {b.op(spv::OpIMul, tU32, {b.op(spv::OpCompositeExtract, tU32, {tgThis, 0}),
		b.op(spv::OpCompositeExtract, tU32, {tgThis, 1})}), b.op(spv::OpCompositeExtract, tU32, {tgThis, 2})});
	Id tgThreads = b.op(spv::OpIMul, tU32, {b.op(spv::OpIMul, tU32, {b.op(spv::OpCompositeExtract, tU32, {tgsize, 0}),
		b.op(spv::OpCompositeExtract, tU32, {tgsize, 1})}), b.op(spv::OpCompositeExtract, tU32, {tgsize, 2})});

	for (unsigned i = 0; i < F.arg_size(); i++) {
		Argument *a = F.getArg(i);
		const ArgRole &r = roles[i];
		Type *t = a->getType();
		Id v = 0;
		if (r.role == "air.buffer" || r.role == "air.indirect_buffer") {
			unsigned as = r.has("air.address_space") ? (unsigned)mdInt(r.keys.at("air.address_space")[0])
			                                         : cast<PointerType>(t)->getAddressSpace();
			uint32_t slot = (uint32_t)mdInt(r.keys.at("air.location_index")[0]);
			if (as == 3) {
				auto it = tgArgOff.find(slot);
				v = it->second;
			} else {
				v = argsU64(ANA_ARGS_OFF_ADDR + 8 * slot);
				if (opt.boundsChecks)
					slotBaseLen[slot] = {v, b.op(spv::OpUConvert, tU64, {argsU32(ANA_ARGS_OFF_LEN + 4 * slot)})};
			}
		} else if (r.role == "air.thread_position_in_grid")
			v = fitBuiltin(gpos, t);
		else if (r.role == "air.thread_position_in_threadgroup")
			v = fitBuiltin(local, t);
		else if (r.role == "air.threadgroup_position_in_grid")
			v = fitBuiltin(tgpos, t);
		else if (r.role == "air.threads_per_threadgroup")
			v = fitBuiltin(tgThis, t);
		else if (r.role == "air.dispatch_threads_per_threadgroup")
			v = fitBuiltin(tgsize, t);
		else if (r.role == "air.threadgroups_per_grid")
			v = fitBuiltin(tgcount, t);
		else if (r.role == "air.threads_per_grid")
			v = fitBuiltin(grid, t);
		else if (r.role == "air.thread_index_in_threadgroup")
			v = fitScalarBuiltin(lindex, t);
		// SIMD-groups are runs of 32 consecutive linear indices on every device (spec 03 §7.3, §8.1)
		else if (r.role == "air.thread_index_in_simdgroup")
			v = fitScalarBuiltin(b.op(spv::OpBitwiseAnd, tU32, {lindex, b.cU32(31)}), t);
		else if (r.role == "air.simdgroup_index_in_threadgroup")
			v = fitScalarBuiltin(b.op(spv::OpShiftRightLogical, tU32, {lindex, b.cU32(5)}), t);
		else if (r.role == "air.threads_per_simdgroup" || r.role == "air.thread_execution_width")
			v = fitScalarBuiltin(b.cU32(32), t);
		else if (r.role == "air.dispatch_simdgroups_per_threadgroup")
			v = fitScalarBuiltin(b.op(spv::OpShiftRightLogical, tU32, {b.op(spv::OpIAdd, tU32, {tgThreads, b.cU32(31)}), b.cU32(5)}), t);
		else if (r.role == "air.simdgroups_per_threadgroup") {
			// of this (possibly partial) threadgroup
			Id n = b.op(spv::OpIMul, tU32, {b.op(spv::OpIMul, tU32, {b.op(spv::OpCompositeExtract, tU32, {tgThis, 0}),
				b.op(spv::OpCompositeExtract, tU32, {tgThis, 1})}), b.op(spv::OpCompositeExtract, tU32, {tgThis, 2})});
			v = fitScalarBuiltin(b.op(spv::OpShiftRightLogical, tU32, {b.op(spv::OpIAdd, tU32, {n, b.cU32(31)}), b.cU32(5)}), t);
		}
		else if (r.role == "air.thread_index_in_quadgroup")
			v = fitScalarBuiltin(b.op(spv::OpBitwiseAnd, tU32, {lindex, b.cU32(3)}), t);
		else if (r.role == "air.quadgroup_index_in_threadgroup")
			v = fitScalarBuiltin(b.op(spv::OpShiftRightLogical, tU32, {lindex, b.cU32(2)}), t);
		else if (r.role == "air.quadgroups_per_threadgroup")
			v = fitScalarBuiltin(b.op(spv::OpShiftRightLogical, tU32, {b.op(spv::OpIAdd, tU32, {tgThreads, b.cU32(3)}), b.cU32(2)}), t);
		else if (!(v = resourceArg(r, t, a)))
			throw Unsupported("kernel argument role '" + r.role + "'");
		vals[a] = v;
	}
}

// ---- the function ----------------------------------------------------------------------------------------

void Translator::emitFunction()
{
	b.beginFunction(fnId, b.tVoid(), b.tFn(b.tVoid(), {}));
	Id pre = b.newId();
	b.label(pre);
	if (privBytes) {
		Id arr = b.tArray(tU32, b.cU32((privBytes + 3) / 4));
		privWords = (privBytes + 3) / 4;
		privVar = b.localVariable(b.tPtr(spv::StorageClassFunction, arr));
	}
	emitBuiltins();

	for (BasicBlock &bb : F)
		labels[&bb] = b.newId();
	Id entryLabel = labels[&F.getEntryBlock()];
	if (stage != Stage::Kernel) {
		b.opNoResult(spv::OpBranch, {entryLabel});
		predicate = false;
	} else if (!info.usesBarrier && !info.usesSimdgroup) {
		// nothing for out-of-grid invocations to take part in: leave at once
		Id ret = b.newId();
		b.opNoResult(spv::OpSelectionMerge, {entryLabel, spv::SelectionControlMaskNone});
		b.opNoResult(spv::OpBranchConditional, {inactive, ret, entryLabel});
		b.label(ret);
		b.opNoResult(spv::OpReturn, {});
		predicate = false;
	} else {
		b.opNoResult(spv::OpBranch, {entryLabel});
		predicate = true;
	}
	emitBlocks(); // cfg.cpp
	for (auto &p : phis) {
		for (unsigned i = 0; i < p.phi->getNumIncomingValues(); i++) {
			b.patch(p.at, 2 * i, value(p.phi->getIncomingValue(i)));
			auto e = edgeLabel.find({p.phi->getIncomingBlock(i), p.phi->getParent()});
			b.patch(p.at, 2 * i + 1, e != edgeLabel.end() ? e->second : exitLabel.at(p.phi->getIncomingBlock(i)));
		}
	}
	b.endFunction();
	b.entryPoint(stage == Stage::Vertex ? spv::ExecutionModelVertex : stage == Stage::Fragment ? spv::ExecutionModelFragment
	                                                                     : spv::ExecutionModelGLCompute,
	             fnId, F.getName().str(), interface);
	stageModes(); // graphics.cpp
	if (precise && opt.infNanPreserve) {
		// NaN and infinities must survive (x - x of inf is NaN): float controls (03 §9)
		b.capability(spv::CapabilitySignedZeroInfNanPreserve);
		b.executionMode(fnId, spv::ExecutionModeSignedZeroInfNanPreserve, {32});
		if (usesHalf)
			b.executionMode(fnId, spv::ExecutionModeSignedZeroInfNanPreserve, {16});
	}
}

// ---- translation entry point --------------------------------------------------------------------------------

bool functionStage(const void *bitcode, size_t size, const std::string &name, Stage &stage, std::string &error)
{
	try {
		LLVMContext ctx;
		auto m = loadModule(ctx, bitcode, size);
		for (auto [md, st] : {std::pair{"air.kernel", Stage::Kernel}, {"air.vertex", Stage::Vertex}, {"air.fragment", Stage::Fragment}})
			if (NamedMDNode *list = m->getNamedMetadata(md))
				for (MDNode *n : list->operands())
					if (n->getNumOperands() && n->getOperand(0))
						if (auto *f = dyn_cast<Function>(cast<ValueAsMetadata>(n->getOperand(0))->getValue()))
							if (f->getName() == name) {
								stage = st;
								return true;
							}
		error = "no entry function named '" + name + "'";
		return false;
	} catch (const Unsupported &u) {
		error = u.what();
		return false;
	}
}

// The pipeline's linked functions resolve the module's extern [[visible]] declarations: Apple's compiler names such
// a declaration NAME.MTL_VISIBLE_FN_REF (or plain NAME), the linked function defines NAME. Each one found is linked in
// whole (it may declare further visible functions: repeated until nothing more resolves); the inliner then treats it
// like any function of the module. A declaration nothing resolves stays and is refused where it is called.
static void linkVisibleFunctions(LLVMContext &ctx, Module &m, const std::vector<Options::Linked> &linked)
{
	static const StringRef kRef = ".MTL_VISIBLE_FN_REF";
	std::string diag;
	ctx.setDiagnosticHandlerCallBack(
	    [](const DiagnosticInfo *di, void *p) {
		    if (di->getSeverity() != DS_Error) return;
		    raw_string_ostream os(*(std::string *)p);
		    DiagnosticPrinterRawOStream dp(os);
		    di->print(dp);
	    },
	    &diag);
	std::vector<bool> done(linked.size());
	for (bool more = true; more;) {
		more = false;
		for (Function &g : m) {
			StringRef n = g.getName();
			if (!g.isDeclaration() || n.starts_with("air.") || n.starts_with("llvm."))
				continue;
			StringRef want = n.ends_with(kRef) ? n.drop_back(kRef.size()) : n;
			size_t i = 0;
			while (i < linked.size() && (done[i] || linked[i].name != want)) i++;
			if (i == linked.size())
				continue;
			done[i] = true;
			auto lm = loadModule(ctx, linked[i].air.data(), linked[i].air.size());
			Function *def = lm->getFunction(want);
			if (!def || def->isDeclaration())
				throw Unsupported("linked function '" + want.str() + "' has no body in its module");
			// only NAME leaves the linked module; everything else of it stays private to it
			for (GlobalValue &gv : lm->global_values())
				if (&gv != def && !gv.isDeclaration() && !gv.hasLocalLinkage()) gv.setLinkage(GlobalValue::InternalLinkage);
			std::string w = want.str();
			if (n != want) {
				if (Function *same = m.getFunction(w)) { // both spellings declared: one declaration
					same->replaceAllUsesWith(&g);
					same->eraseFromParent();
				}
				g.setName(w);
			}
			if (Linker::linkModules(m, std::move(lm), Linker::Flags::LinkOnlyNeeded))
				throw Unsupported("linking the visible function '" + w + "' failed: " + (diag.empty() ? "?" : diag));
			more = true;
			break; // the module's function list changed
		}
	}
	ctx.setDiagnosticHandlerCallBack(nullptr, nullptr);
}

bool translate(const void *bitcode, size_t size, const std::string &entry, const Options &opt,
               std::vector<uint32_t> &spirv, KernelInfo &info, std::string &error)
{
	try {
		LLVMContext ctx;
		auto m = loadModule(ctx, bitcode, size);
		if (!opt.linked.empty())
			linkVisibleFunctions(ctx, *m, opt.linked);
		Function *f = m->getFunction(entry);
		if (!f || f->isDeclaration())
			throw Unsupported("no function named '" + entry + "'");
		Translator t(*m, *f, opt, info);
		t.run(spirv);
		return true;
	} catch (const Unsupported &u) {
		error = u.what();
		return false;
	} catch (const std::exception &e) {
		error = std::string("translator fault: ") + e.what();
		return false;
	}
}

} // namespace air2spv
