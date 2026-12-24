// SPDX-License-Identifier: MIT
#include "spvbuilder.h"
#include <algorithm>
#include <cstring>

namespace air2spv {

void SpvBuilder::emit(Words &w, spv::Op op, const std::vector<uint32_t> &operands)
{
	w.push_back(((uint32_t)(operands.size() + 1) << 16) | (uint32_t)op);
	w.insert(w.end(), operands.begin(), operands.end());
}

void SpvBuilder::pushString(std::vector<uint32_t> &w, const std::string &s)
{
	size_t n = s.size() / 4 + 1;
	size_t at = w.size();
	w.resize(at + n, 0);
	memcpy(&w[at], s.data(), s.size());
}

void SpvBuilder::capability(spv::Capability c)
{
	if (std::find(caps.begin(), caps.end(), c) == caps.end())
		caps.push_back(c);
}

void SpvBuilder::extension(const std::string &n)
{
	if (std::find(exts.begin(), exts.end(), n) == exts.end())
		exts.push_back(n);
}

Id SpvBuilder::glsl450()
{
	if (!glslId) {
		glslId = newId();
		std::vector<uint32_t> ops{glslId};
		pushString(ops, "GLSL.std.450");
		emit(extImports, spv::OpExtInstImport, ops);
	}
	return glslId;
}

void SpvBuilder::name(Id id, const std::string &n)
{
	std::vector<uint32_t> ops{id};
	pushString(ops, n);
	emit(debug, spv::OpName, ops);
}

void SpvBuilder::decorate(Id id, spv::Decoration d, std::initializer_list<uint32_t> lits)
{
	std::vector<uint32_t> ops{id, (uint32_t)d};
	ops.insert(ops.end(), lits.begin(), lits.end());
	emit(annotations, spv::OpDecorate, ops);
}

void SpvBuilder::memberDecorate(Id type, uint32_t member, spv::Decoration d, std::initializer_list<uint32_t> lits)
{
	std::vector<uint32_t> ops{type, member, (uint32_t)d};
	ops.insert(ops.end(), lits.begin(), lits.end());
	emit(annotations, spv::OpMemberDecorate, ops);
}

void SpvBuilder::entryPoint(spv::ExecutionModel m, Id fn, const std::string &n, const std::vector<Id> &interface)
{
	std::vector<uint32_t> ops{(uint32_t)m, fn};
	pushString(ops, n);
	ops.insert(ops.end(), interface.begin(), interface.end());
	emit(entries, spv::OpEntryPoint, ops);
}

void SpvBuilder::executionMode(Id fn, spv::ExecutionMode m, std::initializer_list<uint32_t> lits)
{
	std::vector<uint32_t> ops{fn, (uint32_t)m};
	ops.insert(ops.end(), lits.begin(), lits.end());
	emit(modes, spv::OpExecutionMode, ops);
}

Id SpvBuilder::typeKey(const std::string &key, const std::vector<uint32_t> &inst, spv::Op op)
{
	auto it = typeCache.find(key);
	if (it != typeCache.end())
		return it->second;
	Id id = newId();
	std::vector<uint32_t> ops{id};
	ops.insert(ops.end(), inst.begin(), inst.end());
	emit(globals, op, ops);
	typeCache[key] = id;
	return id;
}

Id SpvBuilder::tVoid() { return typeKey("void", {}, spv::OpTypeVoid); }
Id SpvBuilder::tBool() { return typeKey("bool", {}, spv::OpTypeBool); }

Id SpvBuilder::tInt(unsigned w, bool sign)
{
	if (w == 8) capability(spv::CapabilityInt8);
	if (w == 16) capability(spv::CapabilityInt16);
	if (w == 64) capability(spv::CapabilityInt64);
	Id id = typeKey("i" + std::to_string(w) + (sign ? "s" : "u"), {w, sign ? 1u : 0u}, spv::OpTypeInt);
	typeInfo[id] = {'i', w};
	return id;
}

Id SpvBuilder::tFloat(unsigned w)
{
	if (w == 16) capability(spv::CapabilityFloat16);
	if (w == 64) capability(spv::CapabilityFloat64);
	Id id = typeKey("f" + std::to_string(w), {w}, spv::OpTypeFloat);
	typeInfo[id] = {'f', w};
	return id;
}

Id SpvBuilder::tVec(Id comp, unsigned n)
{
	Id id = typeKey("v" + std::to_string(comp) + "x" + std::to_string(n), {comp, n}, spv::OpTypeVector);
	auto it = typeInfo.find(comp);
	if (it != typeInfo.end())
		typeInfo[id] = {it->second.first == 'f' ? 'F' : 'I', it->second.second};
	return id;
}

bool SpvBuilder::isFloatType(Id t) const
{
	auto it = typeInfo.find(t);
	return it != typeInfo.end() && (it->second.first == 'f' || it->second.first == 'F');
}

unsigned SpvBuilder::scalarWidth(Id t) const
{
	auto it = typeInfo.find(t);
	return it == typeInfo.end() ? 0 : it->second.second;
}

Id SpvBuilder::tArray(Id elem, Id len)
{
	return typeKey("a" + std::to_string(elem) + "x" + std::to_string(len), {elem, len}, spv::OpTypeArray);
}

Id SpvBuilder::tRuntimeArray(Id elem, uint32_t stride)
{
	std::string key = "ra" + std::to_string(elem) + "s" + std::to_string(stride);
	bool had = typeCache.count(key);
	Id id = typeKey(key, {elem}, spv::OpTypeRuntimeArray);
	if (!had && stride)
		decorate(id, spv::DecorationArrayStride, {stride});
	return id;
}

Id SpvBuilder::tStruct(const std::vector<Id> &members, const std::string &key)
{
	std::string k = "s" + key + ":";
	for (Id m : members)
		k += std::to_string(m) + ",";
	return typeKey(k, members, spv::OpTypeStruct);
}

Id SpvBuilder::tPtr(spv::StorageClass sc, Id pointee)
{
	return typeKey("p" + std::to_string((int)sc) + ":" + std::to_string(pointee), {(uint32_t)sc, pointee},
	               spv::OpTypePointer);
}

Id SpvBuilder::tImage(Id sampledType, spv::Dim dim, unsigned depth, bool arrayed, bool ms, unsigned sampled)
{
	std::string k = "img" + std::to_string(sampledType) + ":" + std::to_string((int)dim) + ":" + std::to_string(depth) + ":" +
	                std::to_string(arrayed) + ":" + std::to_string(ms) + ":" + std::to_string(sampled);
	return typeKey(k, {sampledType, (uint32_t)dim, depth, arrayed ? 1u : 0u, ms ? 1u : 0u, sampled, (uint32_t)spv::ImageFormatUnknown},
	               spv::OpTypeImage);
}

Id SpvBuilder::tSampler() { return typeKey("sampler", {}, spv::OpTypeSampler); }

Id SpvBuilder::tSampledImage(Id image) { return typeKey("si" + std::to_string(image), {image}, spv::OpTypeSampledImage); }

Id SpvBuilder::tFn(Id ret, const std::vector<Id> &params)
{
	std::string k = "fn" + std::to_string(ret) + "(";
	std::vector<uint32_t> ops{ret};
	for (Id p : params) {
		k += std::to_string(p) + ",";
		ops.push_back(p);
	}
	return typeKey(k, ops, spv::OpTypeFunction);
}

Id SpvBuilder::cBool(bool v)
{
	std::string k = v ? "ctrue" : "cfalse";
	auto it = constCache.find(k);
	if (it != constCache.end())
		return it->second;
	Id t = tBool(), id = newId();
	emit(globals, v ? spv::OpConstantTrue : spv::OpConstantFalse, {t, id});
	constCache[k] = id;
	return id;
}

Id SpvBuilder::cInt(Id type, uint64_t v)
{
	unsigned w = scalarWidth(type);
	if (w < 64)
		v &= (1ull << w) - 1;
	std::string k = "ci" + std::to_string(type) + ":" + std::to_string(v);
	auto it = constCache.find(k);
	if (it != constCache.end())
		return it->second;
	Id id = newId();
	std::vector<uint32_t> ops{type, id, (uint32_t)v};
	if (w == 64)
		ops.push_back((uint32_t)(v >> 32));
	emit(globals, spv::OpConstant, ops);
	constCache[k] = id;
	return id;
}

Id SpvBuilder::cFloatBits(Id type, uint64_t bits)
{
	std::string k = "cf" + std::to_string(type) + ":" + std::to_string(bits);
	auto it = constCache.find(k);
	if (it != constCache.end())
		return it->second;
	Id id = newId();
	std::vector<uint32_t> ops{type, id, (uint32_t)bits};
	if (scalarWidth(type) == 64)
		ops.push_back((uint32_t)(bits >> 32));
	emit(globals, spv::OpConstant, ops);
	constCache[k] = id;
	return id;
}

Id SpvBuilder::cNull(Id type)
{
	std::string k = "cn" + std::to_string(type);
	auto it = constCache.find(k);
	if (it != constCache.end())
		return it->second;
	Id id = newId();
	emit(globals, spv::OpConstantNull, {type, id});
	constCache[k] = id;
	return id;
}

Id SpvBuilder::cUndef(Id type)
{
	std::string k = "cu" + std::to_string(type);
	auto it = constCache.find(k);
	if (it != constCache.end())
		return it->second;
	Id id = newId();
	emit(globals, spv::OpUndef, {type, id});
	constCache[k] = id;
	return id;
}

Id SpvBuilder::cComposite(Id type, const std::vector<Id> &parts)
{
	std::string k = "cc" + std::to_string(type) + ":";
	for (Id p : parts)
		k += std::to_string(p) + ",";
	auto it = constCache.find(k);
	if (it != constCache.end())
		return it->second;
	Id id = newId();
	std::vector<uint32_t> ops{type, id};
	ops.insert(ops.end(), parts.begin(), parts.end());
	emit(globals, spv::OpConstantComposite, ops);
	constCache[k] = id;
	return id;
}

Id SpvBuilder::cSpec(Id type, uint32_t value, uint32_t specId)
{
	Id id = newId();
	emit(globals, spv::OpSpecConstant, {type, id, value});
	decorate(id, spv::DecorationSpecId, {specId});
	return id;
}

Id SpvBuilder::cSpecComposite(Id type, const std::vector<Id> &parts)
{
	Id id = newId();
	std::vector<uint32_t> ops{type, id};
	ops.insert(ops.end(), parts.begin(), parts.end());
	emit(globals, spv::OpSpecConstantComposite, ops);
	return id;
}

Id SpvBuilder::cSpecOp(Id type, spv::Op o, const std::vector<Id> &operands)
{
	Id id = newId();
	std::vector<uint32_t> ops{type, id, (uint32_t)o};
	ops.insert(ops.end(), operands.begin(), operands.end());
	emit(globals, spv::OpSpecConstantOp, ops);
	return id;
}

Id SpvBuilder::variable(Id ptrType, spv::StorageClass sc, Id init)
{
	Id id = newId();
	std::vector<uint32_t> ops{ptrType, id, (uint32_t)sc};
	if (init)
		ops.push_back(init);
	emit(globals, spv::OpVariable, ops);
	return id;
}

void SpvBuilder::beginFunction(Id fnId, Id retType, Id fnType)
{
	fnHeader.clear();
	fnVars.clear();
	fnBody.clear();
	inFunction = true;
	firstLabelSeen = false;
	emit(fnHeader, spv::OpFunction, {retType, fnId, (uint32_t)spv::FunctionControlMaskNone, fnType});
}

Id SpvBuilder::param(Id type)
{
	Id id = newId();
	emit(fnHeader, spv::OpFunctionParameter, {type, id});
	return id;
}

void SpvBuilder::label(Id id)
{
	if (!firstLabelSeen) {
		emit(fnHeader, spv::OpLabel, {id});
		firstLabelSeen = true;
		return;
	}
	emit(fnBody, spv::OpLabel, {id});
}

Id SpvBuilder::localVariable(Id ptrType, Id init)
{
	Id id = newId();
	std::vector<uint32_t> ops{ptrType, id, (uint32_t)spv::StorageClassFunction};
	if (init)
		ops.push_back(init);
	emit(fnVars, spv::OpVariable, ops);
	return id;
}

Id SpvBuilder::op(spv::Op o, Id type, const std::vector<uint32_t> &operands)
{
	Id id = newId();
	std::vector<uint32_t> ops{type, id};
	ops.insert(ops.end(), operands.begin(), operands.end());
	emit(fnBody, o, ops);
	return id;
}

size_t SpvBuilder::opDeferred(spv::Op o, Id type, Id result, size_t n)
{
	size_t at = fnBody.size();
	std::vector<uint32_t> ops(n + 2, 0);
	ops[0] = type;
	ops[1] = result;
	emit(fnBody, o, ops);
	return at;
}

void SpvBuilder::opWithId(spv::Op o, Id type, Id result, const std::vector<uint32_t> &operands)
{
	std::vector<uint32_t> ops{type, result};
	ops.insert(ops.end(), operands.begin(), operands.end());
	emit(fnBody, o, ops);
}

void SpvBuilder::opNoResult(spv::Op o, const std::vector<uint32_t> &operands) { emit(fnBody, o, operands); }

void SpvBuilder::endFunction()
{
	emit(fnBody, spv::OpFunctionEnd, {});
	functions.insert(functions.end(), fnHeader.begin(), fnHeader.end());
	functions.insert(functions.end(), fnVars.begin(), fnVars.end());
	functions.insert(functions.end(), fnBody.begin(), fnBody.end());
	inFunction = false;
}

Words SpvBuilder::finish(uint32_t version)
{
	Words w{spv::MagicNumber, version, 0x414e4100 /* generator: "ANA" */, next, 0};
	for (auto c : caps)
		emit(w, spv::OpCapability, {(uint32_t)c});
	for (auto &e : exts) {
		std::vector<uint32_t> ops;
		pushString(ops, e);
		emit(w, spv::OpExtension, ops);
	}
	w.insert(w.end(), extImports.begin(), extImports.end());
	emit(w, spv::OpMemoryModel, {(uint32_t)spv::AddressingModelPhysicalStorageBuffer64, (uint32_t)spv::MemoryModelVulkan});
	w.insert(w.end(), entries.begin(), entries.end());
	w.insert(w.end(), modes.begin(), modes.end());
	w.insert(w.end(), debug.begin(), debug.end());
	w.insert(w.end(), annotations.begin(), annotations.end());
	w.insert(w.end(), globals.begin(), globals.end());
	w.insert(w.end(), functions.begin(), functions.end());
	w[3] = next;
	return w;
}

} // namespace air2spv
