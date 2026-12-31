// Lazily loaded dylibs (macOS 27 `-lazy-l`, LC_LAZY_LOAD_DYLIB_INFO): 27.3's xpcproxy, nsurlsessiond and Preview have
// them. The blob sits in the input's __LINKEDIT, which m27aot rebuilds (x86_64 dyld asserted "range.fileOffset >=
// _linkeditFileOffset" in _dyld_lazy_load, so every job whose xpcproxy took a lazy symbol, spindump among them, died),
// and the slots in __DATA,__lazy_load_got are an arm64e-signed chain ("arm64e signing on non-arm64e" once past that).
// Three symbols make a three-entry chain. The first call of a library goes through `_dyld_lazy_load`, which has to keep the
// registers its thunk does not save: compress2's third to fifth argument (xpcproxy's login item path was 0x1b6), so that
// call comes first. Every line must match the native run. Build and run:
// clang -arch arm64e -O2 tests/lazy_load_test.c -o /tmp/llt -Wl,-lazy-lz
// m27aot /tmp/llt -o /tmp/llt.x86 --work /tmp/llt.work; arch -x86_64 /tmp/llt.x86; /tmp/llt
#include <stdio.h>
#include <zlib.h>

int main(void) {
  Bytef out[64] = {0};
  uLongf n = sizeof out;
  int r = compress2(out, &n, (const Bytef *)"anathema anathema anathema", 26, 9);
  printf("compress2 %d, %lu bytes, %02x %02x\n", r, n, out[0], out[1]);
  printf("zlib %s\n", zlibVersion());
  printf("crc32 %lx\n", crc32(0, (const Bytef *)"anathema", 8));
  printf("adler32 %lx\n", adler32(1, (const Bytef *)"anathema", 8));
  return 0;
}
