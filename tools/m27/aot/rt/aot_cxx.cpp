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
// Built only for binaries that import one of these names (see main.rs), with -fno-exceptions, and m27aot's linker
// carries no unwind tables. Its errors are thrown all the same (stoi on a non-number, string::at past the end): where
// libc++ would abort for want of exceptions it calls aot_cxx_throw, which leaves this file's frames first. They run no
// destructors: a temporary string leaks. Exceptions of others pass only the filesystem part (AOT_EH below).
#define _LIBCPP_ABI_ALTERNATE_STRING_LAYOUT 1
#include <cstdlib>
[[noreturn]] void aot_cxx_throw(const char *what, ...);
[[noreturn]] void aot_cxx_abort(const char *func);
namespace std { using ::aot_cxx_abort; }
#define _LIBCPP_VERBOSE_ABORT(...) ::aot_cxx_throw(__VA_ARGS__)
#define abort() aot_cxx_abort(__func__) // Apple's length_error and out_of_range call plain abort()
#include <cerrno>
#include <cstdarg>
#include <cstdio>
#include <cstring>
#include <cwchar>
#include <dlfcn.h>
#include <exception>
#include <filesystem>
#include <locale>
#include <system_error>
#include <istream>
#include <mutex>
#include <new>
#include <random>
#include <sstream>
#include <stdexcept>
#include <string>
#include <string_view>
#include <typeinfo>
#include <unordered_map>
#undef abort

static_assert(sizeof(std::string) == 24, "string size");
typedef unsigned long long aot_u64;

