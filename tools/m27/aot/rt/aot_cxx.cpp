// libc++ std::string with the arm64 (alternate) layout, for recompiled arm code.
//
// Apple arm64 builds libc++ with _LIBCPP_ABI_ALTERNATE_STRING_LAYOUT; x86_64 does not. Arm code
// inlines most string operations, so a string it builds has the alternate layout, and handing
// it to x86 libc++.dylib's out-of-line members (append, __grow_by, stringbuf::str ...) corrupts
// it. This file instantiates those members, and the stream classes that embed a string, with
// the alternate layout under the same mangled names, so the link resolves the binary's
// references here instead of to the dylib. Layout-independent pieces (ios_base, locale,
// basic_istream/ostream, operator new) still come from the dylib.
//
// Built only for binaries that import one of these names (see main.rs), with -fno-exceptions:
// a throw from here (stoi on a non-number, string::at past the end) is an abort. Exceptions do pass
// through lifted frames (aot_eh.c), but this file's own frames have no unwind tables, because
// m27aot's linker carries none.
#define _LIBCPP_ABI_ALTERNATE_STRING_LAYOUT 1
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <dlfcn.h>
#include <filesystem>
#include <locale>
#include <system_error>
#include <istream>
#include <sstream>
#include <stdexcept>
#include <string>

static_assert(sizeof(std::string) == 24, "string size");

