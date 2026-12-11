// C calls whose arguments past the eighth register include a type narrower than 8 bytes: Apple arm64
// packs those on the stack (signatures from src/csig_db.rs). Build:
// clang -arch arm64 -O2 tests/packed_stack_test.c -framework CoreFoundation -framework Accelerate
#include <CoreFoundation/CoreFoundation.h>
#include <Accelerate/Accelerate.h>
#include <stdio.h>

int main(void) {
  CFUUIDRef u = CFUUIDCreateWithBytes(NULL, 0x8a, 0xe5, 0x4a, 0x3d, 0x89, 0x79, 0x30, 0xd2, 0x80, 0x78, 0x40,
                                      0x59, 0xb9, 0x15, 0x1a, 0x2c);
  CFStringRef s = CFUUIDCreateString(NULL, u);
  char buf[64];
  CFStringGetCString(s, buf, sizeof buf, kCFStringEncodingUTF8);
  printf("1 %s\n", buf);
  // 3x2 * 2x3 with lda/ldb/ldc on the stack after the pointers
  float a[6] = {1, 2, 3, 4, 5, 6}, b[6] = {7, 8, 9, 10, 11, 12}, c[9] = {0};
  cblas_sgemm(CblasRowMajor, CblasNoTrans, CblasNoTrans, 3, 3, 2, 1.5f, a, 2, b, 3, 0.0f, c, 3);
  printf("2");
  for (int i = 0; i < 9; i++) printf(" %g", c[i]);
  printf("\n");
  double da[4] = {1, 2, 3, 4}, db[4] = {5, 6, 7, 8}, dc[4] = {0};
  cblas_dgemm(CblasColMajor, CblasTrans, CblasNoTrans, 2, 2, 2, 2.0, da, 2, db, 2, 1.0, dc, 2);
  printf("3 %g %g %g %g\n", dc[0], dc[1], dc[2], dc[3]);
  return 0;
}
