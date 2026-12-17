// The x86_64 side of tests/cxx_strarg_test.cpp: a C++ API that takes std::string, shaped like LocationSupport's
// CLConnectionClient (KNOWN-ISSUES C3: CoreLocationAgent's message names). Built for x86_64 it has libc++'s standard
// string layout; the arm64 caller builds its strings inline in the alternate layout. Build:
//   clang++ -target x86_64-apple-macos14 -dynamiclib -O1 -std=c++17 tests/cxx_strarg_lib.cpp -install_name @rpath/libsa.dylib -o x86/libsa.dylib
//   clang++ -target arm64-apple-macos14 -dynamiclib -O1 -std=c++17 tests/cxx_strarg_lib.cpp -install_name @rpath/libsa.dylib -o arm/libsa.dylib
#include <cstdio>
#include <string>
#include <utility>
#include <vector>

class SaClient {
public:
  explicit SaClient(std::string service); // by value, moved into the object
  ~SaClient();
  void setHandler(const std::string &name, int id);
  int handler(const std::string &name) const;
  void decorate(std::string &s) const; // appends to the caller's string
  template <int N> const std::string &service() const; // a template: its mangled name has the return type
private:
  std::string service_;
  std::vector<std::pair<std::string, int>> handlers_;
};
int sa_lengths(const std::string &a, std::string b);

#ifndef SA_DECL_ONLY
SaClient::SaClient(std::string service) : service_(std::move(service)) {}
SaClient::~SaClient() {}
void SaClient::setHandler(const std::string &name, int id) { handlers_.emplace_back(name, id); }
int SaClient::handler(const std::string &name) const {
  for (auto &h : handlers_)
    if (h.first == name) return h.second;
  return -1;
}
void SaClient::decorate(std::string &s) const { s += "@" + service_; }
template <int N> const std::string &SaClient::service() const { return service_; }
template const std::string &SaClient::service<0>() const;
int sa_lengths(const std::string &a, std::string b) { return (int)(a.size() * 100 + b.size()); }
#endif