namespace std {
inline namespace __1 {

template class basic_string<char>;
template class basic_stringbuf<char>;
template class basic_istringstream<char>;
template class basic_ostringstream<char>;
template class basic_stringstream<char>;

template string operator+ <char, char_traits<char>, allocator<char>>(const char *, const string &);
template basic_istream<char> &getline(basic_istream<char> &, string &, char);
template basic_istream<char> &getline(basic_istream<char> &, string &);
template basic_istream<char> &operator>>(basic_istream<char> &, string &);
template basic_ostream<char> &operator<<(basic_ostream<char> &, const string &);

#define AOT_TO_STRING(T, F)                                                                                           \
  string to_string(T v) {                                                                                              \
    char b[64];                                                                                                        \
    int n = snprintf(b, sizeof b, F, v);                                                                               \
    return string(b, n);                                                                                               \
  }
AOT_TO_STRING(int, "%d")
AOT_TO_STRING(unsigned, "%u")
AOT_TO_STRING(long, "%ld")
AOT_TO_STRING(unsigned long, "%lu")
AOT_TO_STRING(long long, "%lld")
AOT_TO_STRING(unsigned long long, "%llu")
AOT_TO_STRING(float, "%f")
AOT_TO_STRING(double, "%f")
AOT_TO_STRING(long double, "%Lf")

template <class R, class F> static R aot_sto(const string &s, size_t *idx, F f) {
  const char *p = s.c_str();
  char *e;
  R r = f(p, &e);
  if (e == p)
    abort();
  if (idx)
    *idx = (size_t)(e - p);
  return r;
}
int stoi(const string &s, size_t *i, int b) {
  return (int)aot_sto<long>(s, i, [b](const char *p, char **e) { return strtol(p, e, b); });
}
long stol(const string &s, size_t *i, int b) {
  return aot_sto<long>(s, i, [b](const char *p, char **e) { return strtol(p, e, b); });
}
unsigned long stoul(const string &s, size_t *i, int b) {
  return aot_sto<unsigned long>(s, i, [b](const char *p, char **e) { return strtoul(p, e, b); });
}
long long stoll(const string &s, size_t *i, int b) {
  return aot_sto<long long>(s, i, [b](const char *p, char **e) { return strtoll(p, e, b); });
}
unsigned long long stoull(const string &s, size_t *i, int b) {
  return aot_sto<unsigned long long>(s, i, [b](const char *p, char **e) { return strtoull(p, e, b); });
}
float stof(const string &s, size_t *i) {
  return aot_sto<float>(s, i, [](const char *p, char **e) { return strtof(p, e); });
}
double stod(const string &s, size_t *i) {
  return aot_sto<double>(s, i, [](const char *p, char **e) { return strtod(p, e); });
}
long double stold(const string &s, size_t *i) {
  return aot_sto<long double>(s, i, [](const char *p, char **e) { return strtold(p, e); });
}

// --- strings the dylib builds: convert its (x86) layout to ours ---

// an x86-layout libc++ string: short {size << 1, data[23]}, long {cap | 1, size, data}
static string aot_from_x86(void *n) {
  unsigned char *b = (unsigned char *)n;
  if (b[0] & 1) {
    size_t sz = ((size_t *)n)[1];
    char *d = ((char **)n)[2];
    string r(d, sz);
    ::operator delete(d);
    return r;
  }
  return string((const char *)b + 1, b[0] >> 1);
}

static void *aot_libcxx(const char *sym) {
  static void *h = dlopen("/usr/lib/libc++.1.dylib", RTLD_LAZY | RTLD_NOLOAD);
  void *f = h ? dlsym(h, sym) : nullptr;
  if (!f) {
    fprintf(stderr, "m27aot: libc++ has no %s\n", sym);
    abort();
  }
  return f;
}

string locale::name() const {
  static auto f = (void (*)(void *, const locale *))aot_libcxx("_ZNKSt3__16locale4nameEv");
  alignas(8) unsigned char n[24];
  f(n, this);
  return aot_from_x86(n);
}

// error categories whose message() returns our layout (the dylib's are reached through
// virtual calls that hand back its layout)
namespace {
struct aot_generic_cat : error_category {
  const char *name() const noexcept override { return "generic"; }
  string message(int ev) const override { return string(strerror(ev)); }
};
struct aot_system_cat : error_category {
  const char *name() const noexcept override { return "system"; }
  string message(int ev) const override { return string(strerror(ev)); }
  error_condition default_error_condition(int ev) const noexcept override {
    return ev <= ELAST ? error_condition(ev, generic_category()) : error_condition(ev, *this);
  }
};
} // namespace
const error_category &generic_category() noexcept {
  static aot_generic_cat c;
  return c;
}
const error_category &system_category() noexcept {
  static aot_system_cat c;
  return c;
}

// filesystem::path holds a string. Its read-only members get the dylib's code with an x86-layout
// long string that borrows our characters (they only read it); views they return then point into
// our characters too. Members returning a path convert the dylib's result.
struct aot_borrow {
  size_t w[3];
  explicit aot_borrow(const string &s) : w{((s.size() + 1) << 1) | 1, s.size(), (size_t)s.data()} {}
};
#define AOT_FS(m) "_ZNKSt3__14__fs10filesystem4path" m
#define AOT_PATH_VIEW(fn, sym)                                                                                       \
  path::__string_view path::fn() const {                                                                              \
    static auto f = (__string_view(*)(const void *))aot_libcxx(AOT_FS(sym));                                         \
    aot_borrow b(__pn_);                                                                                              \
    return f(&b);                                                                                                     \
  }
namespace __fs {
namespace filesystem {
AOT_PATH_VIEW(__root_name, "11__root_nameEv")
AOT_PATH_VIEW(__root_directory, "16__root_directoryEv")
AOT_PATH_VIEW(__root_path_raw, "15__root_path_rawEv")
AOT_PATH_VIEW(__relative_path, "15__relative_pathEv")
AOT_PATH_VIEW(__parent_path, "13__parent_pathEv")
AOT_PATH_VIEW(__filename, "10__filenameEv")
AOT_PATH_VIEW(__stem, "6__stemEv")
AOT_PATH_VIEW(__extension, "11__extensionEv")

int path::__compare(__string_view v) const {
  static auto f = (int (*)(const void *, __string_view))aot_libcxx(AOT_FS("9__compareENS_17basic_string_viewIcNS_11char_traitsIcEEEE"));
  aot_borrow b(__pn_);
  return f(&b, v);
}
path path::lexically_normal() const {
  static auto f = (void (*)(void *, const void *))aot_libcxx(AOT_FS("16lexically_normalEv"));
  aot_borrow b(__pn_);
  alignas(8) unsigned char r[24];
  f(r, &b);
  return path(aot_from_x86(r));
}
path path::lexically_relative(const path &base) const {
  static auto f = (void (*)(void *, const void *, const void *))aot_libcxx(AOT_FS("18lexically_relativeERKS2_"));
  aot_borrow b(__pn_), bb(base.__pn_);
  alignas(8) unsigned char r[24];
  f(r, &b, &bb);
  return path(aot_from_x86(r));
}

file_status __status(const path &p, error_code *ec) {
  static auto f = (file_status(*)(const void *, error_code *))aot_libcxx(
      "_ZNSt3__14__fs10filesystem8__statusERKNS1_4pathEPNS_10error_codeE");
  aot_borrow b(p.native());
  return f(&b, ec);
}
file_status __symlink_status(const path &p, error_code *ec) {
  static auto f = (file_status(*)(const void *, error_code *))aot_libcxx(
      "_ZNSt3__14__fs10filesystem16__symlink_statusERKNS1_4pathEPNS_10error_codeE");
  aot_borrow b(p.native());
  return f(&b, ec);
}
} // namespace filesystem
} // namespace __fs

} // namespace __1

logic_error::logic_error(const string &s) : logic_error(s.c_str()) {}
runtime_error::runtime_error(const string &s) : runtime_error(s.c_str()) {}

} // namespace std
