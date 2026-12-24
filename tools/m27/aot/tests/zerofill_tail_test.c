// Zero-fill memory of a program whose __DATA is followed in the file by another segment (`-sectcreate`): 27.3's
// screencaptureui has a picture there. m27aot's fixup chains counted __DATA's zero-fill pages too, dyld has the kernel
// map every counted page from the file, and the program found the picture's bytes in its variables (a dispatch_once
// token among them: SIGILL at every start). Both lines must match the native run. Build and run:
// yes picture | head -c 262144 > /tmp/zft.bin
// clang -arch arm64e -O2 tests/zerofill_tail_test.c -o /tmp/zft -Wl,-sectcreate,_TEXT,picture,/tmp/zft.bin
// m27aot /tmp/zft -o /tmp/zft.x86 --work /tmp/zft.work; arch -x86_64 /tmp/zft.x86; /tmp/zft
#include <mach-o/dyld.h>
#include <mach-o/fixup-chains.h>
#include <mach-o/loader.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

static unsigned char zero[200000];
const char *volatile word = "a pointer dyld has to rebase";

int main(void) {
  size_t bad = 0;
  volatile unsigned char *z = zero;
  for (size_t i = 0; i < sizeof zero; i++) bad += z[i] != 0;
  printf("%s, %zu bytes of the zero-fill array are not zero\n", word, bad);

  const struct mach_header_64 *h = (const void *)_dyld_get_image_header(0);
  const struct segment_command_64 *seg[32], *le = 0;
  const struct linkedit_data_command *cf = 0;
  int n = 0;
  const struct load_command *c = (const void *)(h + 1);
  for (uint32_t i = 0; i < h->ncmds; i++, c = (const void *)((const char *)c + c->cmdsize)) {
    if (c->cmd == LC_SEGMENT_64 && n < 32) {
      seg[n++] = (const void *)c;
      if (!strcmp(seg[n - 1]->segname, SEG_LINKEDIT)) le = seg[n - 1];
    }
    if (c->cmd == LC_DYLD_CHAINED_FIXUPS) cf = (const void *)c;
  }
  if (!le || !cf) return puts("no chained fixups"), 1;
  const char *base = (const char *)h + (le->vmaddr - 0x100000000ull) + (cf->dataoff - le->fileoff);
  const struct dyld_chained_starts_in_image *st =
      (const void *)(base + ((const struct dyld_chained_fixups_header *)base)->starts_offset);
  int over = 0;
  for (uint32_t i = 0; i < st->seg_count && i < (uint32_t)n; i++) {
    if (!st->seg_info_offset[i]) continue;
    const struct dyld_chained_starts_in_segment *s = (const void *)((const char *)st + st->seg_info_offset[i]);
    over += (uint64_t)s->page_count * s->page_size >= seg[i]->filesize + s->page_size;
  }
  printf("%d segments count pages the file has no bytes for\n", over);
  return 0;
}
