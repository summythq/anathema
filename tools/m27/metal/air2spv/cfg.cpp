// SPDX-License-Identifier: MIT
// cfg.cpp: structured control flow out of the CFG passes.cpp prepared (spec 03 §1.6). Blocks go out in reverse
// post-order (dominators first). Each loop header gets OpLoopMerge(its single exit, its dedicated latch). Any other
// conditional branch gets OpSelectionMerge at its immediate post-dominator, unless it only leaves the innermost
// loop (break / continue), or that post-dominator lies outside the loop; then the in-loop target is the merge.
#include "internal.h"

#include <llvm/ADT/PostOrderIterator.h>
#include <llvm/Analysis/LoopInfo.h>
#include <llvm/Analysis/PostDominators.h>
#include <llvm/IR/CFG.h>
#include <llvm/IR/Dominators.h>

using namespace llvm;

namespace air2spv {

void Translator::emitBlocks()
{
	DominatorTree DT(F);
	PostDominatorTree PDT(F);
	LoopInfo LI(DT);

	ReversePostOrderTraversal<Function *> rpo(&F);
	for (BasicBlock *bb : rpo) {
		Id lab = labels.at(bb);
		b.label(lab);
		curLabel = lab;
		Loop *HL = LI.getLoopFor(bb);
		bool isHeader = HL && HL->getHeader() == bb;
		bool merged = false;
		for (Instruction &in : *bb) {
			if (auto *phi = dyn_cast<PHINode>(&in)) {
				Id id = b.newId();
				size_t at = b.opDeferred(spv::OpPhi, mapType(phi->getType()), id, 2 * phi->getNumIncomingValues());
				vals[phi] = id;
				phis.push_back({phi, at});
				continue;
			}
			if (isHeader && !merged) {
				// the loop header block holds only phis and the loop merge; the header's code follows in a block
				// of its own, so that splitting it (grid guards) never moves OpLoopMerge away from the back edge
				BasicBlock *exit = HL->getUniqueExitBlock(), *latch = HL->getLoopLatch();
				if (!exit || !latch)
					throw Unsupported("a loop with several exits or latches after structurization");
				Id body = b.newId();
				b.opNoResult(spv::OpLoopMerge, {labels.at(exit), labels.at(latch), spv::LoopControlMaskNone});
				b.opNoResult(spv::OpBranch, {body});
				b.label(body);
				curLabel = body;
				merged = true;
			}
			if (in.isTerminator())
				break;
			Id r = instruction(&in);
			if (r)
				vals[&in] = r;
		}
		// a phi of the next block may take a global's address from here: its arithmetic must stand in this block
		for (BasicBlock *next : successors(bb))
			for (PHINode &phi : next->phis()) {
				Value *in = phi.getIncomingValueForBlock(bb);
				if ((isa<ConstantExpr>(in) || isa<GlobalVariable>(in)) && !edgeVals.count({bb, in}))
					edgeVals[{bb, in}] = value(in);
			}
		Instruction *term = bb->getTerminator();
		exitLabel[bb] = curLabel;
		Loop *L = LI.getLoopFor(bb);
		if (isa<ReturnInst>(term)) {
			if (stage == Stage::Kernel && cast<ReturnInst>(term)->getReturnValue())
				throw Unsupported("a kernel that returns a value");
			if (stage != Stage::Kernel)
				emitReturn(cast<ReturnInst>(term)->getReturnValue()); // graphics.cpp
			b.opNoResult(spv::OpReturn, {});
		} else if (isa<UnreachableInst>(term)) {
			b.opNoResult(spv::OpUnreachable, {});
		} else if (auto *br = dyn_cast<BranchInst>(term)) {
			if (br->isUnconditional()) {
				b.opNoResult(spv::OpBranch, {labels.at(br->getSuccessor(0))});
			} else {
				BasicBlock *t = br->getSuccessor(0), *f = br->getSuccessor(1);
				bool backEdge = L && L->getLoopLatch() == bb;
				if (!backEdge) {
					// break and continue edges of the innermost loop need no construct of their own
					auto leaves = [&](BasicBlock *s) { return L && (!L->contains(s) || s == L->getLoopLatch()); };
					BasicBlock *merge = nullptr;
					if (leaves(t) && !leaves(f))
						merge = f;
					else if (leaves(f) && !leaves(t))
						merge = t;
					else if (leaves(t) && leaves(f) && t != f) {
						// break or continue: a selection construct may not merge at the continue target, so the
						// break goes through a block of its own inside a selection whose merge block continues
						BasicBlock *brk = L->contains(t) ? f : t, *cont = L->contains(t) ? t : f;
						Id lb = b.newId(), m = b.newId();
						b.opNoResult(spv::OpSelectionMerge, {m, spv::SelectionControlMaskNone});
						Id cond = value(br->getCondition());
						b.opNoResult(spv::OpBranchConditional, {cond, brk == t ? lb : m, brk == t ? m : lb});
						b.label(lb);
						b.opNoResult(spv::OpBranch, {labels.at(brk)});
						b.label(m);
						b.opNoResult(spv::OpBranch, {labels.at(cont)});
						edgeLabel[{bb, brk}] = lb;
						edgeLabel[{bb, cont}] = m;
						continue;
					} else if (!leaves(t) && !leaves(f)) {
						auto *n = PDT.getNode(bb)->getIDom();
						merge = n ? n->getBlock() : nullptr;
						if (!merge || (L && (!L->contains(merge) || merge == L->getLoopLatch())))
							merge = nullptr;
						if (!merge && L)
							merge = L->getLoopLatch();
						if (!merge)
							throw Unsupported("a branch whose paths never meet (unstructured)");
					}
					if (merge)
						b.opNoResult(spv::OpSelectionMerge, {labels.at(merge), spv::SelectionControlMaskNone});
				}
				b.opNoResult(spv::OpBranchConditional, {value(br->getCondition()), labels.at(t), labels.at(f)});
			}
		} else
			throw Unsupported(std::string("terminator ") + term->getOpcodeName());
	}
	// blocks the traversal never reached (unreachable code) are left out; their labels must not be referenced
}

} // namespace air2spv