namespace std {
inline namespace __1 {

template class basic_string<char>;
template class basic_string<wchar_t>; // laid out the same way (wxWidgets' wxString is a std::wstring)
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

#define AOT_THROW(kind, fmt, ...) ::aot_cxx_throw(kind " was thrown in -fno-exceptions mode with message \"" fmt "\"", __VA_ARGS__)
template <class R, class S, class F> static R aot_sto(const char *fn, const S &s, size_t *idx, F f) {
  auto p = s.c_str();
  typename S::value_type *e;
  int was = errno;
  errno = 0;
  auto r = f(p, &e);
  int err = errno;
  errno = was;
  if (err == ERANGE || (R)r != r && r == r)
    AOT_THROW("out_of_range", "%s: out of range", fn);
  if (e == p)
    AOT_THROW("invalid_argument", "%s: no conversion", fn);
  if (idx)
    *idx = (size_t)(e - p);
  return r;
}
int stoi(const string &s, size_t *i, int b) {
  return aot_sto<int>("stoi", s, i, [b](const char *p, char **e) { return strtol(p, e, b); });
}
long stol(const string &s, size_t *i, int b) {
  return aot_sto<long>("stol", s, i, [b](const char *p, char **e) { return strtol(p, e, b); });
}
unsigned long stoul(const string &s, size_t *i, int b) {
  return aot_sto<unsigned long>("stoul", s, i, [b](const char *p, char **e) { return strtoul(p, e, b); });
}
long long stoll(const string &s, size_t *i, int b) {
  return aot_sto<long long>("stoll", s, i, [b](const char *p, char **e) { return strtoll(p, e, b); });
}
unsigned long long stoull(const string &s, size_t *i, int b) {
  return aot_sto<unsigned long long>("stoull", s, i, [b](const char *p, char **e) { return strtoull(p, e, b); });
}
float stof(const string &s, size_t *i) {
  return aot_sto<float>("stof", s, i, [](const char *p, char **e) { return strtof(p, e); });
}
double stod(const string &s, size_t *i) {
  return aot_sto<double>("stod", s, i, [](const char *p, char **e) { return strtod(p, e); });
}

// the same for wstring, also laid out differently (tev uses it). Not the long double ones: on arm64 that is a double
// (#257 gives the string ones a double version).
#define AOT_TO_WSTRING(T, F)                                                                                          \
  wstring to_wstring(T v) {                                                                                            \
    wchar_t b[64];                                                                                                     \
    int n = swprintf(b, 64, F, v);                                                                                     \
    return wstring(b, n);                                                                                              \
  }
AOT_TO_WSTRING(int, L"%d")
AOT_TO_WSTRING(unsigned, L"%u")
AOT_TO_WSTRING(long, L"%ld")
AOT_TO_WSTRING(unsigned long, L"%lu")
AOT_TO_WSTRING(long long, L"%lld")
AOT_TO_WSTRING(unsigned long long, L"%llu")
AOT_TO_WSTRING(float, L"%f")
AOT_TO_WSTRING(double, L"%f")
int stoi(const wstring &s, size_t *i, int b) {
  return aot_sto<int>("stoi", s, i, [b](const wchar_t *p, wchar_t **e) { return wcstol(p, e, b); });
}
long stol(const wstring &s, size_t *i, int b) {
  return aot_sto<long>("stol", s, i, [b](const wchar_t *p, wchar_t **e) { return wcstol(p, e, b); });
}
unsigned long stoul(const wstring &s, size_t *i, int b) {
  return aot_sto<unsigned long>("stoul", s, i, [b](const wchar_t *p, wchar_t **e) { return wcstoul(p, e, b); });
}
long long stoll(const wstring &s, size_t *i, int b) {
  return aot_sto<long long>("stoll", s, i, [b](const wchar_t *p, wchar_t **e) { return wcstoll(p, e, b); });
}
unsigned long long stoull(const wstring &s, size_t *i, int b) {
  return aot_sto<unsigned long long>("stoull", s, i, [b](const wchar_t *p, wchar_t **e) { return wcstoull(p, e, b); });
}
float stof(const wstring &s, size_t *i) {
  return aot_sto<float>("stof", s, i, [](const wchar_t *p, wchar_t **e) { return wcstof(p, e); });
}
double stod(const wstring &s, size_t *i) {
  return aot_sto<double>("stod", s, i, [](const wchar_t *p, wchar_t **e) { return wcstod(p, e); });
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

// The dylib's generic and system categories are ours for arm code, so that its error codes compare equal to the ones
// arm code makes (`ec == std::errc::...`).
static const error_category &aot_dylib_cat(const char *sym) { return ((const error_category &(*)())aot_libcxx(sym))(); }
static error_code aot_fix_ec(error_code e) {
  static const error_category *g = &aot_dylib_cat("_ZNSt3__116generic_categoryEv");
  static const error_category *s = &aot_dylib_cat("_ZNSt3__115system_categoryEv");
  if (&e.category() == g)
    return error_code(e.value(), generic_category());
  if (&e.category() == s)
    return error_code(e.value(), system_category());
  return e;
}
// A category's message in our layout. The dylib's code calls message() and takes its layout, so whatever builds a
// message from an error_code (error_code::message, the system_error constructors) is here: ours answer in our layout,
// the dylib's other categories (iostream, future) in theirs.
static string aot_message(const error_category &c, int ev) {
  static const error_category *io = &aot_dylib_cat("_ZNSt3__117iostream_categoryEv");
  static const error_category *fu = &aot_dylib_cat("_ZNSt3__115future_categoryEv");
  error_code e = aot_fix_ec(error_code(ev, c));
  if (&e.category() != io && &e.category() != fu)
    return e.category().message(ev);
  alignas(8) unsigned char r[24];
  auto m = (void (*)(void *, const error_category *, int))(*(void *const *const *)&e.category())[6]; // message
  m(r, &e.category(), ev);
  return aot_from_x86(r);
}
string error_code::message() const { return aot_message(category(), value()); }
string error_condition::message() const { return aot_message(category(), value()); }

// libc++ src/system_error.cpp
static string aot_error_str(const error_code &ec, string what) {
  if (ec) {
    if (!what.empty())
      what += ": ";
    what += aot_message(ec.category(), ec.value());
  }
  return what;
}
system_error::system_error(error_code ec, const string &what) : runtime_error(aot_error_str(ec, what)), __ec_(aot_fix_ec(ec)) {}
system_error::system_error(error_code ec, const char *what) : runtime_error(aot_error_str(ec, what)), __ec_(aot_fix_ec(ec)) {}
system_error::system_error(error_code ec) : runtime_error(aot_error_str(ec, "")), __ec_(aot_fix_ec(ec)) {}
system_error::system_error(int ev, const error_category &cat, const string &what)
    : system_error(error_code(ev, cat), what) {}
system_error::system_error(int ev, const error_category &cat, const char *what) : system_error(error_code(ev, cat), what) {}
system_error::system_error(int ev, const error_category &cat) : system_error(error_code(ev, cat)) {}
ios_base::failure::failure(const string &msg, const error_code &ec) : system_error(ec, msg) {}
ios_base::failure::failure(const char *msg, const error_code &ec) : system_error(ec, msg) {}

// --- filesystem: a path is a string ---
//
// The dylib's filesystem code mostly reads a path: it gets an x86-layout long string that borrows our characters
// (aot_borrow), and the string views it returns point into our characters too. A path, path::iterator or
// directory_entry it hands back is converted to our layout. A few members are written out here (from libc++'s
// src/filesystem, Apache-2.0 WITH LLVM-exception) where that is shorter than converting.
//
// Errors. Called without an error_code the dylib throws filesystem_error with x86-layout paths in it. This file
// defines filesystem_error's key function, so the binary's filesystem_error (vtable, typeinfo, what()) is ours, with
// our layout, and an arm catch of filesystem_error matches only ours. So every dylib call that can throw goes through
// aot_cxx_try, whose personality takes any C++ exception: a filesystem_error is rebuilt as ours and thrown, anything
// else is rethrown as it is (aot_rethrow). This file has no unwind tables (see the top), so those throws unwind
// through frames the unwinder knows nothing of: the functions on that path are in a section of their own (AOT_EH),
// have frame pointers, keep nothing that needs a destructor across the call, and aot_eh.c registers one rule for the
// whole section (the caller's frame is at rbp). Error codes in the dylib's generic and system categories become ours
// (aot_fix_ec), so `ec == std::errc::...` compares as it would natively.
#define AOT_EH __attribute__((section("__TEXT,__aot_cxx_eh,regular,pure_instructions"), noinline))

struct aot_borrow {
  size_t w[3];
  explicit aot_borrow(const string &s) : w{((s.size() + 1) << 1) | 1, s.size(), (size_t)s.data()} {}
};

// an x86-layout string, read in place
static string_view aot_x86_view(const void *s) {
  const unsigned char *b = (const unsigned char *)s;
  if (b[0] & 1)
    return string_view(((char *const *)s)[2], ((const size_t *)s)[1]);
  return string_view((const char *)b + 1, b[0] >> 1);
}

static void aot_ec(error_code *ec) {
  if (ec)
    *ec = aot_fix_ec(*ec);
}

} // namespace __1
} // namespace std

extern "C" {
struct _Unwind_Exception;
struct _Unwind_Context;
void _Unwind_SetGR(_Unwind_Context *, int, aot_u64);
void _Unwind_SetIP(_Unwind_Context *, aot_u64);
// libc++abi, under names of our own (its headers declare some of these with other exception specifications)
void *aot_cxa_begin_catch(void *) __asm__("___cxa_begin_catch");
void aot_cxa_end_catch() __asm__("___cxa_end_catch");
[[noreturn]] void aot_cxa_rethrow() __asm__("___cxa_rethrow");
void *aot_cxa_allocate_exception(size_t) __asm__("___cxa_allocate_exception");
[[noreturn]] void aot_cxa_throw(void *, void *, void (*)(void *)) __asm__("___cxa_throw");
void *aot_cxa_current_exception_type() __asm__("___cxa_current_exception_type");
// aot_eh.c: an ordinary rbp frame over [lo, hi), with more saved registers (DW_CFA_offset bytes) and a personality
void aot_eh_rbp_frames(const unsigned char *saved, int nsaved, void *pers, char *lo, char *hi);
// calls fn with six integer arguments; their rax and rdx go to ret. Returns the C++ exception fn threw, or null.
void *aot_cxx_try(void *fn, const aot_u64 *args, aot_u64 *ret);
extern char aot_cxx_try_start[] __asm__("_aot_cxx_try"), aot_cxx_try_land[] __asm__("_aot_cxx_try_land"),
    aot_cxx_try_end[] __asm__("_aot_cxx_try_end");
// the bounds of the AOT_EH section (m27aot's linker resolves these like ld64)
extern char aot_cxx_eh_lo[] __asm__("section$start$__TEXT$__aot_cxx_eh"), aot_cxx_eh_hi[] __asm__("section$end$__TEXT$__aot_cxx_eh");
}

__asm__(R"(
	.section __TEXT,__text,regular,pure_instructions
	.p2align 4
	.private_extern _aot_cxx_try
_aot_cxx_try:
	pushq %rbp
	movq %rsp, %rbp
	pushq %rbx
	pushq %r12
	movq %rdx, %rbx
	movq %rdi, %r11
	movq %rsi, %rax
	movq (%rax), %rdi
	movq 8(%rax), %rsi
	movq 16(%rax), %rdx
	movq 24(%rax), %rcx
	movq 32(%rax), %r8
	movq 40(%rax), %r9
	callq *%r11
	movq %rax, (%rbx)
	movq %rdx, 8(%rbx)
	xorl %eax, %eax
L_aot_cxx_try_out:
	leaq -16(%rbp), %rsp
	popq %r12
	popq %rbx
	popq %rbp
	retq
	.private_extern _aot_cxx_try_land
_aot_cxx_try_land:
	jmp L_aot_cxx_try_out
	.private_extern _aot_cxx_try_end
_aot_cxx_try_end:
)");

// aot_cxx_try's personality: every C++ exception is handled there (rax = the exception at aot_cxx_try_land); a
// forced unwind and other languages' exceptions go on
extern "C" int aot_cxx_try_pers(int, int actions, aot_u64 cls, _Unwind_Exception *ue, _Unwind_Context *ctx) {
  if ((cls >> 8) != 0x434c4e47432b2bULL || (actions & 8)) // "CLNGC++"
    return 8;                                             // _URC_CONTINUE_UNWIND
  if (actions & 1)
    return 6; // _URC_HANDLER_FOUND
  if (!(actions & 4))
    return 8;
  _Unwind_SetGR(ctx, 0, (aot_u64)ue);
  _Unwind_SetIP(ctx, (aot_u64)aot_cxx_try_land);
  return 7; // _URC_INSTALL_CONTEXT
}

__attribute__((constructor)) static void aot_cxx_eh_init() {
  static const unsigned char saved[] = {0x83, 3, 0x8c, 4}; // rbx at CFA-24, r12 at CFA-32
  aot_eh_rbp_frames(saved, sizeof saved, (void *)aot_cxx_try_pers, aot_cxx_try_start, aot_cxx_try_end);
  if (+aot_cxx_eh_hi > +aot_cxx_eh_lo)
    aot_eh_rbp_frames(nullptr, 0, nullptr, aot_cxx_eh_lo, aot_cxx_eh_hi);
}

// __cxa_throw as if called by the caller of the frame at rbp: what that function called is left behind
extern "C" [[noreturn]] void aot_cxa_throw_from(void *e, void *ti, void (*dtor)(void *), aot_u64 *rbp);
__asm__(R"(
	.section __TEXT,__text,regular,pure_instructions
	.private_extern _aot_cxa_throw_from
_aot_cxa_throw_from:
	leaq 8(%rcx), %rsp
	movq (%rcx), %rbp
	jmp ___cxa_throw
)");
extern "C" char aot_xcall_start[] __asm__("_aot_xcall"), aot_xcall_end[];

// The errors of the templates above, by the text libc++ has for each: "KIND was thrown in -fno-exceptions mode" and maybe
// ' with message "..."'. The objects are the dylib's: a logic_error or runtime_error made by its constructor, then given
// the vtable of the class.
[[noreturn]] void aot_cxx_throw(const char *what, ...) {
  char b[512];
  va_list ap;
  va_start(ap, what);
  vsnprintf(b, sizeof b, what, ap);
  va_end(ap);
  static const char *const kinds[][2] = {
      {"logic_error", "11logic_error"}, {"domain_error", "11logic_error"}, {"invalid_argument", "11logic_error"},
      {"length_error", "11logic_error"}, {"out_of_range", "11logic_error"}, {"runtime_error", "13runtime_error"},
      {"range_error", "13runtime_error"}, {"overflow_error", "13runtime_error"}, {"underflow_error", "13runtime_error"},
      {"bad_alloc", nullptr}, {"bad_cast", nullptr}, {"bad_array_new_length", nullptr}};
  size_t n = strcspn(b, " ");
  for (auto &k : kinds) {
    if (strlen(k[0]) != n || memcmp(k[0], b, n))
      continue;
    char sym[96], cls[48];
    snprintf(cls, sizeof cls, "%zu%s", n, k[0]);
    auto find = [&](const char *pre, const char *c, const char *post) {
      snprintf(sym, sizeof sym, "%s%s%s", pre, c, post);
      return dlsym(RTLD_DEFAULT, sym);
    };
    void **vt = (void **)find("_ZTVSt", cls, ""), *ti = find("_ZTISt", cls, ""), *dtor = find("_ZNSt", cls, "D1Ev");
    void *ctor = k[1] ? find("_ZNSt", k[1], "C2EPKc") : nullptr;
    if (!vt || !ti || !dtor || (k[1] && !ctor))
      break;
    void **e = (void **)aot_cxa_allocate_exception(16);
    if (ctor) {
      char *m = strchr(b, '"');
      if (m) {
        m++;
        if (char *end = strrchr(m, '"'))
          *end = 0;
      }
      ((void (*)(void *, const char *))ctor)(e, m ? m : b);
    }
    e[0] = vt + 2;
    // Every function here has an rbp frame. Up to the call that came from outside: aot_xcall's, for a call from arm
    // code, whose landing pad restores its caller's registers itself, or another image's.
    aot_u64 *f = (aot_u64 *)__builtin_frame_address(0);
    Dl_info me, up;
    dladdr((void *)&aot_cxx_abort, &me);
    while (!(f[1] >= (aot_u64)aot_xcall_start && f[1] < (aot_u64)aot_xcall_end) && dladdr((void *)f[1], &up) && up.dli_fbase == me.dli_fbase)
      f = (aot_u64 *)f[0];
    aot_cxa_throw_from(e, ti, (void (*)(void *))dtor, f);
  }
  fprintf(stderr, "m27aot: %s\n", b);
  abort();
}

void aot_cxx_abort(const char *func) {
  if (!strncmp(func, "__throw_", 8))
    aot_cxx_throw("%s was thrown in -fno-exceptions mode with message \"basic_string\"", func + 8);
  abort();
}

namespace std {
inline namespace __1 {
inline namespace __fs {
namespace filesystem {

// filesystem_error's what() lives in its private _Storage; an explicit instantiation may name private members
template <auto M> struct aot_fs_rob {
  friend auto &aot_fs_storage(filesystem_error &e) { return e.*M; }
};
template struct aot_fs_rob<&filesystem_error::__storage_>;
auto &aot_fs_storage(filesystem_error &e);

filesystem_error::~filesystem_error() {}

// libc++ src/filesystem/filesystem_error.cpp
void filesystem_error::__create_what(int n) {
  string w = string("filesystem error: ") + system_error::what();
  if (n >= 1)
    w = w + " [\"" + path1().c_str() + "\"]";
  if (n >= 2)
    w = w + " [\"" + path2().c_str() + "\"]";
  __storage_->__what_ = std::move(w);
}

static void aot_fs_error_dtor(void *p) { ((filesystem_error *)p)->~filesystem_error(); }

// An exception the dylib threw at aot_cxx_try: its filesystem_error becomes ours, anything else goes on as it is.
[[noreturn]] AOT_EH static void aot_rethrow(void *ue) {
  aot_cxa_begin_catch(ue);
  static void *fs_ti = aot_libcxx("_ZTINSt3__14__fs10filesystem16filesystem_errorE");
  if (aot_cxa_current_exception_type() != fs_ti)
    aot_cxa_rethrow();
  // the thrown object: not __cxa_begin_catch's answer, which is the pointer a C++ personality adjusted for its handler
  // in the search phase (aot_cxx_try_pers sets none: null)
  void *x;
  {
    exception_ptr ep = current_exception();
    x = *(void **)&ep;
  }
  const system_error &theirs = *(const system_error *)x;
  const char *st = *(const char *const *)((const char *)x + sizeof(system_error)); // their _Storage: p1, p2, what
  filesystem_error *e = new (aot_cxa_allocate_exception(sizeof(filesystem_error)))
      filesystem_error(string(), path(string(aot_x86_view(st))), path(string(aot_x86_view(st + 24))), error_code());
  static_cast<system_error &>(*e) = theirs; // the message and the code
  const_cast<error_code &>(e->code()) = aot_fix_ec(theirs.code());
  aot_fs_storage(*e)->__what_ = theirs.what();
  aot_cxa_end_catch();
  aot_cxa_throw(e, (void *)&typeid(filesystem_error), aot_fs_error_dtor);
}
static_assert(sizeof(system_error) == 32 && sizeof(filesystem_error) == 48 && sizeof(exception_ptr) == 8, "layouts");

AOT_EH static aot_u64 aot_call(void *fn, aot_u64 a0, aot_u64 a1 = 0, aot_u64 a2 = 0, aot_u64 a3 = 0, aot_u64 a4 = 0,
                               aot_u64 a5 = 0, aot_u64 *hi = nullptr) {
  aot_u64 args[6] = {a0, a1, a2, a3, a4, a5}, ret[2];
  if (void *ue = aot_cxx_try(fn, args, ret))
    aot_rethrow(ue);
  if (hi)
    *hi = ret[1];
  return ret[0];
}

static path aot_take_path(void *x86) { return path(aot_from_x86(x86)); }

#define AOT_FS(m) "_ZNKSt3__14__fs10filesystem4path" m
#define AOT_FSN(m) "_ZNSt3__14__fs10filesystem" m
#define AOT_FN(sym) static void *f = aot_libcxx(sym)
#define AOT_PATH_VIEW(fn, sym)                                                                                       \
  path::__string_view path::fn() const {                                                                              \
    static auto f = (__string_view(*)(const void *))aot_libcxx(AOT_FS(sym));                                         \
    aot_borrow b(__pn_);                                                                                              \
    return f(&b);                                                                                                     \
  }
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
  return aot_take_path(r);
}
path path::lexically_relative(const path &base) const {
  static auto f = (void (*)(void *, const void *, const void *))aot_libcxx(AOT_FS("18lexically_relativeERKS2_"));
  aot_borrow b(__pn_), bb(base.__pn_);
  alignas(8) unsigned char r[24];
  f(r, &b, &bb);
  return aot_take_path(r);
}
size_t hash_value(const path &p) noexcept {
  static auto f = (size_t(*)(const void *))aot_libcxx(AOT_FSN("10hash_valueERKNS1_4pathE"));
  aot_borrow b(p.native());
  return f(&b);
}
// libc++ src/filesystem/path.cpp
path &path::replace_extension(const path &replacement) {
  path p = extension();
  if (!p.empty())
    __pn_.erase(__pn_.size() - p.native().size());
  if (!replacement.empty()) {
    if (replacement.native()[0] != '.')
      __pn_ += ".";
    __pn_.append(replacement.__pn_);
  }
  return *this;
}

// path::iterator holds the element it is at as a path: {path, const path *, string_view, state}
struct aot_x86_pathit {
  unsigned char elem[24];
  const void *pp;
  string_view entry;
  unsigned char state;
};
static_assert(sizeof(aot_x86_pathit) == sizeof(path::iterator), "path::iterator layout");
path::iterator path::begin() const {
  static auto f = (void (*)(void *, const void *))aot_libcxx(AOT_FS("5beginEv"));
  aot_borrow b(__pn_);
  aot_x86_pathit r;
  f(&r, &b);
  iterator it;
  it.__stashed_elem_ = aot_take_path(r.elem);
  it.__path_ptr_ = this;
  it.__entry_ = r.entry;
  it.__state_ = (iterator::_ParserState)r.state;
  return it;
}
path::iterator path::end() const {
  iterator it{};
  it.__state_ = iterator::_AtEnd;
  it.__path_ptr_ = this;
  return it;
}
#define AOT_PATHIT_STEP(fn, sym)                                                                                     \
  path::iterator &path::iterator::fn() {                                                                              \
    static auto f = (void (*)(void *))aot_libcxx(AOT_FSN("4path8iterator" sym));                                     \
    aot_borrow b(__path_ptr_->native());                                                                              \
    aot_x86_pathit x{};                                                                                               \
    x.pp = &b;                                                                                                        \
    x.entry = __entry_;                                                                                               \
    x.state = __state_;                                                                                               \
    f(&x);                                                                                                            \
    __state_ = (_ParserState)x.state;                                                                                 \
    __entry_ = x.entry;                                                                                               \
    __stashed_elem_ = aot_take_path(x.elem);                                                                          \
    return *this;                                                                                                     \
  }
AOT_PATHIT_STEP(__increment, "11__incrementEv")
AOT_PATHIT_STEP(__decrement, "11__decrementEv")

// --- operations: (paths..., other arguments..., error_code *) ---

#define AOT_B(p) aot_borrow b##p(p.native())
// returns a path
#define AOT_OP_PATH(fn, sym)                                                                                         \
  AOT_EH path fn(const path &p, error_code *ec) {                                                                     \
    AOT_FN(AOT_FSN(sym));                                                                                             \
    AOT_B(p);                                                                                                         \
    alignas(8) unsigned char r[24];                                                                                   \
    aot_call(f, (aot_u64)r, (aot_u64)&bp, (aot_u64)ec);                                                               \
    aot_ec(ec);                                                                                                       \
    return aot_take_path(r);                                                                                          \
  }
AOT_OP_PATH(__absolute, "10__absoluteERKNS1_4pathEPNS_10error_codeE")
AOT_OP_PATH(__canonical, "11__canonicalERKNS1_4pathEPNS_10error_codeE")
AOT_OP_PATH(__read_symlink, "14__read_symlinkERKNS1_4pathEPNS_10error_codeE")
AOT_OP_PATH(__weakly_canonical, "18__weakly_canonicalERKNS1_4pathEPNS_10error_codeE")
#define AOT_OP_NOARG_PATH(fn, sym)                                                                                   \
  AOT_EH path fn(error_code *ec) {                                                                                    \
    AOT_FN(AOT_FSN(sym));                                                                                             \
    alignas(8) unsigned char r[24];                                                                                   \
    aot_call(f, (aot_u64)r, (aot_u64)ec);                                                                             \
    aot_ec(ec);                                                                                                       \
    return aot_take_path(r);                                                                                          \
  }
AOT_OP_NOARG_PATH(__current_path, "14__current_pathEPNS_10error_codeE")
AOT_OP_NOARG_PATH(__temp_directory_path, "21__temp_directory_pathEPNS_10error_codeE")

// returns file_status, which has a destructor of its own and so comes back in memory
#define AOT_OP_STATUS(fn, sym)                                                                                       \
  AOT_EH file_status fn(const path &p, error_code *ec) {                                                              \
    AOT_FN(AOT_FSN(sym));                                                                                             \
    AOT_B(p);                                                                                                         \
    file_status r;                                                                                                    \
    aot_call(f, (aot_u64)&r, (aot_u64)&bp, (aot_u64)ec);                                                              \
    aot_ec(ec);                                                                                                       \
    return r;                                                                                                         \
  }
AOT_OP_STATUS(__status, "8__statusERKNS1_4pathEPNS_10error_codeE")
AOT_OP_STATUS(__symlink_status, "16__symlink_statusERKNS1_4pathEPNS_10error_codeE")

AOT_EH space_info __space(const path &p, error_code *ec) {
  AOT_FN(AOT_FSN("7__spaceERKNS1_4pathEPNS_10error_codeE"));
  AOT_B(p);
  space_info r;
  aot_call(f, (aot_u64)&r, (aot_u64)&bp, (aot_u64)ec);
  aot_ec(ec);
  return r;
}

// returns uintmax_t
#define AOT_OP_U64(fn, sym)                                                                                          \
  AOT_EH uintmax_t fn(const path &p, error_code *ec) {                                                                \
    AOT_FN(AOT_FSN(sym));                                                                                             \
    AOT_B(p);                                                                                                         \
    uintmax_t r = aot_call(f, (aot_u64)&bp, (aot_u64)ec);                                                             \
    aot_ec(ec);                                                                                                       \
    return r;                                                                                                         \
  }
AOT_OP_U64(__file_size, "11__file_sizeERKNS1_4pathEPNS_10error_codeE")
AOT_OP_U64(__hard_link_count, "17__hard_link_countERKNS1_4pathEPNS_10error_codeE")
AOT_OP_U64(__remove_all, "12__remove_allERKNS1_4pathEPNS_10error_codeE")

// Apple's arm64 passes the 128-bit time in x1:x2 like x86_64's rsi:rdx (no even register pair, unlike AAPCS64
// elsewhere): the generic bridge's order is right
AOT_EH void __last_write_time(const path &p, file_time_type t, error_code *ec) {
  AOT_FN(AOT_FSN("17__last_write_timeERKNS1_4pathENS_6chrono10time_pointINS1_16_FilesystemClockENS5_8durationInNS_5ratioILl1ELl1000000000EEEEEEEPNS_10error_codeE"));
  AOT_B(p);
  unsigned __int128 v = (unsigned __int128)t.time_since_epoch().count();
  aot_call(f, (aot_u64)&bp, (aot_u64)v, (aot_u64)(v >> 64), (aot_u64)ec);
  aot_ec(ec);
}
AOT_EH file_time_type __last_write_time(const path &p, error_code *ec) {
  AOT_FN(AOT_FSN("17__last_write_timeERKNS1_4pathEPNS_10error_codeE"));
  AOT_B(p);
  aot_u64 hi, lo = aot_call(f, (aot_u64)&bp, (aot_u64)ec, 0, 0, 0, 0, &hi);
  aot_ec(ec);
  return file_time_type(file_time_type::duration((__int128)(((unsigned __int128)hi << 64) | lo)));
}

// returns nothing
#define AOT_OP_VOID1(fn, sym)                                                                                        \
  AOT_EH void fn(const path &p, error_code *ec) {                                                                     \
    AOT_FN(AOT_FSN(sym));                                                                                             \
    AOT_B(p);                                                                                                         \
    aot_call(f, (aot_u64)&bp, (aot_u64)ec);                                                                           \
    aot_ec(ec);                                                                                                       \
  }
AOT_OP_VOID1(__current_path, "14__current_pathERKNS1_4pathEPNS_10error_codeE")
#define AOT_OP_VOID2(fn, sym)                                                                                        \
  AOT_EH void fn(const path &p, const path &q, error_code *ec) {                                                      \
    AOT_FN(AOT_FSN(sym));                                                                                             \
    AOT_B(p);                                                                                                         \
    AOT_B(q);                                                                                                         \
    aot_call(f, (aot_u64)&bp, (aot_u64)&bq, (aot_u64)ec);                                                             \
    aot_ec(ec);                                                                                                       \
  }
AOT_OP_VOID2(__copy_symlink, "14__copy_symlinkERKNS1_4pathES4_PNS_10error_codeE")
AOT_OP_VOID2(__create_directory_symlink, "26__create_directory_symlinkERKNS1_4pathES4_PNS_10error_codeE")
AOT_OP_VOID2(__create_hard_link, "18__create_hard_linkERKNS1_4pathES4_PNS_10error_codeE")
AOT_OP_VOID2(__create_symlink, "16__create_symlinkERKNS1_4pathES4_PNS_10error_codeE")
AOT_OP_VOID2(__rename, "8__renameERKNS1_4pathES4_PNS_10error_codeE")

AOT_EH void __copy(const path &p, const path &q, copy_options o, error_code *ec) {
  AOT_FN(AOT_FSN("6__copyERKNS1_4pathES4_NS1_12copy_optionsEPNS_10error_codeE"));
  AOT_B(p);
  AOT_B(q);
  aot_call(f, (aot_u64)&bp, (aot_u64)&bq, (aot_u64)o, (aot_u64)ec);
  aot_ec(ec);
}
AOT_EH void __resize_file(const path &p, uintmax_t n, error_code *ec) {
  AOT_FN(AOT_FSN("13__resize_fileERKNS1_4pathEmPNS_10error_codeE"));
  AOT_B(p);
  aot_call(f, (aot_u64)&bp, n, (aot_u64)ec);
  aot_ec(ec);
}
AOT_EH void __permissions(const path &p, perms m, perm_options o, error_code *ec) {
  AOT_FN(AOT_FSN("13__permissionsERKNS1_4pathENS1_5permsENS1_12perm_optionsEPNS_10error_codeE"));
  AOT_B(p);
  aot_call(f, (aot_u64)&bp, (aot_u64)m, (aot_u64)o, (aot_u64)ec);
  aot_ec(ec);
}

} // namespace filesystem
} // namespace __fs
} // namespace __1
} // namespace std

