// The x86_64 side of aggregate_args_test.c, with the names and prototypes of functions in bridge.rs and csig_db.rs. Each
// uses every member of its arguments, so one that arrives shifted shows.
#include <simd/simd.h>
typedef struct { double a, b, c, d; } R;
typedef struct { double x, y; } P;
typedef struct { double a, b, c; } D3;
typedef struct { float a, b; } F2;
typedef struct { float a, b, c; } F3;
typedef struct { long v[11]; } Buf;
typedef struct { long v[4]; } I4;
R UIEdgeInsetsAdd(R i, R j, unsigned long edges) {
  return (R){i.a + (edges & 1 ? j.a : 0), i.b + (edges & 2 ? j.b : 0), i.c + (edges & 4 ? j.c : 0), i.d + (edges & 8 ? j.d : 0)};
}
void *NSStringFromUIEdgeInsets(R i) { return (void *)(long)(i.a * 1000 + i.b * 100 + i.c * 10 + i.d); }
P TSUCenterOfRect(R r) { return (P){r.a + r.c / 2, r.b + r.d / 2}; }
R PXRectWithAspectRatioFillingRect(double ratio, R r) { return (R){r.a, r.b, r.c * ratio, r.d}; }
R PFRectMapRect(R a, R b, R c) { return (R){a.a - b.a + c.a, a.b - b.b + c.b, a.c - b.c + c.c, a.d - b.d + c.d}; }
long CUIDraw(void *renderer, R r, void *ctx, void *options, void **out) {
  *out = ctx;
  return (long)renderer + (long)options + (long)(r.a + r.b * 10 + r.c * 100 + r.d * 1000);
}
R NUPixelRectToCGRect(I4 r) { return (R){r.v[0], r.v[1], r.v[2], r.v[3]}; }
D3 VKLocationCoordinate3DMake(double a, double b, double c) { return (D3){a, b, c}; }
F2 TSDGPUUpdateDataMetalPoint2DAtIndex(Buf b, unsigned long i) { return (F2){b.v[i], b.v[10]}; }
F3 TSDGPUUpdateDataMetalPoint3DAtIndex(Buf b, unsigned long i) { return (F3){b.v[i], b.v[i + 1], b.v[10]}; }
simd_float4x4 __invert_f4(simd_float4x4 m) {
  for (int i = 0; i < 4; i++) m.columns[i] = m.columns[i] * (i + 1) + (simd_float4){1, 2, 3, 4};
  return m;
}
