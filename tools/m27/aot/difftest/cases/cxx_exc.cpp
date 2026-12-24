// difftest: flags="-O2 -std=c++20"
// C++ exceptions in translated code and through x86_64 frames, destructors, rethrow, exception_ptr, RTTI, terminate.
#include <algorithm>
#include <any>
#include <functional>
#include <future>
#include <iostream>
#include <map>
#include <memory>
#include <optional>
#include <stdexcept>
#include <string>
#include <thread>
#include <variant>
#include <vector>
#include <cstdlib>
#include <cstdio>
struct D { const char *n; ~D() { printf("~%s ", n); } };
struct Base { virtual ~Base() {} virtual int f() const { return 1; } };
struct V1 : virtual Base { int a = 5; int f() const override { return a; } };
struct V2 : virtual Base { double d = 2.5; };
struct Dia : V1, V2 { int z = 9; int f() const override { return z; } };
struct E1 : std::runtime_error { int code; E1(int c) : std::runtime_error("e1 " + std::to_string(c)), code(c) {} };
struct Big { long v[9]; };
[[gnu::noinline]] static int thrower(int k) {
  D d{"thrower"};
  switch (k) {
    case 0: throw 42; case 1: throw E1(7); case 2: throw std::string("a string that is longer than the inline buffer");
    case 3: throw Big{{1, 2, 3, 4, 5, 6, 7, 8, 9}}; case 4: throw Dia(); case 5: throw 2.5f; case 6: throw (const char *)"lit";
    case 7: std::vector<int>().at(3); break; case 8: (void)std::stoi("x"); break; case 9: std::optional<int>().value(); break;
    case 10: std::get<int>(std::variant<int, float>(1.f)); break; case 11: std::any_cast<int>(std::any(1.0)); break; case 12: throw nullptr;
    case 13: std::function<void()>()(); break; case 14: (void)std::map<int, int>().at(1); break; case 15: { Base b; (void)dynamic_cast<Dia &>(b); } break;
    case 16: std::string("abc").substr(9); break; case 17: { volatile size_t huge = (size_t)1 << 60; (void)new long[huge]; }; break; case 18: throw std::bad_function_call(); }
  return k;
}
static int cmp(const void *a, const void *b) { if (*(int *)a == 13 || *(int *)b == 13) throw E1(13); return *(int *)a - *(int *)b; }
[[gnu::noinline]] static double many(int k, double a, double b) { double x = a * b, y = a + b, z = a - b; long p = k * 3, q = k + 9; try { thrower(k); } catch (...) { return x + y * 2 + z * 3 + p + q; } return x; }
int main() {
  setvbuf(stdout, 0, _IOLBF, 0);
  for (int k = 0; k < 20; k++) {
    D d{"loop"};
    printf("%d: ", k);
    try { D i{"try"}; printf("ret %d ", thrower(k)); }
    catch (int i) { printf("int %d", i); } catch (const E1 &e) { printf("E1 %d %s", e.code, e.what()); }
    catch (const std::string &s) { printf("string %s", s.c_str()); } catch (Big b) { printf("big %ld", b.v[8]); }
    catch (const V1 &v) { printf("v1 %d %d", v.a, v.f()); } catch (float f) { printf("float %g", f); } catch (const char *c) { printf("cstr %s", c); }
    catch (std::exception &e) { printf("std %s", typeid(e).name()); } catch (...) { printf("other"); }
    puts("");
  }
  int v[] = {5, 1, 13, 2}; try { qsort(v, 4, 4, cmp); } catch (E1 &e) { printf("through qsort %d\n", e.code); }
  std::vector<int> w{5, 2, 13, 4, 1}; try { std::sort(w.begin(), w.end(), [](int a, int b) { if (a == 13) throw 1; return a < b; }); } catch (int) { puts("through sort"); }
  try { try { thrower(1); } catch (std::exception &) { throw; } } catch (E1 &e) { printf("rethrown %d\n", e.code); }
  try { try { thrower(0); } catch (...) { std::throw_with_nested(std::logic_error("outer")); } } catch (std::logic_error &e) { printf("%s ", e.what()); try { std::rethrow_if_nested(e); } catch (int i) { printf("nested %d\n", i); } }
  std::exception_ptr p; std::thread([&] { try { thrower(1); } catch (...) { p = std::current_exception(); } }).join(); try { std::rethrow_exception(p); } catch (E1 &e) { printf("from thread %s\n", e.what()); }
  auto fu = std::async(std::launch::async, [] { return thrower(1); }); try { fu.get(); } catch (E1 &e) { printf("future %d\n", e.code); }
  std::promise<int> pr; pr.set_exception(std::make_exception_ptr(3L)); try { pr.get_future().get(); } catch (long l) { printf("promise %ld\n", l); }
  printf("many %.3f %.3f\n", many(0, 1.5, 2.5), many(19, 1.5, 2.5));
  Dia di; Base *b = &di; printf("cast %d %g %d %s\n", dynamic_cast<V1 *>(b)->a, dynamic_cast<V2 *>(b)->d, b->f(), typeid(*b).name());
  printf("uncaught %d\n", std::uncaught_exceptions()); std::set_terminate([] { puts("terminate"); fflush(stdout); std::abort(); });
  fflush(stdout); [&]() noexcept { thrower(1); }();
}