// The bool ones are defined under their mangled names returning the whole of rax (arm64 callers expect the result
// extended to 32 bits; x86 code sets only al).
using namespace std::__fs::filesystem;
using std::aot_borrow;
using std::aot_libcxx;
using std::error_code;
#define AOT_BOOL1(fn, sym)                                                                                           \
  extern "C" AOT_EH aot_u64 fn(const path &p, error_code *ec) __asm__("_" AOT_FSN(sym));                             \
  aot_u64 fn(const path &p, error_code *ec) {                                                                         \
    AOT_FN(AOT_FSN(sym));                                                                                             \
    AOT_B(p);                                                                                                         \
    aot_u64 r = (unsigned char)aot_call(f, (aot_u64)&bp, (aot_u64)ec);                                                \
    std::aot_ec(ec);                                                                                                  \
    return r;                                                                                                         \
  }
AOT_BOOL1(aot_fs_create_directories, "20__create_directoriesERKNS1_4pathEPNS_10error_codeE")
AOT_BOOL1(aot_fs_create_directory, "18__create_directoryERKNS1_4pathEPNS_10error_codeE")
AOT_BOOL1(aot_fs_remove, "8__removeERKNS1_4pathEPNS_10error_codeE")
AOT_BOOL1(aot_fs_is_empty, "13__fs_is_emptyERKNS1_4pathEPNS_10error_codeE")
#define AOT_BOOL2(fn, sym)                                                                                           \
  extern "C" AOT_EH aot_u64 fn(const path &p, const path &q, error_code *ec) __asm__("_" AOT_FSN(sym));              \
  aot_u64 fn(const path &p, const path &q, error_code *ec) {                                                          \
    AOT_FN(AOT_FSN(sym));                                                                                             \
    AOT_B(p);                                                                                                         \
    AOT_B(q);                                                                                                         \
    aot_u64 r = (unsigned char)aot_call(f, (aot_u64)&bp, (aot_u64)&bq, (aot_u64)ec);                                  \
    std::aot_ec(ec);                                                                                                  \
    return r;                                                                                                         \
  }
