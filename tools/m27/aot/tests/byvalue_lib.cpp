// Universal helper for byvalue_test.cpp: functions under the names and prototypes of AVFoundationCF, IOHIDFamily and
// DriverKit (IORPC.h) that take a struct over 16 bytes by value or packed stack words, printing what arrives.
// clang++ -arch arm64 -arch x86_64 -dynamiclib -install_name @rpath/libBV.dylib tests/byvalue_lib.cpp -o libBV.dylib
#include "byvalue_test.h"
#define SHOW(t) (long long)(t).value, (t).timescale, (t).flags, (long long)(t).epoch
extern "C" {
void AVCFPlayerItemSeekToTime(void *i, CMTime t) { printf("seek %p %lld %d %u %lld\n", i, SHOW(t)); }
void AVCFPlayerItemSeekToTimeWithToleranceAndCompletionCallback(void *i, CMTime t, CMTime b, CMTime a, void (*cb)(void *), void *x) {
    printf("tolerance %p %lld %d %u %lld", i, SHOW(t));
    printf(" %lld %d %u %lld %lld %d %u %lld\n", SHOW(b), SHOW(a));
    cb(x);
}
void *AVCFAssetImageGeneratorCopyCGImageAtTime(void *g, CMTime t, CMTime *at, void **err) {
    printf("image %p %lld %d %u %lld\n", g, SHOW(t));
    *at = t; *err = g;
    return (char *)g + 1;
}
void AVCFAssetReaderSetTimeRange(void *r, CMTimeRange t) { printf("range %p %lld %d %u %lld %lld %d %u %lld\n", r, SHOW(t.start), SHOW(t.duration)); }
void *IOHIDEventCreateDigitizerEvent(void *a, uint64_t ts, uint32_t type, uint32_t index, uint32_t id, uint32_t events, uint32_t buttons, double x,
                                     double y, double z, double tip, double barrel, unsigned char range, unsigned char touch, uint32_t options) {
    printf("digitizer %p %llu %u %u %u %u %u %g %g %g %g %g %d %d %#x\n", a, ts, type, index, id, events, buttons, x, y, z, tip, barrel, range, touch, options);
    return a;
}
}
#define RPC(r) (r).message, (r).reply, (r).sendSize, (r).replySize
int OSMetaClassBase::Dispatch(IORPC r) { printf("dispatch %d %p %p %u %u\n", tag, RPC(r)); return 11; }
int IOService::_Dispatch(IOService *self, IORPC r) { printf("_dispatch %d %p %p %u %u\n", self->tag, RPC(r)); return -12; }
int IOService::ConfigureReport_Invoke(IORPC r, OSMetaClassBase *t, int (*f)(OSMetaClassBase *, OSData *, unsigned, unsigned *)) {
    unsigned n = 5;
    printf("invoke %p %p %u %u\n", RPC(r));
    return f(t, (OSData *)r.reply, r.sendSize, &n) + n;
}
