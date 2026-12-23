// difftest: flags="-O1 -w"
// E3: the long double functions long_double_test.cpp leaves out, through pointers too.
#include <complex.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <tgmath.h>
#undef sinl
#define A(f, x) printf(#f " %.12Lg\n", (long double)f(x))
#define B(f, x, y) printf(#f " %.12Lg\n", (long double)f(x, y))
static long double (*volatile fp1)(long double); static long double (*volatile fp2)(long double, long double);
int main(void) {
  volatile long double x = 0.625L, y = 2.5L; int e; long double ip;
  A(sinl, x); A(cosl, x); A(tanl, x); A(asinl, x); A(acosl, x); A(atanl, x); A(sinhl, x); A(coshl, x); A(tanhl, x); A(asinhl, x); A(acoshl, y); A(atanhl, x); A(expl, x); A(exp2l, x); A(expm1l, x); A(logl, x); A(log2l, x); A(log10l, x); A(log1pl, x); A(logbl, x); A(sqrtl, x); A(cbrtl, x); A(erfl, x); A(erfcl, x); A(lgammal, y); A(tgammal, y); A(ceill, x); A(floorl, x); A(rintl, x); A(nearbyintl, x); A(roundl, y); A(truncl, y); A(fabsl, -x);
  B(atan2l, x, y); B(powl, x, y); B(hypotl, x, y); B(fmodl, y, x); B(remainderl, y, x); B(copysignl, y, -x); B(nextafterl, x, y); B(fdiml, y, x); B(fmaxl, y, x); B(fminl, y, x); B(ldexpl, x, 3); B(scalbnl, x, 3); B(scalblnl, x, 3L); B(nexttowardl, x, y); B(nexttoward, 1.0, y);
  printf("%.12Lg %ld %lld %ld %lld %d\n", fmal(x, y, y), lroundl(y), llroundl(y), lrintl(y), llrintl(y), ilogbl(y)); long double m = frexpl(y, &e); printf("%Lg %d ", m, e); m = modfl(-y, &ip); printf("%Lg %Lg ", m, ip); m = remquol(y, x, &e); printf("%Lg %d %Lg\n", m, e, nanl(""));
  fp1 = sinl; fp2 = powl; printf("%.12Lg %.12Lg\n", fp1(x), fp2(x, y)); long double complex z = x + y * I;
  printf("%.10Lg %.10Lg %.10Lg %.10Lg\n", creall(cexpl(z)), cimagl(clogl(z)), cargl(z), creall(cprojl(conjl(z)))); z = csinl(z) * z / (z + 1); printf("%.10Lg %.10Lg\n", creall(z), cimagl(z));
  printf("%zu %d %d %d %Lg\n", sizeof(long double), isnan(x), isinf(y / 0), signbit(-x), strtold("0x1.8p3", 0)); char b[99], *p; asprintf(&p, "%10.3Lf|%-10.2Le|%LG", x, y, 1e20L); puts(p); sscanf("3.25 4.5", "%Lf %lf", &ip, (double *)b); printf("%Lg %g\n", ip, *(double *)b);
}
