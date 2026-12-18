// long double is the 8-byte double on arm64 and the 16-byte x87 type on x86_64. A translated binary's calls to the
// long double functions (libm's *l, strtold, printf's and scanf's %L, libc++'s to_string/stold/stream operators) must
// see and give back the double. Guards after each scanf target catch a 10-byte x87 store into the 8-byte double.
#include <cstdarg>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <cwchar>
#include <math.h>
#include <sstream>
#include <string>
#include <xlocale.h>

// complex.h would be libc++'s <complex> here
extern "C" long double cabsl(_Complex long double);
extern "C" _Complex long double csqrtl(_Complex long double);
extern "C" _Complex long double cpowl(_Complex long double, _Complex long double);
extern "C" double cabs(_Complex double);
extern "C" _Complex double csqrt(_Complex double);
extern "C" _Complex double cpow(_Complex double, _Complex double);
extern "C" int __fpclassifyl(long double);
extern "C" int __isnanl(long double);
extern "C" int __signbitl(long double);

struct guarded {
  long double v;
  unsigned char guard[8];
};

static const char *gcheck(const guarded &g) {
  for (unsigned char b : g.guard)
    if (b != 0xa5)
      return "OVERWRITTEN";
  return "ok";
}

static void ginit(guarded &g) {
  g.v = -1;
  memset(g.guard, 0xa5, sizeof g.guard);
}

static void line(const char *what, bool ok) { printf("%s: %s\n", what, ok ? "ok" : "WRONG"); }

static int vsn(char *b, size_t n, const char *f, ...) {
  va_list ap;
  va_start(ap, f);
  int r = vsnprintf(b, n, f, ap);
  va_end(ap);
  return r;
}

static int vss(const char *s, const char *f, ...) {
  va_list ap;
  va_start(ap, f);
  int r = vsscanf(s, f, ap);
  va_end(ap);
  return r;
}

