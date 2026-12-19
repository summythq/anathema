#pragma once
#include <stdint.h>

// One record per registry scan, not per disk. Keep the chosen disk across
// iterator reordering and temporary loss of its statistics dictionary.
struct StorageBatchSample {
    uint64_t id = 0, reads = 0, total = 0, ms = 0;
};

struct StorageBatchScan {
    StorageBatchSample candidate{};
    bool trackedPresent = false;

    void observe(uint64_t tracked, uint64_t id) {
        if (id == tracked) trackedPresent = true;
    }
    void record(uint64_t tracked, StorageBatchSample sample) {
        if (!candidate.id || sample.id == tracked) candidate = sample;
    }

    // An incomplete scan cannot prove that a disk was disconnected. Never
    // subtract another device's counters, even for a same-scan replacement.
    bool finish(bool complete, StorageBatchSample &last, StorageBatchSample &from) const {
        if (last.id && last.id != candidate.id && (!complete || trackedPresent)) return false;
        from = last;
        if (candidate.id != last.id || candidate.reads < last.reads || candidate.total < last.total)
            from = {};
        last = candidate;
        return last.reads > from.reads;
    }
};