AOT_BOOL2(aot_fs_create_directory2, "18__create_directoryERKNS1_4pathES4_PNS_10error_codeE")
AOT_BOOL2(aot_fs_equivalent, "12__equivalentERKNS1_4pathES4_PNS_10error_codeE")
extern "C" AOT_EH aot_u64 aot_fs_copy_file(const path &p, const path &q, unsigned o, error_code *ec) __asm__(
    "_" AOT_FSN("11__copy_fileERKNS1_4pathES4_NS1_12copy_optionsEPNS_10error_codeE"));
aot_u64 aot_fs_copy_file(const path &p, const path &q, unsigned o, error_code *ec) {
  AOT_FN(AOT_FSN("11__copy_fileERKNS1_4pathES4_NS1_12copy_optionsEPNS_10error_codeE"));
  AOT_B(p);
  AOT_B(q);
  aot_u64 r = (unsigned char)aot_call(f, (aot_u64)&bp, (aot_u64)&bq, (unsigned short)o, (aot_u64)ec);
  std::aot_ec(ec);
  return r;
}

namespace std {
inline namespace __1 {
inline namespace __fs {
namespace filesystem {

// --- directory iteration ---

error_code directory_entry::__do_refresh() noexcept {
  static auto f = (error_code(*)(void *))aot_libcxx(AOT_FSN("15directory_entry12__do_refreshEv"));
  const size_t off = (const char *)&__data_ - (const char *)this;
  alignas(directory_entry) unsigned char x[sizeof(directory_entry)];
  new (x) aot_borrow(__p_.native());
  memcpy(x + off, &__data_, sizeof __data_);
  error_code e = f(x);
  memcpy(&__data_, x + off, sizeof __data_);
  return aot_fix_ec(e);
}

// The iterators' state is the dylib's own (a shared_ptr to it, the same in both layouts), but the entry they are at
// is an x86-layout directory_entry inside it. Arm code gets a copy in our layout, kept per x86 entry: it stays valid
// while the iterator stays where it is, as the original does, and is updated when the iterator has moved on.
class __dir_stream {
public:
  static const directory_entry &aot_entry(const void *x86);
};
const directory_entry &__dir_stream::aot_entry(const void *x86) {
  static auto *mu = new std::mutex;
  static auto *m = new std::unordered_map<const void *, directory_entry *>;
  std::lock_guard<std::mutex> g(*mu);
  directory_entry *&e = (*m)[x86];
  if (!e)
    e = new directory_entry;
  string_view v = aot_x86_view(x86);
  if (e->__p_.native() != v)
    e->__p_ = path(string(v));
  const size_t off = (const char *)&e->__data_ - (const char *)e;
  memcpy(&e->__data_, (const char *)x86 + off, sizeof e->__data_);
  return *e;
}

AOT_EH directory_iterator::directory_iterator(const path &p, error_code *ec, directory_options o) {
  AOT_FN(AOT_FSN("18directory_iteratorC1ERKNS1_4pathEPNS_10error_codeENS1_17directory_optionsE"));
  AOT_B(p);
  aot_call(f, (aot_u64)this, (aot_u64)&bp, (aot_u64)ec, (aot_u64)o);
  aot_ec(ec);
}
AOT_EH directory_iterator &directory_iterator::__increment(error_code *ec) {
  AOT_FN(AOT_FSN("18directory_iterator11__incrementEPNS_10error_codeE"));
  aot_call(f, (aot_u64)this, (aot_u64)ec);
  aot_ec(ec);
  return *this;
}
const directory_entry &directory_iterator::__dereference() const {
  static auto f = (const void *(*)(const void *))aot_libcxx("_ZNKSt3__14__fs10filesystem18directory_iterator13__dereferenceEv");
  return __dir_stream::aot_entry(f(this));
}

AOT_EH recursive_directory_iterator::recursive_directory_iterator(const path &p, directory_options o, error_code *ec) {
  AOT_FN(AOT_FSN("28recursive_directory_iteratorC1ERKNS1_4pathENS1_17directory_optionsEPNS_10error_codeE"));
  AOT_B(p);
  aot_call(f, (aot_u64)this, (aot_u64)&bp, (aot_u64)o, (aot_u64)ec);
  aot_ec(ec);
}
AOT_EH recursive_directory_iterator &recursive_directory_iterator::__increment(error_code *ec) {
  AOT_FN(AOT_FSN("28recursive_directory_iterator11__incrementEPNS_10error_codeE"));
  aot_call(f, (aot_u64)this, (aot_u64)ec);
  aot_ec(ec);
  return *this;
}
AOT_EH void recursive_directory_iterator::__pop(error_code *ec) {
  AOT_FN(AOT_FSN("28recursive_directory_iterator5__popEPNS_10error_codeE"));
  aot_call(f, (aot_u64)this, (aot_u64)ec);
  aot_ec(ec);
}
const directory_entry &recursive_directory_iterator::__dereference() const {
  static auto f = (const void *(*)(const void *))aot_libcxx("_ZNKSt3__14__fs10filesystem28recursive_directory_iterator13__dereferenceEv");
  return __dir_stream::aot_entry(f(this));
}
} // namespace filesystem
} // namespace __fs

// --- other members that take a string: the dylib's const char * overloads ---
locale::locale(const string &name) : locale(name.c_str()) {}
locale::locale(const locale &other, const string &name, category c) : locale(other, name.c_str(), c) {}

} // namespace __1

logic_error::logic_error(const string &s) : logic_error(s.c_str()) {}
runtime_error::runtime_error(const string &s) : runtime_error(s.c_str()) {}

} // namespace std

