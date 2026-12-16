// std::string arguments to an x86_64 library (tests/cxx_strarg_lib.cpp). Apple's arm64 libc++ has the alternate string
// layout ({data, size, cap} for a long string), x86_64 the standard one ({cap, size, data}), and the arm code builds its
// strings inline, so the bridge has to hand the library a string in its own layout and take changes back. Without that a
// long string reads on x86 as a short one made of pointer bytes (CoreLocationAgent: a nil message name, KNOWN-ISSUES C3).
// Build: clang++ -target arm64-apple-macos14 -O1 -std=c++17 tests/cxx_strarg_test.cpp -Larm -lsa -Wl,-rpath,@executable_path
// (arm/libsa.dylib as in cxx_strarg_lib.cpp); run the translation next to x86/libsa.dylib: the output has to match
// cxx_strarg_test.expected.
#include <cstdio>
#include <string>
#define SA_DECL_ONLY
#include "cxx_strarg_lib.cpp"
extern template const std::string &SaClient::service<0>() const;

int main(int argc, char **argv) {
  std::string svc = "com.example.strarg.service-" + std::to_string(argc); // long: on the heap
  SaClient c(svc);
  c.setHandler("kShort", 1);
  c.setHandler("kSaMessageShowAuthPrompt", 2); // 24 characters: long
  printf("1 %d %d %d\n", c.handler("kShort"), c.handler("kSaMessageShowAuthPrompt"), c.handler("kMissing"));
  std::string s = "abc";
  c.decorate(s);
  printf("2 [%s] %zu\n", s.c_str(), s.size());
  std::string l = "a string long enough to be on the heap";
  c.decorate(l);
  printf("3 [%s] %zu\n", l.c_str(), l.size());
  const std::string &n = c.service<0>();
  printf("4 [%s] %zu\n", n.c_str(), n.size());
  printf("5 %d %d\n", sa_lengths("x", std::string(30, 'y')), sa_lengths(std::string(25, 'z'), "ab"));
  SaClient d(std::string("short-svc"));
  printf("6 [%s] [%s]\n", d.service<0>().c_str(), svc.c_str());
  return 0;
}
