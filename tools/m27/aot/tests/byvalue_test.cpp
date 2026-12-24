// Structs over 16 bytes by value (arm64: the address of a copy, x86_64: on the stack) into byvalue_lib.cpp. The arm64
// program on an Apple silicon Mac and the translated one have to print the same: tests/byvalue_test.expected.
// clang++ -arch arm64 -O2 tests/byvalue_test.cpp libBV.dylib -Wl,-rpath,@executable_path -o t
#include "byvalue_test.h"
static void done(void *x) { printf("done %p\n", x); }
static int report(OSMetaClassBase *t, OSData *d, unsigned n, unsigned *c) { printf("report %d %p %u %u\n", t->tag, (void *)d, n, *c); return (int)(*c = n * 2); }
int main(int argc, char **) {
    CMTime t = {argc * 600LL, 600, 1, 0}, b = {-3, 30, 5, 9}, at = {};
    void *p = (void *)0x1234, *err = nullptr;
    AVCFPlayerItemSeekToTime(p, t);
    AVCFPlayerItemSeekToTimeWithToleranceAndCompletionCallback(p, t, b, {7, 8, 9, 10}, done, (void *)0x77);
    void *im = AVCFAssetImageGeneratorCopyCGImageAtTime(p, b, &at, &err);
    printf("%p %p %lld %d %u %lld\n", im, err, (long long)at.value, at.timescale, at.flags, (long long)at.epoch);
    AVCFAssetReaderSetTimeRange(p, {t, b});
    printf("%p\n", IOHIDEventCreateDigitizerEvent(p, 1ull << 40, 1, 2, 3, 4, 5, .5, 1.5, 2.5, 3.5, 4.5, 1, (unsigned char)argc, 0x80001));
    IORPC r = {(void *)0x10, (void *)0x20, (uint32_t)argc + 30, 40};
    IOService s;
    s.tag = 42;
    printf("%d\n", s.Dispatch(r));
    printf("%d\n", IOService::_Dispatch(&s, r));
    printf("%d\n", IOService::ConfigureReport_Invoke(r, &s, report));
}
