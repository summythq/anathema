// A program with classic LC_DYLD_INFO (rebase, bind, weak bind and lazy bind opcodes, __stub_helper) instead of chained
// fixups, the form of older and some Rust-linked binaries (Anathema's update helper, Automator Application Stub). Before,
// m27aot dropped all of it without a word and the result died on its first call.
// Build (macOS):  clang++ -arch arm64 -O1 -std=c++17 -Wl,-no_fixup_chains -Wl,-U,_no_such_function_anywhere tests/classic_info_test.mm -framework Foundation -o ci
// Build (Linux):  clang++ -target arm64-apple-macos11 -isysroot $SDK -nostdinc++ -isystem $SDK/usr/include/c++/v1
//                 -fuse-ld=lld -O1 -std=c++17 -Wl,-no_fixup_chains -Wl,-U,_no_such_function_anywhere tests/classic_info_test.mm -framework Foundation -o ci
// Run:  m27aot ci -o ci.x86 --work w;  ./ci.x86 must end in "all ok"
#import <Foundation/Foundation.h>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <dlfcn.h>
#include <string>
#include <vector>

static int bad;
static void ok(const char *what, bool good) { printf("%-12s %s\n", what, good ? "ok" : "WRONG"); fflush(stdout); bad |= !good; }

// rebases: runs, and slots with gaps between them
static int a1 = 1, a2 = 2, a3 = 3;
static int *const run[] = {&a1, &a2, &a3, &a1, &a2, &a3, &a1, &a2, &a3, &a1, &a2, &a3, &a1, &a2, &a3, &a1, &a2, &a3};
static struct { int *p; long n; } gaps[] = {{&a1, 10}, {&a2, 20}, {&a3, 30}, {&a1, 40}};
// binds: data, with an addend, and a run of one symbol
extern "C" char **environ;
// const or not by SDK, so under a name of its own
extern "C" const double version_number __asm("_NSFoundationVersionNumber");
static const double *version = &version_number;
static const char *inside = (const char *)&version_number + 4;
static void (*frees[])(void *) = {free, free, free, free};
static struct { size_t (*f)(const char *); long n; } lens[] = {{strlen, 1}, {strlen, 2}, {strlen, 3}};
// missing, weak
extern "C" int no_such_function_anywhere(void) __attribute__((weak_import));
// weak definitions, bound by name
template <class T> struct Counter { static int n; virtual ~Counter() { n++; } virtual int kind() { return sizeof(T); } };
template <class T> int Counter<T>::n = 5;
void *operator new[](size_t n) { Counter<long>::n++; return malloc(n); }
void operator delete[](void *p) noexcept { free(p); }
// a constructor, and an exported function found by name
static int early;
__attribute__((constructor)) static void init() { early = 7; }
extern "C" __attribute__((visibility("default"), used)) int exported(int x) { return x + early; }

@interface Thing : NSObject
@property(copy) NSString *name;
@end
@implementation Thing
- (NSString *)describe:(int)n { return [NSString stringWithFormat:@"%@ %d %.1f", self.name, n, 2.5]; }
@end

int main(int argc, char **argv) {
  ok("rebase run", *run[0] == 1 && *run[17] == 3 && *run[9] == 1);
  ok("rebase gaps", *gaps[0].p == 1 && gaps[3].n == 40 && *gaps[2].p == 3);
  ok("bind data", *version == NSFoundationVersionNumber && inside == (const char *)version + 4 && environ);
  ok("bind run", frees[0] == frees[3] && frees[1] == free);
  ok("bind gaps", lens[0].f("abc") == 3 && lens[2].f("abcd") == 4 && lens[1].n == 2);
  ok("weak import", argc < 0 ? no_such_function_anywhere() : &no_such_function_anywhere == nullptr);
  char b[64];
  ok("lazy call", snprintf(b, sizeof b, "%s %d %.2f", "x", 5, 1.25) == 8 && !strcmp(b, "x 5 1.25"));
  { Counter<int> c; Counter<char> d; Counter<int> *p = &c; ok("vtable", p->kind() == 4 && d.kind() == 1); }
  ok("weak data", Counter<int>::n == 6 && Counter<char>::n == 6);
  char *volatile block = new char[100];
  delete[] block;
  ok("weak def", Counter<long>::n == 6);
  std::vector<std::string> v{"one", "two"};
  v.push_back(std::string("thr") + "ee");
  ok("c++", v[2] == "three" && v.size() == 3);
  ok("exported", ((int (*)(int))dlsym(RTLD_DEFAULT, "exported"))(1) == 8);
  @autoreleasepool {
    Thing *t = [Thing new];
    t.name = @"thing";
    ok("objc", [[t describe:4] isEqualToString:@"thing 4 2.5"]);
  }
  int caught = 0;
  try { throw std::string("boom"); } catch (const std::string &e) { caught = e == "boom"; }
  ok("exception", caught);
  puts(bad ? "FAILED" : "all ok");
  return bad;
}
