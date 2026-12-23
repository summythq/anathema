// irqguard.h: is the card's interrupt stuck?
//
// An interrupt that finds nothing to do is normal with MSI: the handler reads everything that is pending, so an event that
// comes while it works is served at once, and its own message then finds nothing. With many short submissions that happens
// thousands of times a second. The guard used to count only those, and switched the interrupt off for good at 2000 in a
// second (seen by destinal on an RTX 3050 Ti in a VM). A line that is really stuck looks different: nearly every call finds
// nothing. So it takes both, and the interrupt comes back after a pause.
// Only arithmetic: tools/blankcheck.cpp runs it on the build machine. On the interrupt's thread only.
// SPDX-License-Identifier: MIT
#pragma once
#include <stdint.h>

struct IrqGuard {
    enum { MANY = 2000, TIMES = 8 };    // in one second: empty calls, and how many of them for each that had work
    uint64_t windowAt;
    uint32_t ours, empty;               // in this second
    uint64_t allOurs, allEmpty;
    uint32_t worstOurs, worstEmpty;     // the second with the most empty calls
    uint32_t old;                       // seconds in which the old rule would have switched the interrupt off
    bool oldSaid;
    uint32_t storms;
    bool off;
    uint64_t onAt;                      // while off: when to try again

    // One call of the handler. true: switch the interrupt off now.
    bool seen(bool hadWork, uint64_t now)
    {
        if (now - windowAt >= 1000000000ull) { windowAt = now; ours = empty = 0; oldSaid = false; }
        if (hadWork) { ours++; allOurs++; return false; }
        empty++; allEmpty++;
        if (empty > worstEmpty) { worstEmpty = empty; worstOurs = ours; }
        if (empty <= MANY) return false;
        if (!oldSaid) { oldSaid = true; old++; }
        if (off || empty <= (uint64_t)ours * TIMES) return false;
        off = true;
        onAt = now + (1000000000ull << (storms < 6 ? storms : 6));      // 1 s, 2 s, 4 s ... 64 s
        storms++;
        return true;
    }
    // While it is off. true: switch it on again.
    bool again(uint64_t now)
    {
        if (!off || now < onAt) return false;
        off = false; windowAt = now; ours = empty = 0; oldSaid = false;
        return true;
    }
};
