// SPDX-License-Identifier: MIT
// passes.cpp: LLVM-side preparation of the kernel before emission, and the scan that sizes memory.
//  - every call is inlined (spec 02 R-AIR-35, 03 §1.7); recursion and indirect calls are refused;
//  - SROA removes the allocas it can;
//  - the CFG is made structured with LLVM's own transforms (03 §1.6): switch lowering, irreducible regions made
//    reducible, one exit per loop, StructurizeCFG; each loop's latch then gets a block of its own so that no
//    selection merges into a continue target.
#include "abi.h"
#include "internal.h"

#include <llvm/Analysis/LoopInfo.h>
#include <llvm/IR/Constants.h>
#include <llvm/IR/Dominators.h>
#include <llvm/IR/InlineAsm.h>
#include <llvm/IR/InstIterator.h>
#include <llvm/IR/Instructions.h>
#include <llvm/IR/IntrinsicInst.h>
#include <llvm/IR/PassManager.h>
#include <llvm/Passes/PassBuilder.h>
#include <llvm/Transforms/IPO/AlwaysInliner.h>
#include <llvm/Transforms/Scalar/SROA.h>
#include <llvm/Transforms/Scalar/StructurizeCFG.h>
#include <llvm/Transforms/Utils/BasicBlockUtils.h>
#include <llvm/Transforms/Utils/FixIrreducible.h>
#include <llvm/Transforms/Utils/LoopSimplify.h>
#include <llvm/Transforms/Utils/LowerSwitch.h>
#include <llvm/Transforms/Utils/Local.h>
#include <llvm/Transforms/Utils/UnifyLoopExits.h>
#include <cstring>
#include <set>

using namespace llvm;

