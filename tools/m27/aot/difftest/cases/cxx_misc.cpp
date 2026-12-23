// difftest: flags="-O2 -std=c++20"
// Member pointers, virtual thunks, streams, locale formats, threads and thread-local destructors, coroutines, statics.
#include <chrono>
#include <condition_variable>
#include <coroutine>
#include <deque>
#include <fstream>
#include <iomanip>
#include <iostream>
#include <list>
#include <mutex>
#include <numeric>
#include <random>
#include <regex>
#include <set>
#include <sstream>
#include <string>
#include <thread>
#include <unordered_map>
#include <vector>
struct A { int x = 1; virtual int f(int a) { return a + x; } int g(int a) { return a * x; } virtual ~A() = default; };
struct B { long y = 10; virtual long h() { return y; } virtual ~B() = default; };
struct C : A, B { int f(int a) override { return a + 100; } long h() override { return y + x; } };
struct R3 { double a, b, c; }; struct M { virtual R3 r(double k) { return {k, k * 2, k * 3}; } virtual ~M() = default; };
struct TL { std::string s; ~TL() { std::cout << "tl " << s << std::endl; } }; thread_local TL tl;
struct Gen { struct promise_type { int v = 0; Gen get_return_object() { return {std::coroutine_handle<promise_type>::from_promise(*this)}; } std::suspend_always initial_suspend() { return {}; } std::suspend_always final_suspend() noexcept { return {}; } std::suspend_always yield_value(int i) { v = i; return {}; } void return_void() {} void unhandled_exception() { std::terminate(); } }; std::coroutine_handle<promise_type> h; ~Gen() { h.destroy(); } };
static Gen fib(int n) { int a = 0, b = 1; while (n--) { co_yield a; int t = a + b; a = b; b = t; } }
int main() {
  C c; int (A::*pf)(int) = &A::f, (A::*pg)(int) = &A::g; long (B::*ph)() = &B::h; int A::*px = &A::x; A *a = &c; B *b = &c; std::cout << (a->*pf)(5) << ' ' << (a->*pg)(5) << ' ' << (b->*ph)() << ' ' << a->*px << '\n';
  M m; auto r = m.r(1.5); R3 (M::*pr)(double) = &M::r; auto r2 = (m.*pr)(2); std::cout << r.a + r.b + r.c + r2.c << '\n';
  std::thread([] { tl.s = "worker"; }).join();
  for (auto g = fib(12); g.h.resume(), !g.h.done();) std::cout << g.h.promise().v << ' '; std::cout << '\n';
  std::ostringstream o; o << std::hex << std::showbase << 255 << std::dec << std::setw(8) << std::setfill('*') << -42 << std::scientific << std::setprecision(3) << 12345.678 << std::fixed << 2.5f << std::boolalpha << true << 'c' << (long long)-5 << (unsigned short)7 << 1.25L; std::cout << o.str() << '\n';
  std::istringstream in("12 0x1f 3.75 word 99999999999 -7 1e400"); int i; int hx; double d; std::string s; long long ll; short sh; double inf; in >> i >> std::setbase(0) >> hx >> d >> s >> ll >> sh; std::cout << i << hx << d << s << ll << sh; in >> inf; std::cout << in.fail() << '\n';
  std::regex re("(\\w+)@(\\w+)\\.com"); std::smatch sm; std::string t = "mail bob@example.com now"; if (std::regex_search(t, sm, re)) std::cout << sm[1] << '|' << sm[2] << '\n'; std::cout << std::regex_replace(t, re, "<$2>") << '\n';
  std::unordered_map<std::string, int> um; for (auto w : {"one", "two", "a rather long key for the map", "one"}) um[w]++; std::cout << um["one"] << um.size() << '\n';
  std::mt19937_64 g(5); std::cout << g() << ' ' << std::uniform_int_distribution<int>(1, 100)(g) << ' ' << std::normal_distribution<>(0, 1)(g) << '\n';
  std::mutex mu; std::condition_variable cv; std::deque<int> q; long sum = 0; std::thread co([&] { for (int n = 0; n < 1000; n++) { std::unique_lock l(mu); cv.wait(l, [&] { return !q.empty(); }); sum += q.front(); q.pop_front(); } }); for (int n = 0; n < 1000; n++) { { std::lock_guard l(mu); q.push_back(n); } cv.notify_one(); } co.join(); std::cout << sum << '\n';
  std::list<int> l{3, 1, 2}; l.sort(); std::multiset<double> ms{2.5, 1.5, 2.5}; std::cout << l.front() << ms.count(2.5) << std::accumulate(ms.begin(), ms.end(), 0.) << '\n';
  std::string big(1000, 'x'); big.insert(500, "mid"); big.erase(0, 490); big.replace(0, 5, "R"); std::cout << big.substr(0, 20) << big.find("mid") << big.rfind('x') << '\n'; std::wstring ws = L"wide " + std::to_wstring(3.5); std::cout << ws.size() << (ws < L"xide") << '\n';
  std::cout << std::to_string(-1.5) << std::stod("1.5e3") << std::stoul("ff", nullptr, 16) << std::stof("0.1") << '\n'; char buf[40]; auto p = std::to_chars(buf, buf + 40, 0.1 + 0.2); *p.ptr = 0; std::cout << buf << '\n';
  using namespace std::chrono; std::cout << duration_cast<milliseconds>(hours(1) + seconds(2)).count() << '\n'; std::cout << std::chrono::system_clock::to_time_t(system_clock::time_point(seconds(86400))) << '\n';
}
