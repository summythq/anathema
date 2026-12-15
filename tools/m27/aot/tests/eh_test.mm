// C++ and Objective-C exceptions through lifted code (rt/aot_eh.c, lift.rs eh_check). Every line the
// recompiled binary prints must match the native run; tests/eh_test.expected is that output.
//
// Build (macOS):  clang++ -arch arm64 -O1 -std=c++17 -fno-objc-arc tests/eh_test.mm -framework Foundation -o /tmp/eht
// Build (Linux):  clang++ -target arm64-apple-macos14 -isysroot $SDK -fuse-ld=lld -O1 -std=c++17 -fno-objc-arc
//                 tests/eh_test.mm -framework Foundation -o eht
// Run:  m27aot eht -o eht.x86 --work w;  ./eht.x86 | cmp - tests/eh_test.expected
//       ./eht.x86 uncaught   must end in libc++abi's "terminating due to uncaught exception of type std::runtime_error: boom"
//       ./eht.x86 noexcept   must end in "terminating due to uncaught exception of type int"
//       ./eht.x86 dispatch   must end in the same std::runtime_error report (SIGABRT, not SIGSEGV: see eh_dead_end_above)
// M27AOT_EH_TRACE=1 makes the runtime log each frame the exception passes.
#import <Foundation/Foundation.h>
#include <cstdio>
#include <exception>
#include <stdexcept>
#include <string>

static int live; // Guards alive: 0 again after every test, or a cleanup was skipped

struct Guard {
  const char *n;
  explicit Guard(const char *n) : n(n) { live++; }
  ~Guard() {
    live--;
    printf("  ~%s\n", n);
  }
};

__attribute__((noinline)) static long opaque(long v) {
  __asm__ volatile("");
  return v;
}

__attribute__((noinline)) static void thrower(int k) {
  Guard g("thrower");
  if (k == 1) throw 42;
  if (k == 2) throw std::runtime_error("boom");
  if (k == 3) throw std::string("a string");
  if (k == 4) [NSException raise:@"TestException" format:@"number %d", 7];
  if (k == 5) [@[] objectAtIndex:3]; // Foundation throws: x86 code, called from lifted code
  printf("  thrower returns\n");
}

// a frame that only has a cleanup
__attribute__((noinline)) static void middle(int k) {
  Guard g("middle");
  thrower(k);
  printf("  middle returns\n");
}

// A frame that keeps six values in callee-saved registers across the call: its prologue saves x19..x24,
// and the unwind has to give them back to the caller.
__attribute__((noinline)) static long clobber(int k) {
  long v[6];
  for (int i = 0; i < 6; i++) v[i] = opaque(100 + i);
  thrower(k);
  long s = 0;
  for (int i = 0; i < 6; i++) s += opaque(v[i]);
  return s;
}

// The same with an unwind rule the compact encoding cannot say (no frame pointer, x30 and x19 at odd
// places): the linker keeps its FDE, and the runtime has to run the CFI.
extern "C" void dwarf_frame(void (*fn)(int), int k);
__asm__(".text\n.p2align 2\n.globl _dwarf_frame\n_dwarf_frame:\n"
        "\t.cfi_startproc\n"
        "\tsub sp, sp, #48\n\t.cfi_def_cfa_offset 48\n"
        "\tstr x30, [sp, #8]\n\t.cfi_offset w30, -40\n"
        "\tstr x19, [sp, #24]\n\t.cfi_offset w19, -24\n"
        "\tstr d8, [sp, #32]\n\t.cfi_offset b8, -16\n"
        "\tmov x19, #0x1234\n\tfmov d8, x19\n"
        "\tmov x9, x0\n\tmov w0, w1\n\tblr x9\n"
        "\tldr d8, [sp, #32]\n\tldr x19, [sp, #24]\n\tldr x30, [sp, #8]\n"
        "\tadd sp, sp, #48\n\t.cfi_def_cfa_offset 0\n\t.cfi_restore w30\n\t.cfi_restore w19\n\t.cfi_restore b8\n"
        "\tret\n\t.cfi_endproc\n");

__attribute__((noinline)) static long regs_test(int which, long a, long b, long c, long d, double e) {
  long r = 0;
  try {
    if (which == 0) r = clobber(1);
    else dwarf_frame(thrower, 1);
  } catch (int v) {
    r = v;
  }
  return r + a * 3 + b * 5 + c * 7 + d * 11 + (long)(e * 13); // 42 + 3 + 10 + 21 + 44 + 65 = 185
}

struct Nest {
  ~Nest() {
    try {
      thrower(1);
    } catch (int v) {
      printf("  nested caught %d\n", v);
    }
  }
};

