// dsmos IN OUT: decrypt the SG_PROTECTED_VERSION_1 segments of a thin x86_64 Mach-O and clear the flag.
// Apple's "Dont Steal Mac OS X" protection leaves the first 3 pages of a protected segment in the clear and
// encrypts every later 4 KiB page with Blowfish-CBC, zero IV, keyed with the 64-byte SMC OS key. This is the
// path the DSMOS kext's page_transform takes for the crypt_ops cookie 0x2e69cf40 that xnu passes.
#include <openssl/blowfish.h>
#include <mach-o/loader.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static const char KEY[] = "ourhardworkbythesewordsguardedpleasedontsteal(c)AppleComputerInc";

static BF_KEY bk;

static void page(const unsigned char *in, unsigned char *out) {
	unsigned char iv[8] = {0};
	BF_cbc_encrypt(in, out, 4096, &bk, iv, BF_DECRYPT);
}

int main(int argc, char **argv) {
	if (argc != 3) return 2;
	FILE *f = fopen(argv[1], "rb");
	if (!f) return 1;
	fseek(f, 0, SEEK_END);
	long n = ftell(f);
	fseek(f, 0, SEEK_SET);
	unsigned char *d = malloc(n);
	if (fread(d, 1, n, f) != (size_t)n) return 1;
	fclose(f);
	struct mach_header_64 *mh = (void *)d;
	if (mh->magic != MH_MAGIC_64) { fprintf(stderr, "not a thin 64-bit Mach-O\n"); return 1; }
	BF_set_key(&bk, 64, (const unsigned char *)KEY);
	unsigned char *lc = d + sizeof *mh;
	int segs = 0, pages = 0;
	for (uint32_t i = 0; i < mh->ncmds; i++, lc += ((struct load_command *)lc)->cmdsize) {
		struct segment_command_64 *sc = (void *)lc;
		if (sc->cmd != LC_SEGMENT_64 || !(sc->flags & SG_PROTECTED_VERSION_1)) continue;
		for (uint64_t off = 0x3000; off + 4096 <= sc->filesize; off += 4096) {
			unsigned char *p = d + sc->fileoff + off, out[4096];
			page(p, out);
			memcpy(p, out, 4096);
			pages++;
		}
		sc->flags &= ~SG_PROTECTED_VERSION_1;
		segs++;
	}
	f = fopen(argv[2], "wb");
	fwrite(d, 1, n, f);
	fclose(f);
	printf("dsmos: %d protected segment(s), %d pages decrypted\n", segs, pages);
	return 0;
}
