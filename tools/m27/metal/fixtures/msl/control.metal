// MIT. Control flow the structurizer must handle: loops with break/continue, nested ifs, switch, early returns.
#include <metal_stdlib>
using namespace metal;

kernel void collatz(device const uint *in [[buffer(0)]], device uint *steps [[buffer(1)]], uint i [[thread_position_in_grid]])
{
    uint n = in[i], s = 0;
    while (n != 1 && s < 1000) {
        if (n & 1) n = 3 * n + 1;
        else n >>= 1;
        s++;
    }
    steps[i] = s;
}

kernel void loops_mixed(device const int *in [[buffer(0)]], device int *out [[buffer(1)]], uint i [[thread_position_in_grid]])
{
    int x = in[i], acc = 0;
    for (int k = 0; k < 64; k++) {
        if (k == x) break;
        if ((k & 3) == 1) continue;
        switch (k % 5) {
        case 0: acc += k; break;
        case 1: acc -= 2 * k; break;
        case 3: acc ^= k; break;
        default: acc += 1;
        }
        for (int j = 0; j < (k & 7); j++) {
            if (acc > 1000) { acc -= 997; continue; }
            acc += j;
        }
    }
    if (x < 0) { out[i] = -1; return; }
    out[i] = acc;
}