namespace air2spv {

static int64_t mdIntP(const Metadata *m)
{
	if (auto *c = dyn_cast_or_null<ConstantAsMetadata>(m))
		if (auto *ci = dyn_cast<ConstantInt>(c->getValue()))
			return ci->getSExtValue();
	throw Unsupported("malformed AIR metadata: expected an integer");
}

// one return block (StructurizeCFG wants a single exit)
static void unifyReturns(Function &F)
{
	std::vector<ReturnInst *> rets;
	for (BasicBlock &bb : F)
		if (auto *r = dyn_cast<ReturnInst>(bb.getTerminator()))
			rets.push_back(r);
	if (rets.size() < 2)
		return;
	BasicBlock *exit = BasicBlock::Create(F.getContext(), "ana.return", &F);
	PHINode *phi = nullptr;
	if (!F.getReturnType()->isVoidTy()) // vertex and fragment functions return their outputs
		phi = PHINode::Create(F.getReturnType(), (unsigned)rets.size(), "ana.retval", exit);
	ReturnInst::Create(F.getContext(), phi, exit);
	for (ReturnInst *r : rets) {
		if (phi)
			phi->addIncoming(r->getReturnValue(), r->getParent());
		BranchInst::Create(exit, r->getParent());
		r->eraseFromParent();
	}
}

void Translator::prepare()
{
	for (Function &g : M) {
		if (&g == &F || g.isDeclaration())
			continue;
		g.removeFnAttr(Attribute::NoInline);
		g.addFnAttr(Attribute::AlwaysInline);
	}
	// sincos(x, c) is two results in one call: sin(x), and cos(x) stored to c
	for (Function &d : make_early_inc_range(M)) {
		StringRef name = d.getName();
		if (!name.consume_front("air.") || !d.isDeclaration()) continue;
		const bool fast = name.consume_front("fast_");
		if (!name.consume_front("sincos.")) continue;
		const std::string pre = fast ? "air.fast_" : "air.", type = name.str();
		for (User *u : make_early_inc_range(d.users())) {
			auto *c = dyn_cast<CallInst>(u);
			if (!c || c->getCalledOperand() != &d || c->arg_size() != 2) continue;
			Value *x = c->getArgOperand(0);
			auto half = [&](const char *f) {
				CallInst *r = CallInst::Create(M.getOrInsertFunction(pre + f + "." + type, x->getType(), x->getType()), {x}, f, c->getIterator());
				r->copyFastMathFlags(c);
				return r;
			};
			new StoreInst(half("cos"), c->getArgOperand(1), c->getIterator());
			c->replaceAllUsesWith(half("sin"));
			c->eraseFromParent();
		}
	}
	// the empty `asm sideeffect ""` MSL allows is dropped; any other inline asm is refused
	for (Function &g : M)
		for (Instruction &in : make_early_inc_range(instructions(g)))
			if (auto *ci = dyn_cast<CallInst>(&in))
				if (auto *ia = dyn_cast<InlineAsm>(ci->getCalledOperand())) {
					if (!ia->getAsmString().empty() || ci->arg_size())
						throw Unsupported("inline assembly");
					ci->eraseFromParent();
				}

	LoopAnalysisManager LAM;
	FunctionAnalysisManager FAM;
	CGSCCAnalysisManager CGAM;
	ModuleAnalysisManager MAM;
	PassBuilder PB;
	PB.registerModuleAnalyses(MAM);
	PB.registerCGSCCAnalyses(CGAM);
	PB.registerFunctionAnalyses(FAM);
	PB.registerLoopAnalyses(LAM);
	PB.crossRegisterProxies(LAM, FAM, CGAM, MAM);
	{
		ModulePassManager MPM;
		MPM.addPass(AlwaysInlinerPass(false));
		MPM.run(M, MAM);
	}
	for (Instruction &in : instructions(F))
		if (auto *ci = dyn_cast<CallInst>(&in)) {
			Function *callee = ci->getCalledFunction();
			if (!callee)
				throw Unsupported("indirect calls (function pointers, T4)");
			if (!callee->isDeclaration())
				throw Unsupported("call to '" + callee->getName().str() + "' that cannot be inlined (recursion?)");
		}
	{
		FunctionPassManager FPM;
		FPM.addPass(SROAPass(SROAOptions::ModifyCFG));
		FPM.addPass(LowerSwitchPass());
		FPM.run(F, FAM);
	}
	unifyReturns(F);
	{
		FunctionPassManager FPM;
		FPM.addPass(FixIrreduciblePass());
		FPM.addPass(UnifyLoopExitsPass());
		FPM.addPass(LoopSimplifyPass());
		FPM.addPass(StructurizeCFGPass(false));
		FPM.run(F, FAM);
	}
	// a latch of its own per loop, holding only the back edge
	{
		DominatorTree DT(F);
		LoopInfo LI(DT);
		auto loops = LI.getLoopsInPreorder();
		for (Loop *L : loops) {
			BasicBlock *latch = L->getLoopLatch();
			if (!latch)
				throw Unsupported("a loop without a single latch after structurization");
			if (latch == L->getHeader() || latch->size() > 1 || !isa<BranchInst>(latch->getTerminator()) ||
			    cast<BranchInst>(latch->getTerminator())->isConditional() || latch->getSinglePredecessor() == nullptr) {
				// split the back edge: the old latch keeps its code, the new one only branches back
				SplitEdge(latch, L->getHeader(), nullptr, nullptr, nullptr, "ana.latch");
			}
		}
	}
	removeUnreachableBlocks(F);
	std::vector<Function *> dead;
	for (Function &g : M)
		if (&g != &F && !g.isDeclaration())
			dead.push_back(&g);
	for (Function *g : dead) {
		g->replaceAllUsesWith(PoisonValue::get(g->getType()));
		g->eraseFromParent();
	}
}

// bytes of a constant initializer, laid out by the module's data layout
static void serialize(const DataLayout &DL, Constant *c, uint8_t *out)
{
	Type *t = c->getType();
	if (isa<ConstantAggregateZero>(c) || isa<UndefValue>(c) || isa<ConstantPointerNull>(c))
		return; // already zero
	if (auto *ci = dyn_cast<ConstantInt>(c)) {
		uint64_t v = ci->getZExtValue();
		memcpy(out, &v, DL.getTypeStoreSize(t));
		return;
	}
	if (auto *cf = dyn_cast<ConstantFP>(c)) {
		uint64_t v = cf->getValueAPF().bitcastToAPInt().getZExtValue();
		memcpy(out, &v, DL.getTypeStoreSize(t));
		return;
	}
	if (auto *cds = dyn_cast<ConstantDataSequential>(c)) {
		uint64_t es = DL.getTypeAllocSize(cds->getElementType());
		for (unsigned i = 0; i < cds->getNumElements(); i++)
			serialize(DL, cds->getElementAsConstant(i), out + i * es);
		return;
	}
	if (auto *st = dyn_cast<StructType>(t)) {
		const StructLayout *sl = DL.getStructLayout(st);
		for (unsigned i = 0; i < c->getNumOperands(); i++)
			serialize(DL, cast<Constant>(c->getOperand(i)), out + sl->getElementOffset(i));
		return;
	}
	if (isa<ConstantArray>(c) || isa<ConstantVector>(c)) {
		Type *et = isa<ArrayType>(t) ? t->getArrayElementType() : cast<VectorType>(t)->getElementType();
		uint64_t es = DL.getTypeAllocSize(et);
		for (unsigned i = 0; i < c->getNumOperands(); i++)
			serialize(DL, cast<Constant>(c->getOperand(i)), out + i * es);
		return;
	}
	throw Unsupported("program-scope constant initializer that is not plain data");
}

void Translator::scan()
{
	// texture arrays passed byval (a thread pointer to [N x ptr addrspace(1)]): their handles live in thread memory
	for (unsigned i = 0; i < F.arg_size(); i++)
		if (roles[i].role == "air.texture" && F.getArg(i)->getType()->isPointerTy() &&
		    F.getArg(i)->getType()->getPointerAddressSpace() == 0 && F.getArg(i)->hasByValAttr()) {
			uint64_t n = DL.getTypeAllocSize(F.getArg(i)->getParamByValType());
			privBytes = (privBytes + 7) & ~7u;
			byvalOff[F.getArg(i)] = privBytes;
			privBytes += (uint32_t)n;
		}
	for (unsigned i = 0; i < F.arg_size(); i++) {
		const ArgRole &r = roles[i];
		if (r.role != "air.buffer" && r.role != "air.indirect_buffer")
			continue;
		auto *pt = dyn_cast<PointerType>(F.getArg(i)->getType());
		if (!pt)
			throw Unsupported("malformed AIR: a buffer argument that is not a pointer");
		unsigned as = r.has("air.address_space") ? (unsigned)mdIntP(r.keys.at("air.address_space")[0]) : pt->getAddressSpace();
		if (as != pt->getAddressSpace())
			throw Unsupported("malformed AIR: buffer address space disagrees with its pointer");
		if (!r.has("air.location_index"))
			throw Unsupported("malformed AIR: buffer without air.location_index");
		uint32_t slot = (uint32_t)mdIntP(r.keys.at("air.location_index")[0]);
		auto str = [&](const char *k) { return r.has(k) ? mdString(r.keys.at(k)[0]) : std::string(); };
		auto num = [&](const char *k) { return r.has(k) ? (uint32_t)mdIntP(r.keys.at(k)[0]) : 0u; };
		if (as == 3) {
			if (slot >= ANA_MAX_TG_ARGS)
				throw Unsupported("threadgroup slot " + std::to_string(slot));
			ThreadgroupArg ta;
			ta.index = slot;
			ta.typeAlign = num("air.arg_type_align_size");
			ta.typeSize = num("air.arg_type_size");
			ta.unused = r.has("air.arg_unused");
			ta.typeName = str("air.arg_type_name");
			ta.argName = str("air.arg_name");
			info.threadgroupArgs.push_back(ta);
			needTg = true;
			continue;
		}
		if (as != 1 && as != 2)
			throw Unsupported("buffer in address space " + std::to_string(as));
		if (slot >= ANA_MAX_BUFFERS)
			throw Unsupported("buffer slot " + std::to_string(slot));
		BufferArg ba;
		ba.index = slot;
		ba.addressSpace = as;
		ba.read = r.has("air.read") || r.has("air.read_write") || as == 2;
		ba.write = r.has("air.write") || r.has("air.read_write");
		ba.unused = r.has("air.arg_unused");
		ba.typeSize = num("air.arg_type_size");
		ba.typeAlign = num("air.arg_type_align_size");
		ba.bufferSize = num("air.buffer_size");
		ba.typeName = str("air.arg_type_name");
		ba.argName = str("air.arg_name");
		info.buffers.push_back(ba);
	}

	std::set<GlobalVariable *> globals;
	for (Instruction &in : instructions(F)) {
		if (auto *a = dyn_cast<AllocaInst>(&in)) {
			auto sz = a->getAllocationSize(DL);
			if (!sz || sz->isScalable())
				throw Unsupported("dynamic stack allocation");
			uint32_t al = std::max<uint32_t>(4, (uint32_t)a->getAlign().value());
			privBytes = (privBytes + al - 1) / al * al;
			allocaOff[a] = privBytes;
			privBytes += (uint32_t)sz->getFixedValue();
			if (privBytes > 64 * 1024)
				throw Unsupported("more than 64 KiB of thread-private memory");
		}
		for (Use &u : in.operands()) {
			Value *v = u.get();
			std::vector<Value *> work{v};
			while (!work.empty()) {
				Value *w = work.back();
				work.pop_back();
				if (auto *g = dyn_cast<GlobalVariable>(w))
					globals.insert(g);
				else if (auto *ce = dyn_cast<ConstantExpr>(w))
					for (Use &o : ce->operands())
						work.push_back(o.get());
			}
		}
		if (auto *ci = dyn_cast<CallInst>(&in))
			if (Function *f = ci->getCalledFunction()) {
				StringRef n = f->getName();
				if (n.starts_with("air.wg.barrier") || n.starts_with("air.mem_barrier"))
					info.usesBarrier = true;
				if (n.starts_with("air.simd") || n.starts_with("air.quad"))
					info.usesSimdgroup = true;
				if (n.starts_with("air.atomic"))
					info.usesAtomics = true;
			}
	}
	// deterministic order: by name, then by position in the module
	std::vector<GlobalVariable *> ordered;
	for (GlobalVariable &g : M.globals())
		if (globals.count(&g))
			ordered.push_back(&g);
	uint32_t constBytes = 0;
	collectSamplerStates(); // constexpr samplers are handles, not data (textures.cpp)
	for (GlobalVariable *g : ordered) {
		if (constSamplerIdx.count(g))
			continue;
		unsigned as = g->getAddressSpace();
		uint64_t size = DL.getTypeAllocSize(g->getValueType());
		uint32_t al = std::max<uint32_t>(4, (uint32_t)g->getAlign().valueOrOne().value());
		if (as == 3) {
			staticTgBytes = (staticTgBytes + al - 1) / al * al;
			tgGlobalOff[g] = staticTgBytes;
			staticTgBytes += (uint32_t)size;
			needTg = true;
		} else if (as == 2) {
			if (!g->hasInitializer())
				throw Unsupported("constant global '" + g->getName().str() + "' without an initializer");
			constBytes = (constBytes + al - 1) / al * al;
			constGlobalOff[g] = constBytes;
			info.constantData.resize(constBytes + size, 0);
			serialize(DL, g->getInitializer(), info.constantData.data() + constBytes);
			constBytes += (uint32_t)size;
		} else
			throw Unsupported("program-scope variable '" + g->getName().str() + "' in address space " + std::to_string(as));
	}
	info.staticThreadgroupBytes = staticTgBytes;
	if (info.usesSimdgroup && opt.subgroupSize != 32) {
		info.simdEmulated = true;
		needTg = true;
	}
}

Id Translator::globalAddress(GlobalVariable *g)
{
	auto t = tgGlobalOff.find(g);
	if (t != tgGlobalOff.end())
		return b.cU32(t->second);
	auto c = constGlobalOff.find(g);
	if (c != constGlobalOff.end())
		return b.op(spv::OpIAdd, tU64, {constAddr, b.cU64(c->second)});
	throw Unsupported("global '" + g->getName().str() + "'");
}

} // namespace air2spv
