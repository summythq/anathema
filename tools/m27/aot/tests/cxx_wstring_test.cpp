// std::wstring through libc++'s out-of-line members. Apple's arm64 libc++ lays out wstring like string (the
// alternate layout, KNOWN-ISSUES C3) and x86_64's does not, and the arm code works on its strings inline: the members
// libc++.dylib exports for basic_string<wchar_t> (assign, append, insert, replace, erase, reserve, push_back,
// __grow_by, operator=) have to be rt/aot_cxx.cpp's. wxWidgets' wxString is a std::wstring: Audacity 4 aborted in a
// static initializer (wxCSConv, "pointer being freed was not allocated") on a wstring the dylib had written in its
// layout. The globals here are set up the same way, before main.
// Build: clang++ -target arm64-apple-macos14 -O1 -std=c++17 tests/cxx_wstring_test.cpp -o cxx_wstring_test
// (on Linux add -isysroot <MacOSX.sdk> -fuse-ld=lld). The translation's output has to match cxx_wstring_test.expected.
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>

// like wxString::ToAscii: a malloc'd narrow copy the caller frees
static char *to_ascii(const std::wstring &w) {
  char *p = (char *)malloc(w.size() + 1);
  for (size_t i = 0; i < w.size(); i++)
    p[i] = w[i] < 0x80 ? (char)w[i] : '_';
  p[w.size()] = 0;
  return p;
}
static void put(int n, const std::wstring &w) {
  char *a = to_ascii(w);
  printf("%d [%s] %zu\n", n, a, w.size());
  free(a);
}

// a charset name set in a static initializer, as wxMBConv_iconv's ms_wcCharsetName is
static std::wstring charset;
static std::wstring long_name;
static struct Init {
  Init() {
    charset = L"UCS-4LE";
    long_name.assign(L"a wide string long enough to live on the heap");
  }
} init;

int main(int argc, char **argv) {
  put(1, charset);
  put(2, long_name);
  std::wstring s = L"short";
  s.append(L" plus a fairly long tail that forces a heap allocation", 30 + argc);
  put(3, s);
  std::wstring t = L"ab";
  t.push_back(L'c');
  t.append(2, L'z');
  t.reserve(100);
  put(4, t);
  std::wstring u;
  u.assign(L"assigned via out-of-line call");
  u.insert(0, L"<<");
  u.erase(2, 9);
  u.replace(0, 2, L"[[");
  put(5, u);
  printf("6 %zu %zu %d\n", u.find(L'o'), u.rfind(L"call"), u.compare(L"[[via out-of-line call"));
  std::wstring v;
  v = long_name;
  v += L" and more";
  v.append(u, 2, 3);
  put(7, v);
  charset = L"UCS4";
  put(8, charset);
  return 0;
}
