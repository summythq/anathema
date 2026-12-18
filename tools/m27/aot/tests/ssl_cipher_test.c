// SSLCipherSuite is 16 bits wide on arm64 macOS and 32 on x86_64 (Security/CipherSuite.h). An arm64 caller sizes its
// arrays for 2-byte entries; the x86_64 SecureTransport the translation calls writes 4-byte ones unless the bridge
// converts (KeyEcho: a damaged heap). Each array here is exactly the size the count says, followed by guard bytes.
// Build: clang -target arm64-apple-macos14 -O1 tests/ssl_cipher_test.c -framework Security -framework CoreFoundation -o sct
//        (Linux: -isysroot $SDK -fuse-ld=lld -w)
// Expected output: tests/ssl_cipher_test.expected (counts are not printed: they depend on the system)
#include <Security/SecureTransport.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define GUARD 16

static int guard_ok(const unsigned char *g) {
  for (int i = 0; i < GUARD; i++)
    if (g[i] != 0xa5) return 0;
  return 1;
}

// an array of n entries followed by guard bytes
static SSLCipherSuite *alloc_guarded(size_t n) {
  unsigned char *p = malloc(n * sizeof(SSLCipherSuite) + GUARD);
  memset(p, 0, n * sizeof(SSLCipherSuite));
  memset(p + n * sizeof(SSLCipherSuite), 0xa5, GUARD);
  return (SSLCipherSuite *)p;
}

int main(void) {
  printf("SSLCipherSuite is %zu bytes\n", sizeof(SSLCipherSuite));
  SSLContextRef ctx = SSLCreateContext(NULL, kSSLClientSide, kSSLStreamType);
  if (!ctx) {
    printf("no context\n");
    return 1;
  }
  size_t n = 0;
  OSStatus st = SSLGetNumberSupportedCiphers(ctx, &n);
  printf("supported count: %s\n", st == 0 && n > 0 ? "ok" : "FAIL");
  SSLCipherSuite *sup = alloc_guarded(n);
  size_t got = n;
  st = SSLGetSupportedCiphers(ctx, sup, &got);
  int vals = got == n;
  for (size_t i = 0; i < got; i++) vals &= sup[i] != 0;
  printf("supported: status %d, count %s, values %s, guard %s\n", (int)st, got == n ? "ok" : "FAIL", vals ? "ok" : "FAIL",
         guard_ok((unsigned char *)(sup + n)) ? "ok" : "OVERWRITTEN");

  size_t ne = 0;
  st = SSLGetNumberEnabledCiphers(ctx, &ne);
  printf("enabled count: %s\n", st == 0 && ne > 0 ? "ok" : "FAIL");
  SSLCipherSuite *en = alloc_guarded(ne);
  got = ne;
  st = SSLGetEnabledCiphers(ctx, en, &got);
  vals = got == ne;
  for (size_t i = 0; i < got; i++) vals &= en[i] != 0;
  printf("enabled: status %d, count %s, values %s, guard %s\n", (int)st, got == ne ? "ok" : "FAIL", vals ? "ok" : "FAIL",
         guard_ok((unsigned char *)(en + ne)) ? "ok" : "OVERWRITTEN");

  // enable three of them and read them back
  SSLCipherSuite three[3] = {en[0], en[1], en[2]};
  st = SSLSetEnabledCiphers(ctx, three, 3);
  SSLCipherSuite *back = alloc_guarded(3);
  got = 3;
  OSStatus st2 = SSLGetEnabledCiphers(ctx, back, &got);
  int same = got == 3 && back[0] == three[0] && back[1] == three[1] && back[2] == three[2];
  printf("set three: status %d/%d, read back %s, guard %s\n", (int)st, (int)st2, same ? "same" : "DIFFERENT",
         guard_ok((unsigned char *)(back + 3)) ? "ok" : "OVERWRITTEN");

  // no handshake yet: an error, and the 2 bytes after the value stay as they were
  struct {
    SSLCipherSuite cs;
    unsigned char guard[GUARD];
  } neg;
  neg.cs = 0x1234;
  memset(neg.guard, 0xa5, GUARD);
  st = SSLGetNegotiatedCipher(ctx, &neg.cs);
  printf("negotiated before a handshake: %s, guard %s\n", st != 0 ? "error" : "no error", guard_ok(neg.guard) ? "ok" : "OVERWRITTEN");
  CFRelease(ctx);
  return 0;
}
