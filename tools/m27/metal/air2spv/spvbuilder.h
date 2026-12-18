// SPDX-License-Identifier: MIT
// spvbuilder.h: a small SPIR-V module writer. Types and constants are deduplicated so the same input always gives
// the same words (spec 03 §1.4: determinism); nothing here iterates a hash map into the output.
#pragma once
#include <cstdint>
#include <map>
#include <string>
#include <vector>
#define SPV_ENABLE_UTILITY_CODE
#include <spirv/unified1/spirv.hpp>

namespace air2spv {

using Id = uint32_t;
using Words = std::vector<uint32_t>;

class SpvBuilder {
public:
	Id newId() { return next++; }
	Id bound() const { return next; }

	// ---- module-level sections
	void capability(spv::Capability c);
	void extension(const std::string &name);
	Id glsl450();
	void name(Id id, const std::string &n);
	void decorate(Id id, spv::Decoration d, std::initializer_list<uint32_t> lits = {});
	void memberDecorate(Id type, uint32_t member, spv::Decoration d, std::initializer_list<uint32_t> lits = {});
	void entryPoint(spv::ExecutionModel m, Id fn, const std::string &n, const std::vector<Id> &interface);
	void executionMode(Id fn, spv::ExecutionMode m, std::initializer_list<uint32_t> lits = {});

	// ---- types (deduplicated)
	Id tVoid();
	Id tBool();
	Id tInt(unsigned width, bool sign = false);
	Id tFloat(unsigned width);
	Id tVec(Id comp, unsigned n);
	Id tArray(Id elem, Id lengthConst);
	Id tRuntimeArray(Id elem, uint32_t stride);
	Id tStruct(const std::vector<Id> &members, const std::string &key = "");
	Id tPtr(spv::StorageClass sc, Id pointee);
	Id tFn(Id ret, const std::vector<Id> &params);
	// images: depth 0/1, sampled 1 (sampled image) or 2 (storage image), format Unknown
	Id tImage(Id sampledType, spv::Dim dim, unsigned depth, bool arrayed, bool ms, unsigned sampled);
	Id tSampler();
	Id tSampledImage(Id image);
	bool isFloatType(Id t) const;
	unsigned scalarWidth(Id t) const; // 0 if not an int/float scalar or vector of them

	// ---- constants (deduplicated)
	Id cBool(bool v);
	Id cInt(Id type, uint64_t v);
	Id cU32(uint32_t v) { return cInt(tInt(32), v); }
	Id cU64(uint64_t v) { return cInt(tInt(64), v); }
	Id cFloatBits(Id type, uint64_t bits);
	Id cNull(Id type);
	Id cComposite(Id type, const std::vector<Id> &parts);
	Id cSpec(Id type, uint32_t value, uint32_t specId);
	Id cSpecComposite(Id type, const std::vector<Id> &parts);
	Id cSpecOp(Id type, spv::Op op, const std::vector<Id> &operands);
	Id cUndef(Id type);

	// ---- globals
	Id variable(Id ptrType, spv::StorageClass sc, Id init = 0);

	// ---- functions: one function body at a time
	void beginFunction(Id fnId, Id retType, Id fnType);
	Id param(Id type);
	void label(Id id);
	void endFunction();
	// an instruction with a result (type, result id first) or without
	Id op(spv::Op o, Id type, const std::vector<uint32_t> &operands);
	void opNoResult(spv::Op o, const std::vector<uint32_t> &operands);
	// position-addressed instructions, for operands only known later (OpPhi)
	size_t opDeferred(spv::Op o, Id type, Id result, size_t nOperands);
	void patch(size_t at, size_t operand, uint32_t value) { fnBody[at + 3 + operand] = value; }
	// an instruction whose result id was chosen beforehand
	void opWithId(spv::Op o, Id type, Id result, const std::vector<uint32_t> &operands);
	// variables of the function go to its first block
	Id localVariable(Id ptrType, Id init = 0);

	Words finish(uint32_t version = 0x00010500);

private:
	static void emit(Words &w, spv::Op op, const std::vector<uint32_t> &operands);
	static void pushString(std::vector<uint32_t> &w, const std::string &s);
	Id typeKey(const std::string &key, const std::vector<uint32_t> &inst, spv::Op op);

	Id next = 1;
	Id glslId = 0;
	std::vector<spv::Capability> caps;
	std::vector<std::string> exts;
	Words extImports, entries, modes, debug, annotations, globals, functions;
	std::map<std::string, Id> typeCache, constCache;
	std::map<Id, std::pair<char, unsigned>> typeInfo; // 'i','f','v' -> width (vector: of its component)
	Words fnHeader, fnVars, fnBody;
	bool inFunction = false, firstLabelSeen = false;
};

} // namespace air2spv