__attribute__((noinline)) static void no_throw_allowed() noexcept { middle(1); }

static void done(int n) {
  printf("%d: live=%d\n", n, live);
  fflush(stdout);
}

int main(int argc, char **argv) {
  setvbuf(stdout, NULL, _IOLBF, 0);
  if (argc > 1 && !strcmp(argv[1], "uncaught")) {
    middle(2);
    return 1;
  }
  if (argc > 1 && !strcmp(argv[1], "dispatch")) {
    // libdispatch's client callout ends the search: no handler past it is ever reached
    try {
      dispatch_sync_f(dispatch_queue_create("eh", NULL), NULL, [](void *) { middle(2); });
    } catch (...) {
      printf("caught past libdispatch\n");
    }
    return 1;
  }
  if (argc > 1 && !strcmp(argv[1], "noexcept")) {
    no_throw_allowed();
    return 1;
  }
  NSAutoreleasePool *pool = [NSAutoreleasePool new];

  middle(0);
  done(0);

  try {
    middle(1);
  } catch (int v) {
    printf("caught int %d\n", v);
  }
  done(1);

  try {
    middle(2);
  } catch (const std::exception &e) {
    printf("caught std::exception: %s\n", e.what());
  }
  done(2);

  try {
    try {
      middle(3);
    } catch (int) {
      printf("WRONG: int\n");
    } catch (const std::exception &) {
      printf("WRONG: exception\n");
    }
  } catch (const std::string &s) {
    printf("caught std::string: %s\n", s.c_str());
  }
  done(3);

  try {
    try {
      middle(1);
    } catch (...) {
      printf("catch-all, rethrowing\n");
      throw;
    }
  } catch (int v) {
    printf("caught again %d\n", v);
  }
  done(4);

  @try {
    middle(4);
  } @catch (NSString *s) {
    printf("WRONG: NSString\n");
  } @catch (NSException *e) {
    printf("caught %s: %s\n", e.name.UTF8String, e.reason.UTF8String);
  } @finally {
    printf("finally\n");
  }
  done(5);

  @try {
    middle(5);
  } @catch (NSException *e) {
    printf("caught %s\n", e.name.UTF8String);
  }
  done(6);

  // arm -> Foundation -> arm block -> throw: the exception crosses x86 frames on its way to the handler
  try {
    [@[ @1, @2, @3 ] enumerateObjectsUsingBlock:^(id o, NSUInteger i, BOOL *stop) {
      Guard g("block");
      printf("  block %lu\n", (unsigned long)i);
      if (i == 1) middle(2);
    }];
  } catch (const std::exception &e) {
    printf("caught through Foundation: %s\n", e.what());
  }
  done(7);

  @try {
    [@[ @1, @2 ] enumerateObjectsUsingBlock:^(id o, NSUInteger i, BOOL *stop) {
      @try {
        middle(4);
      } @finally {
        printf("  inner finally\n");
      }
    }];
  } @catch (id e) {
    printf("caught id through Foundation: %s\n", [[e name] UTF8String]);
  }
  done(8);

  printf("registers: %ld\n", regs_test(0, opaque(1), opaque(2), opaque(3), opaque(4), (double)opaque(5)));
  done(9);
  printf("registers, dwarf frame: %ld\n", regs_test(1, opaque(1), opaque(2), opaque(3), opaque(4), (double)opaque(5)));
  done(10);

  try {
    Nest n;
    middle(2);
  } catch (const std::exception &e) {
    printf("caught after nested: %s\n", e.what());
  }
  done(11);

  std::exception_ptr kept;
  try {
    middle(2);
  } catch (...) {
    kept = std::current_exception();
  }
  try {
    std::rethrow_exception(kept);
  } catch (const std::runtime_error &e) {
    printf("caught rethrown exception_ptr: %s\n", e.what());
  }
  kept = nullptr;
  done(12);

  NSObject *lock = [NSObject new];
  @try {
    @synchronized(lock) {
      middle(4);
    }
  } @catch (NSException *e) {
    printf("caught out of @synchronized: %s\n", e.name.UTF8String);
  }
  @synchronized(lock) {
    printf("lock is free\n");
  }
  [lock release];
  done(13);

  // many in a row: nothing leaks from one into the next
  long sum = 0;
  for (int i = 0; i < 1000; i++) {
    try {
      if (i & 1) throw i;
      [NSException raise:@"Loop" format:@"%d", i];
    } catch (int v) {
      sum += v;
    } catch (NSException *e) {
      sum += 1;
    }
  }
  printf("loop sum %ld\n", sum); // 250000 + 500
  done(14);

  [pool drain];
  printf("end\n");
  return 0;
}
