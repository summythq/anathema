#include <stdint.h>
#include <stdio.h>
typedef struct { int64_t value; int32_t timescale; uint32_t flags; int64_t epoch; } CMTime;
typedef struct { CMTime start, duration; } CMTimeRange;
struct IORPC { void *message, *reply; uint32_t sendSize, replySize; };
struct OSData;
struct OSMetaClassBase { int tag; int Dispatch(IORPC); };
struct IOService : OSMetaClassBase {
    static int _Dispatch(IOService *, IORPC);
    static int ConfigureReport_Invoke(IORPC, OSMetaClassBase *, int (*)(OSMetaClassBase *, OSData *, unsigned, unsigned *));
};
extern "C" {
void AVCFPlayerItemSeekToTime(void *, CMTime);
void AVCFPlayerItemSeekToTimeWithToleranceAndCompletionCallback(void *, CMTime, CMTime, CMTime, void (*)(void *), void *);
void *AVCFAssetImageGeneratorCopyCGImageAtTime(void *, CMTime, CMTime *, void **);
void AVCFAssetReaderSetTimeRange(void *, CMTimeRange);
void *IOHIDEventCreateDigitizerEvent(void *, uint64_t, uint32_t, uint32_t, uint32_t, uint32_t, uint32_t, double, double, double, double, double,
                                     unsigned char, unsigned char, uint32_t);
}
