// difftest: flags="-O1 -lffi"
// E10: libffi used directly: FFI_DEFAULT_ABI, calls with integers, floats, structs and varargs, closures.
#include <ffi/ffi.h>
#include <stdio.h>
#include <stdlib.h>
typedef struct { double x, y; } pt;
typedef struct { long a, b, c; } big;
typedef struct { int a; float b; } mix;
static double addmix(int a, double b, float c, long d, signed char e) { return a + b + c + d + e; }
static pt swap(pt p, double k) { return (pt){p.y * k, p.x * k}; }
static big mk(long a, mix m) { return (big){a, m.a, (long)m.b}; }
static void cb(ffi_cif *c, void *ret, void **a, void *u) { *(ffi_sarg *)ret = *(int *)a[0] * *(int *)u + (int)*(double *)a[1]; }
static void cmp(ffi_cif *c, void *ret, void **a, void *u) { ++*(int *)u; *(ffi_sarg *)ret = **(int **)a[0] - **(int **)a[1]; }
int main(void) {
  setvbuf(stdout, 0, _IONBF, 0);
  ffi_cif cif; ffi_type *t[] = {&ffi_type_sint32, &ffi_type_double, &ffi_type_float, &ffi_type_slong, &ffi_type_schar};
  int a = -5; double b = 2.25; float c = 1.5f; long d = 1L << 33; signed char e = -3; void *v[] = {&a, &b, &c, &d, &e}; double r;
  printf("abi ok %d\n", ffi_prep_cif(&cif, FFI_DEFAULT_ABI, 5, &ffi_type_double, t)); ffi_call(&cif, FFI_FN(addmix), &r, v); printf("%f\n", r);
  ffi_type *pe[] = {&ffi_type_double, &ffi_type_double, 0}, pt_t = {0, 0, FFI_TYPE_STRUCT, pe}; ffi_type *t2[] = {&pt_t, &ffi_type_double};
  pt p = {1, 2}, q; double k = 10; void *v2[] = {&p, &k}; ffi_prep_cif(&cif, FFI_DEFAULT_ABI, 2, &pt_t, t2); ffi_call(&cif, FFI_FN(swap), &q, v2); printf("%f %f\n", q.x, q.y);
  ffi_type *be[] = {&ffi_type_slong, &ffi_type_slong, &ffi_type_slong, 0}, big_t = {0, 0, FFI_TYPE_STRUCT, be}, *me[] = {&ffi_type_sint32, &ffi_type_float, 0}, mix_t = {0, 0, FFI_TYPE_STRUCT, me};
  ffi_type *t3[] = {&ffi_type_slong, &mix_t}; long la = 77; mix m = {5, 6.5f}; big o; void *v3[] = {&la, &m};
  ffi_prep_cif(&cif, FFI_DEFAULT_ABI, 2, &big_t, t3); ffi_call(&cif, FFI_FN(mk), &o, v3); printf("%ld %ld %ld\n", o.a, o.b, o.c);
  char buf[64]; char *bp = buf; size_t bn = 64; const char *f = "%d %s %.2f"; const char *s = "str"; ffi_arg ri; void *v4[] = {&bp, &bn, &f, &a, &s, &b};
  ffi_type *t4[] = {&ffi_type_pointer, &ffi_type_ulong, &ffi_type_pointer, &ffi_type_sint32, &ffi_type_pointer, &ffi_type_double};
  printf("var %d\n", ffi_prep_cif_var(&cif, FFI_DEFAULT_ABI, 3, 6, &ffi_type_sint32, t4)); ffi_call(&cif, FFI_FN(snprintf), &ri, v4); printf("%d [%s]\n", (int)ri, buf);
  void *code; int mul = 3; ffi_closure *cl = ffi_closure_alloc(sizeof *cl, &code); ffi_type *t5[] = {&ffi_type_sint32, &ffi_type_double}; ffi_cif c5;
  ffi_prep_cif(&c5, FFI_DEFAULT_ABI, 2, &ffi_type_sint32, t5); printf("closure %d\n", ffi_prep_closure_loc(cl, &c5, cb, &mul, code)); printf("%d\n", ((int (*)(int, double))code)(14, 5.5));
  int n = 0, arr[] = {5, 3, 9, 1}; ffi_closure *c2 = ffi_closure_alloc(sizeof *c2, &code); ffi_type *t6[] = {&ffi_type_pointer, &ffi_type_pointer}; ffi_cif c6;
  ffi_prep_cif(&c6, FFI_DEFAULT_ABI, 2, &ffi_type_sint32, t6); ffi_prep_closure_loc(c2, &c6, cmp, &n, code); qsort(arr, 4, 4, code); printf("%d %d %d %d calls %d\n", arr[0], arr[1], arr[2], arr[3], n > 2);
}