// long double is a double on arm64 and the x87 type on x86_64: arm code passes (d0) and wants back (d0, or 8 bytes
// through a pointer) a double where x86_64 libc++'s long double members use the x87 value, on the stack, in st0, or
// 10 bytes through the pointer. These take the double under the long double names; what arm64 libc++ computes
// with its long double, which is that double, is the double version's result.
std::string aot_to_string_ld(double v) __asm__("__ZNSt3__19to_stringEe");
std::string aot_to_string_ld(double v) { return std::to_string(v); }

double aot_stold(const std::string &s, size_t *i) __asm__("__ZNSt3__15stoldERKNS_12basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEEEPm");
double aot_stold(const std::string &s, size_t *i) { return std::stod(s, i); }

std::ostream &aot_put_ld(std::ostream *os, double v) __asm__("__ZNSt3__113basic_ostreamIcNS_11char_traitsIcEEElsEe");
std::ostream &aot_put_ld(std::ostream *os, double v) { return *os << v; }
std::wostream &aot_wput_ld(std::wostream *os, double v) __asm__("__ZNSt3__113basic_ostreamIwNS_11char_traitsIwEEElsEe");
std::wostream &aot_wput_ld(std::wostream *os, double v) { return *os << v; }
std::istream &aot_get_ld(std::istream *is, double *v) __asm__("__ZNSt3__113basic_istreamIcNS_11char_traitsIcEEErsERe");
std::istream &aot_get_ld(std::istream *is, double *v) { return *is >> *v; }
std::wistream &aot_wget_ld(std::wistream *is, double *v) __asm__("__ZNSt3__113basic_istreamIwNS_11char_traitsIwEEErsERe");
std::wistream &aot_wget_ld(std::wistream *is, double *v) { return *is >> *v; }

