// Host regression: c++ -std=c++17 test_storage_batch.cpp -o /tmp/batch && /tmp/batch
#include "storage_batch.h"
#include <assert.h>
#include <stdio.h>

int main() {
    StorageBatchSample last{}, from{};
    StorageBatchScan scan;
    auto disk = [&](StorageBatchSample s) {
        scan.observe(last.id, s.id);
        scan.record(last.id, s);
    };
    auto finish = [&](bool complete = true) {
        bool changed = scan.finish(complete, last, from);
        scan = {};
        return changed;
    };

    disk({1, 2, 50, 100});
    disk({2, 8, 90, 101});
    assert(finish() && last.id == 1 && from.ms == 0);
    disk({2, 9, 100, 200});
    disk({1, 3, 70, 201});
    assert(finish() && last.id == 1 && from.reads == 2 && from.total == 50 && from.ms == 100);

    disk({2, 10, 110, 300});
    assert(!finish(false) && last.id == 1); // invalidated or capped scan
    scan.observe(last.id, 1); // still present, statistics unavailable
    disk({2, 11, 120, 400});
    assert(!finish() && last.id == 1 && last.ms == 201);

    disk({2, 12, 130, 500}); // direct replacement, higher counters
    assert(finish() && last.id == 2 && !from.reads && !from.total && !from.ms);
    assert(!finish() && !last.id); // disconnect with an empty scan
    disk({3, 0, 0, 600});
    assert(!finish() && last.id == 3);
    disk({3, 1, 20, 700});
    assert(finish() && last.id == 3 && from.ms == 600 && last.reads - from.reads == 1);
    disk({3, 2, 10, 800}); // counter reset
    assert(finish() && !from.total && !from.ms);
    puts("storage_batch: ok");
}
