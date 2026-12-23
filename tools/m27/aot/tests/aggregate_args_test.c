// Structs of floating-point members between arm64 code and x86_64 C functions: arm64 passes and returns up to four of one
// kind in v registers, x86_64 copies what is over 16 bytes on the stack, returns it through a hidden pointer and packs two
// floats into one register. Without a signature Books and Clock crashed at start in UIKit's UIEdgeInsetsAdd and
// UIEdgeInsetsReplace. The names are ones the tables know; the functions are aggregate_args_lib.c's.
// Build the library for x86_64 (and for arm64 to compare) and link this against it.
#include <dlfcn.h>
#include <simd/simd.h>
#include <stdio.h>
typedef struct { double a, b, c, d; } R;
typedef struct { double x, y; } P;
typedef struct { double a, b, c; } D3;
typedef struct { float a, b; } F2;
typedef struct { float a, b, c; } F3;
typedef struct { long v[11]; } Buf;
typedef struct { long v[4]; } I4;
extern R UIEdgeInsetsAdd(R, R, unsigned long);
extern void *NSStringFromUIEdgeInsets(R);
extern P TSUCenterOfRect(R);
extern R PXRectWithAspectRatioFillingRect(double, R);
extern R PFRectMapRect(R, R, R);
extern long CUIDraw(void *, R, void *, void *, void **);
extern R NUPixelRectToCGRect(I4);
extern D3 VKLocationCoordinate3DMake(double, double, double);
extern F2 TSDGPUUpdateDataMetalPoint2DAtIndex(Buf, unsigned long);
extern F3 TSDGPUUpdateDataMetalPoint3DAtIndex(Buf, unsigned long);
extern simd_float4x4 __invert_f4(simd_float4x4);
static void show(const char *s, R r) { printf("%s %g %g %g %g\n", s, r.a, r.b, r.c, r.d); }
static R (*volatile variable)(R, R, unsigned long) = UIEdgeInsetsAdd;

int main(void) {
  volatile double one = 1;
  R a = {one, 2, 3, 4}, b = {10 * one, 20, 30, 40}, c = {100 * one, 200, 300, 400};
  show("argument and result", UIEdgeInsetsAdd(a, b, 13));
  printf("argument %ld\n", (long)NSStringFromUIEdgeInsets(a));
  P p = TSUCenterOfRect(b);
  printf("result in registers on both %g %g\n", p.x, p.y);
  show("after a scalar", PXRectWithAspectRatioFillingRect(2 * one, a));
  show("three, the last on the arm stack", PFRectMapRect(c, b, a));
  void *out = 0;
  long r = CUIDraw((void *)1, a, (void *)0x77, (void *)2, &out);
  printf("between pointers %ld %p\n", r, out);
  show("integers to doubles", NUPixelRectToCGRect((I4){{5, 6, 7, 8 * (long)one}}));
  D3 d = VKLocationCoordinate3DMake(one, 2, 3);
  printf("three doubles %g %g %g\n", d.a, d.b, d.c);
  Buf buf = {{0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10 * (long)one}};
  F2 f = TSDGPUUpdateDataMetalPoint2DAtIndex(buf, 3);
  F3 g = TSDGPUUpdateDataMetalPoint3DAtIndex(buf, 4);
  printf("floats %g %g, %g %g %g\n", f.a, f.b, g.a, g.b, g.c);
  simd_float4x4 m = __invert_f4((simd_float4x4){{{1 * one, 2, 3, 4}, {5, 6, 7, 8}, {9, 10, 11, 12}, {13, 14, 15, 16}}});
  for (int i = 0; i < 4; i++) printf("matrix %g %g %g %g\n", m.columns[i][0], m.columns[i][1], m.columns[i][2], m.columns[i][3]);
  show("through a variable", variable(a, b, 15));
  R (*sym)(R, R, unsigned long) = (R(*)(R, R, unsigned long))dlsym(RTLD_DEFAULT, "UIEdgeInsetsAdd");
  show("through dlsym", sym(b, c, 15));
  return 0;
}