int main(void) {
  volatile long double two = 2, x = 0.75, big = 1e300;
  volatile double twod = 2, xd = 0.75;
  printf("long double is %zu bytes\n", sizeof(long double));

  // libm: the long double functions give what their double twins give
  line("sqrtl", sqrtl(two) == sqrt(twod));
  line("sinl cosl atan2l", sinl(x) == sin(xd) && cosl(x) == cos(xd) && atan2l(x, two) == atan2(xd, twod));
  line("powl expl logl", powl(two, x) == pow(twod, xd) && expl(x) == exp(xd) && logl(big) == log(1e300));
  line("fmal hypotl fmodl", fmal(x, two, x) == fma(xd, twod, xd) && hypotl(x, two) == hypot(xd, twod) &&
                                fmodl(big, x) == fmod(1e300, xd));
  int e = 0;
  long double m = frexpl(big, &e);
  int e2 = 0;
  line("frexpl", m == frexp(1e300, &e2) && e == e2);
  long double ip = 0;
  long double fr = modfl(two + x, &ip);
  line("modfl", fr == 0.75 && ip == 2);
  int q = 0;
  long double rq = remquol(two + x, x, &q);
  line("remquol", rq == remquo(2.75, 0.75, &e2) && q == e2);
  line("ldexpl scalbnl", ldexpl(x, 3) == 6 && scalbnl(x, 2) == 3);
  line("lrintl llroundl", lrintl(two + x) == 3 && llroundl(two + x) == 3);
  line("nextafterl", nextafterl(two, 3) == nextafter(2.0, 3.0));
  line("nexttowardl nexttoward", nexttowardl(two, 3) == nextafter(2.0, 3.0) && nexttoward(twod, two + 1) == nextafter(2.0, 3.0));
  line("nexttowardf", nexttowardf(1.0f, two) == nextafterf(1.0f, 2.0f));
  line("tgammal lgammal", tgammal(two + 3) == 24 && lgammal(two + 3) == lgamma(5.0));
  line("__fpclassifyl __isnanl __signbitl",
       __fpclassifyl(x) == FP_NORMAL && __isnanl(nanl("")) && !__isnanl(x) && __signbitl(-x) && !__signbitl(x));
  _Complex long double z;
  __real__ z = x;
  __imag__ z = two;
  _Complex double zd;
  __real__ zd = xd;
  __imag__ zd = twod;
  line("cabsl csqrtl cpowl", cabsl(z) == cabs(zd) && csqrtl(z) == csqrt(zd) && cpowl(z, z) == cpow(zd, zd));

  // strtold and friends
  char *end = nullptr;
  long double s = strtold("1.5e300xyz", &end);
  line("strtold", s == 1.5e300 && end && !strcmp(end, "xyz"));
  line("strtold_l", strtold_l("-2.25", nullptr, nullptr) == -2.25);
  wchar_t *wend = nullptr;
  line("wcstold", wcstold(L"6.5 rest", &wend) == 6.5 && wend && !wcscmp(wend, L" rest"));

  // printf %L: the long double is a double in the arm variadic slots
  char b[128];
  snprintf(b, sizeof b, "%d %Lf %s %.2Le %d", 1, two + x, "s", big, 7);
  printf("snprintf %%Lf: %s\n", b);
  snprintf(b, sizeof b, "%2$Lg %1$d %3$Lg", 5, x, two);
  printf("snprintf positional: %s\n", b);
  vsn(b, sizeof b, "%Lg|%f|%Lg|%d", x, 1.5, two, 9);
  printf("vsnprintf: %s\n", b);
  printf("printf: %Lg and %d\n", two + x, 42);
  wchar_t wb[64];
  swprintf(wb, 64, L"%Lg %f %d", x, 2.5, 3);
  line("swprintf", !wcscmp(wb, L"0.75 2.500000 3"));

  // scanf %L stores into the 8-byte double
  guarded a, c;
  ginit(a);
  ginit(c);
  int i = 0;
  int n = sscanf("2.5 7 3.25", "%Lf %d %Lg", &a.v, &i, &c.v);
  printf("sscanf: %d, %Lg %d %Lg, guards %s %s\n", n, a.v, i, c.v, gcheck(a), gcheck(c));
  ginit(a);
  ginit(c);
  char word[16] = {0};
  n = sscanf("skip 1.5 [abc] 4.5", "%*s %Lf [%15[^]]] %Lf", &a.v, word, &c.v);
  printf("sscanf skip and set: %d, %Lg %s %Lg, guards %s %s\n", n, a.v, word, c.v, gcheck(a), gcheck(c));
  ginit(a);
  ginit(c);
  n = sscanf("8.5", "%Lf %Lf", &a.v, &c.v);
  printf("sscanf short input: %d, %Lg %Lg, guards %s %s\n", n, a.v, c.v, gcheck(a), gcheck(c));
  ginit(a);
  n = sscanf_l("0.125", nullptr, "%Le", &a.v);
  printf("sscanf_l: %d, %Lg, guard %s\n", n, a.v, gcheck(a));
  ginit(a);
  ginit(c);
  n = vss("9.75 x 1e-3", "%Lf x %Lf", &a.v, &c.v);
  printf("vsscanf: %d, %Lg %Lg, guards %s %s\n", n, a.v, c.v, gcheck(a), gcheck(c));
  ginit(a);
  n = swscanf(L"4.25", L"%Lf", &a.v);
  printf("swscanf: %d, %Lg, guard %s\n", n, a.v, gcheck(a));

  // libc++
  printf("to_string: %s\n", std::to_string(two + x).c_str());
  size_t idx = 0;
  long double st = std::stold(std::string("3.75 rest"), &idx);
  printf("stold: %Lg, %zu used\n", st, idx);
  std::ostringstream os;
  os << x << ' ' << (two + x);
  printf("ostream <<: %s\n", os.str().c_str());
  std::istringstream is("6.5 7.5");
  ginit(a);
  ginit(c);
  is >> a.v >> c.v;
  printf("istream >>: %Lg %Lg, guards %s %s\n", a.v, c.v, gcheck(a), gcheck(c));
  return 0;
}
