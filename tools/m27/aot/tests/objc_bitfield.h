typedef struct {
  float a, b, c;
  short s;
  struct {
    unsigned short u : 3, m : 1, n : 1, r : 11;
  } f;
} BFLen;
@interface BFLength : NSObject
- (BFLen)length:(unsigned short)k;
- (NSString *)describe:(BFLen)l;
@end
