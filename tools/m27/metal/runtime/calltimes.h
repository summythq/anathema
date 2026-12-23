// SPDX-License-Identifier: MIT
// calltimes.h: debug (plist CallTimes = 1, with FrameTimes): how much of a command buffer's life between its creation
// and its commit is spent inside this layer's methods, and how much in the caller's own code.
#pragma once
#include <cstdint>

struct AnaCallThread;
extern bool gCallTimes, gLogCalls; // plist CallTimes; environment ANATHEMA_METAL_CALLS

// a thread's state when a command buffer is made on it
struct AnaCallMark {
	AnaCallThread *t = nullptr;
	uint64_t in = 0;
	uint32_t calls = 0;
};
// what happened on that thread until the commit: time inside our methods (outermost calls only), how many outermost
// calls, the largest stretch outside them and how long before its end a command buffer had last completed
struct AnaCallSpan {
	double in = 0, gap = 0, gapAfterDone = -1;
	uint32_t calls = 0;
	bool otherThread = false;
};

AnaCallMark anaCallMark();
AnaCallSpan anaCallSpan(const AnaCallMark &m);
void anaCallDone(); // a command buffer is complete, its handlers are told now
void anaCallReport(double seconds); // logs the entry points that took the most time since the last report

// a named step inside the layer (a Vulkan call, a lock), timed on every thread while CallTimes is on: ANA_STEP("name")
int anaStepId(const char *name);
void anaStepAdd(int id, uint64_t t0);
uint64_t anaStepNow();
struct AnaStepTimer {
	int id;
	uint64_t t0;
	explicit AnaStepTimer(int i) : id(i), t0(gCallTimes ? anaStepNow() : 0) {}
	~AnaStepTimer() { if (t0) anaStepAdd(id, t0); }
};
#define ANA_STEP_CAT2(a, b) a##b
#define ANA_STEP_CAT(a, b) ANA_STEP_CAT2(a, b)
#define ANA_STEP(name) \
	static const int ANA_STEP_CAT(anaStepId_, __LINE__) = anaStepId(name); \
	AnaStepTimer ANA_STEP_CAT(anaStep_, __LINE__)(ANA_STEP_CAT(anaStepId_, __LINE__))
