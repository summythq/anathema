// the volume cap: -30 dB, whatever is asked for (quarter dB steps)
#include <cassert>
#include <initializer_list>
#include <cstdio>
#include <cstdint>
#include <cstddef>
#include "cs35l56_amp.h"
using namespace cs35l56;
struct B { bool read(uint32_t, uint32_t &v) { v = 0; return true; } bool write(uint32_t, uint32_t) { return true; } void sleepUs(unsigned) {} };
int main() {
    assert(Amp<B>::clampVolume(-100) == -120);        // default cap -30 dB
    assert(kCeilingQ2 == 4 * -30);
    for (int ask : {-119, -96, -36, -10, 0, 48}) {                                                         // asked for more: still -30 dB
        setMaxVolumeQ2(ask); assert(Amp<B>::clampVolume(0) == -120 && Amp<B>::clampVolume(-50) == -120 && Amp<B>::clampVolume(-160) == -160);
    }
    setMaxVolumeQ2(-200); assert(Amp<B>::clampVolume(0) == -120);                                          // never lower than -30 dB
    printf("cap: all passed\n");
}