// basic_ifstream/ofstream<char>::open(const string &, openmode): members of templates the dylib instantiates
#define AOT_FOPEN(fn, cls)                                                                                           \
  extern "C" void fn##_c(void *f, const char *name, unsigned mode) __asm__(                                         \
      "__ZNSt3__114" #cls "IcNS_11char_traitsIcEEE4openEPKcj");                                                       \
  extern "C" void fn(void *f, const std::string &name, unsigned mode) __asm__(                                       \
      "__ZNSt3__114" #cls "IcNS_11char_traitsIcEEE4openERKNS_12basic_stringIcS2_NS_9allocatorIcEEEEj");              \
  void fn(void *f, const std::string &name, unsigned mode) { fn##_c(f, name.c_str(), mode); }
AOT_FOPEN(aot_ifstream_open, basic_ifstream)
AOT_FOPEN(aot_ofstream_open, basic_ofstream)

// random_device(const string &token): the default constructor passes "/dev/urandom" as a string built inline. The
// dylib only compares the token (and throws system_error for any other).
#define AOT_RD(n) "_ZNSt3__113random_deviceC" #n "ERKNS_12basic_stringIcNS_11char_traitsIcEENS_9allocatorIcEEEE"
#define AOT_RD_CTOR(fn, n)                                                                                           \
  extern "C" AOT_EH void fn(void *self, const std::string &token) __asm__("_" AOT_RD(n));                           \
  void fn(void *self, const std::string &token) {                                                                    \
    AOT_FN(AOT_RD(n));                                                                                                \
    aot_borrow b(token);                                                                                         \
    aot_call(f, (aot_u64)self, (aot_u64)&b);                                                                          \
  }
AOT_RD_CTOR(aot_random_device_c1, 1)
AOT_RD_CTOR(aot_random_device_c2, 2)
