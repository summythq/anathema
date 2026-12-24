// cachefix.c: the two changes the desktop on the card needs in the main file of macOS's shared cache (26C5056a and 26C62), and back again.
//
//   cachefix state FILE          what is in it: "software" (as installed), "card" (both changes made); anything else is refused
//   cachefix build FILE          which macOS it is from, by the cache's own UUID; a macOS that is not in the table below is refused, by every command
//   cachefix make SRC DST        writes DST, SRC with both changes. SRC must be "software"
//   cachefix back SRC DST        writes DST, SRC without them. SRC must be "card". Gives the same bytes "make" started from
//   cachefix try FILE            macOS only: has the kernel take the file's signature and check every page of code with it, as dyld would
//
// The changes (docs/DESKTOP-TU116.md):
//   26C5056a   26C62
//   127250272  127225696  31 c0 c3 -> 80 3d 16   CoreDisplay's UseIOPresentment() gets its own first bytes back (the installer had made it answer "no")
//   128108660  128084084  01 -> 02               CoreDisplay's class for a framebuffer whose maker it does not know: as for a built-in GPU
// and the SHA-256 of the two 4 KiB pages they are in, in the file's own code directory. Nothing else differs, so the size and every other page stay.
// The file is no longer Apple's, and was not before: the installer had signed it again, without a certificate.
//
// Every page of SRC is checked against its code directory while it is read, and all of DST is read again and checked after it was written.
// Exit: 0 done, 1 refused (nothing written, or DST removed), 2 wrong call. MIT licence.
#ifdef __APPLE__
#include <CommonCrypto/CommonDigest.h>
#endif
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

enum { PAGE = 4096, CHUNK = 1024 * PAGE, SITES = 2 };
struct Site { uint64_t at; const char *what; unsigned n, nb, na; uint8_t soft[3], card[3], before[16], after[16]; };
// one entry for each macOS, found in that macOS's own file; no address is carried over from one to the other (docs/26C62.md)
static const struct Build { const char *name; uint8_t uuid[16]; struct Site site[SITES]; } kBuild[] = {
	{ "26C5056a", { 0x51, 0x10, 0x77, 0x03, 0x62, 0xba, 0x38, 0xcd, 0x88, 0xa0, 0x69, 0xb9, 0x85, 0xb6, 0x4f, 0x5a }, {
	{ 127250272, "UseIOPresentment", 3, 8, 10, { 0x31, 0xc0, 0xc3 }, { 0x80, 0x3d, 0x16 }, { 0x14, 0xef, 0xff, 0xff, 0, 0, 0, 0 },
	  { 0xe0, 0xe0, 0x3b, 0x01, 0x75, 0x51, 0x48, 0x83, 0x3d, 0xf7 } },
	{ 128108660, "vendor class", 1, 8, 13, { 1 }, { 2 }, { 0x48, 0x83, 0xf8, 0xff, 0x0f, 0x94, 0xc0, 0xb9 },
	  { 0, 0, 0, 0x41, 0xbf, 0x08, 0, 0, 0, 0x44, 0x0f, 0x44, 0xf9 } } } },
	{ "26C62", { 0x2f, 0xaf, 0x0e, 0x8b, 0x21, 0x09, 0x3e, 0x8d, 0xa5, 0x87, 0xe0, 0x88, 0x5e, 0x36, 0x9d, 0x8f }, {
	{ 127225696, "UseIOPresentment", 3, 8, 10, { 0x31, 0xc0, 0xc3 }, { 0x80, 0x3d, 0x16 }, { 0x14, 0xef, 0xff, 0xff, 0x00, 0x00, 0x00, 0x00 }, { 0x40, 0xe1, 0x3b, 0x01, 0x75, 0x51, 0x48, 0x83, 0x3d, 0xf7 } },
	{ 128084084, "vendor class", 1, 8, 13, { 1 }, { 2 }, { 0x48, 0x83, 0xf8, 0xff, 0x0f, 0x94, 0xc0, 0xb9 }, { 0x00, 0x00, 0x00, 0x41, 0xbf, 0x08, 0x00, 0x00, 0x00, 0x44, 0x0f, 0x44, 0xf9 } } } },
};

// ---- SHA-256 (FIPS 180-4): macOS's own on the Mac, which uses the processor's instructions for it; elsewhere, for the tests, this one
#ifdef __APPLE__
typedef CC_SHA256_CTX Sha;
static void constants(void) {}
static void shaStart(Sha *s) { CC_SHA256_Init(s); }
static void shaAdd(Sha *s, const uint8_t *p, size_t n) { CC_SHA256_Update(s, p, (CC_LONG)n); } // at most one CHUNK or the signature
static void shaEnd(Sha *s, uint8_t out[32]) { CC_SHA256_Final(out, s); }
#else
typedef struct { uint32_t h[8]; uint64_t n; uint8_t b[64]; } Sha;
static uint32_t K[64], H0[8];
static void constants(void) // the first 32 bits of the fractions of the primes' cube and square roots, by whole numbers
{
	int n = 0;
	for (uint32_t p = 2; n < 64; p++) {
		int prime = 1;
		for (uint32_t d = 2; d * d <= p; d++) if (p % d == 0) prime = 0;
		if (!prime) continue;
		unsigned __int128 lo = 0, hi = (unsigned __int128)8 << 32, t = (unsigned __int128)p << 96; // x^3 <= p * 2^96
		while (hi - lo > 1) { unsigned __int128 m = (lo + hi) / 2; if (m * m * m <= t) lo = m; else hi = m; }
		K[n] = (uint32_t)lo;
		if (n < 8) {
			lo = 0; hi = (unsigned __int128)8 << 32; t = (unsigned __int128)p << 64;
			while (hi - lo > 1) { unsigned __int128 m = (lo + hi) / 2; if (m * m <= t) lo = m; else hi = m; }
			H0[n] = (uint32_t)lo;
		}
		n++;
	}
}
#define R(x, n) ((x) >> (n) | (x) << (32 - (n)))
static void block(Sha *s, const uint8_t *p)
{
	uint32_t w[64], v[8];
	for (int i = 0; i < 16; i++) w[i] = (uint32_t)p[4 * i] << 24 | p[4 * i + 1] << 16 | p[4 * i + 2] << 8 | p[4 * i + 3];
	for (int i = 16; i < 64; i++) w[i] = w[i - 16] + (R(w[i - 15], 7) ^ R(w[i - 15], 18) ^ w[i - 15] >> 3) + w[i - 7] + (R(w[i - 2], 17) ^ R(w[i - 2], 19) ^ w[i - 2] >> 10);
	memcpy(v, s->h, 32);
	for (int i = 0; i < 64; i++) {
		uint32_t a = v[7] + (R(v[4], 6) ^ R(v[4], 11) ^ R(v[4], 25)) + ((v[4] & v[5]) ^ (~v[4] & v[6])) + K[i] + w[i];
		uint32_t b = (R(v[0], 2) ^ R(v[0], 13) ^ R(v[0], 22)) + ((v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]));
		memmove(v + 1, v, 28); v[4] += a; v[0] = a + b;
	}
	for (int i = 0; i < 8; i++) s->h[i] += v[i];
}
static void shaStart(Sha *s) { memcpy(s->h, H0, 32); s->n = 0; }
static void shaAdd(Sha *s, const uint8_t *p, size_t n)
{
	while (n) {
		size_t at = s->n % 64, k = 64 - at < n ? 64 - at : n;
		if (!at && k == 64) block(s, p);
		else { memcpy(s->b + at, p, k); if (at + k == 64) block(s, s->b); }
		s->n += k; p += k; n -= k;
	}
}
static void shaEnd(Sha *s, uint8_t out[32])
{
	uint64_t bits = s->n * 8;
	uint8_t pad[72] = { 0x80 }, len[8];
	for (int i = 0; i < 8; i++) len[i] = (uint8_t)(bits >> (56 - 8 * i));
	shaAdd(s, pad, 1 + (119 - s->n % 64) % 64);
	shaAdd(s, len, 8);
	for (int i = 0; i < 32; i++) out[i] = (uint8_t)(s->h[i / 4] >> (24 - 8 * (i % 4)));
}
#endif
static void sha(const uint8_t *p, size_t n, uint8_t out[32]) { Sha s; shaStart(&s); shaAdd(&s, p, n); shaEnd(&s, out); }

// ---- the file
static int no(const char *what, const char *more) { fprintf(stderr, "cachefix: %s%s%s\n", what, more ? ": " : "", more ? more : ""); return 1; }
static uint64_t le64(const uint8_t *p) { uint64_t v; memcpy(&v, p, 8); return v; }
static uint32_t be32(const uint8_t *p) { return (uint32_t)p[0] << 24 | p[1] << 16 | p[2] << 8 | p[3]; }
static int readAt(int fd, void *b, size_t n, uint64_t at)
{
	for (size_t k = 0; k < n;) { ssize_t r = pread(fd, (char *)b + k, n - k, (off_t)(at + k)); if (r <= 0) { if (r < 0 && errno == EINTR) continue; return 0; } k += (size_t)r; }
	return 1;
}

typedef struct { int fd; uint64_t size, sigAt, sigSize, slots; uint32_t pages; int state; const struct Build *b; } Cache; // slots: file offset of page 0's hash
enum { SOFTWARE = 1, CARD = 2 };

static int openCache(const char *path, Cache *c)
{
	uint8_t h[4096], sb[12 + 8 * 8], cd[44];
	struct stat st;
	memset(c, 0, sizeof *c);
	if ((c->fd = open(path, O_RDONLY)) < 0 || fstat(c->fd, &st)) return no("cannot be opened", path);
	c->size = (uint64_t)st.st_size;
	if (!S_ISREG(st.st_mode) || !readAt(c->fd, h, sizeof h, 0) || memcmp(h, "dyld_v1  x86_64\0", 16)) return no("no shared cache for x86_64", path);
	for (size_t i = 0; i < sizeof kBuild / sizeof *kBuild; i++) if (!memcmp(h + 0x58, kBuild[i].uuid, 16)) c->b = &kBuild[i];
	if (!c->b) return no("the shared cache of a macOS this program does not know", path);
	c->sigAt = le64(h + 0x28); c->sigSize = le64(h + 0x30);
	if (c->sigAt % PAGE || !c->sigAt || c->sigAt > c->size || c->sigSize != c->size - c->sigAt || c->sigAt / PAGE > 1u << 24) return no("its signature is not where it should be", path);
	if (!readAt(c->fd, sb, sizeof sb, c->sigAt) || be32(sb) != 0xfade0cc0 || be32(sb + 4) > c->sigSize) return no("no signature", path);
	const uint32_t n = be32(sb + 8);
	uint64_t cdAt = 0;
	if (!n || n > 8) return no("a signature of an unknown form", path);
	for (uint32_t i = 0; i < n; i++) {
		const uint32_t type = be32(sb + 12 + 8 * i);
		if (!type) cdAt = be32(sb + 16 + 8 * i);
		else if (type >= 0x1000 && type < 0x1005) return no("a second code directory", path);
	}
	if (!cdAt || cdAt + sizeof cd > c->sigSize || !readAt(c->fd, cd, sizeof cd, c->sigAt + cdAt) || be32(cd) != 0xfade0c02) return no("no code directory", path);
	const uint32_t len = be32(cd + 4), hashes = be32(cd + 16), limit = be32(cd + 32);
	c->pages = be32(cd + 28);
	if (cd[36] != 32 || cd[37] != 2 || cd[39] != 12) return no("not signed with SHA-256 in pages of 4 KiB", path);
	if (limit != c->sigAt || c->pages != c->sigAt / PAGE || hashes > len || (uint64_t)c->pages * 32 > len - hashes || cdAt + len > c->sigSize) return no("its code directory does not cover it", path);
	c->slots = c->sigAt + cdAt + hashes;
	int soft = 0, card = 0;
	for (int i = 0; i < SITES; i++) {
		const struct Site *s = &c->b->site[i];
		uint8_t b[40];
		if (s->at + s->n + s->na > c->sigAt || !readAt(c->fd, b, s->nb + s->n + s->na, s->at - s->nb)) return no("cannot be read", path);
		if (memcmp(b, s->before, s->nb) || memcmp(b + s->nb + s->n, s->after, s->na)) return no("unknown code around", s->what);
		if (!memcmp(b + s->nb, s->soft, s->n)) soft++;
		else if (!memcmp(b + s->nb, s->card, s->n)) card++;
		else return no("unknown bytes at", s->what);
	}
	c->state = soft == SITES ? SOFTWARE : card == SITES ? CARD : 0;
	return 0;
}

static void putSites(const struct Site *kSite, uint8_t *page, uint64_t at, int to) // the page of the file at "at"
{
	for (int i = 0; i < SITES; i++)
		for (unsigned k = 0; k < kSite[i].n; k++)
			if (kSite[i].at + k >= at && kSite[i].at + k < at + PAGE) page[kSite[i].at + k - at] = (to == CARD ? kSite[i].card : kSite[i].soft)[k];
}
static int touched(const struct Site *kSite, uint64_t at) { for (int i = 0; i < SITES; i++) if (kSite[i].at + kSite[i].n > at && kSite[i].at < at + PAGE) return 1; return 0; }

// Reads the whole file, checks every page with its hash, and writes it, with the sites as "to" says, to out (-1: only checks). sum: of the file read
static int pass(const Cache *c, int out, int to, char sum[65])
{
	uint8_t *b = malloc(CHUNK), *sig = malloc(c->sigSize), d[32];
	Sha all;
	int bad = 0;
	if (!b || !sig || !readAt(c->fd, sig, c->sigSize, c->sigAt)) { free(b); free(sig); return no("the signature cannot be read", NULL); }
	uint8_t *slot = sig + (c->slots - c->sigAt);
	uint8_t *was = malloc((size_t)c->pages * 32);
	if (!was) { free(b); free(sig); return no("no memory", NULL); }
	memcpy(was, slot, (size_t)c->pages * 32);
	uint8_t *oldSig = malloc(c->sigSize);
	if (!oldSig) { free(b); free(sig); free(was); return no("no memory", NULL); }
	memcpy(oldSig, sig, c->sigSize);
	shaStart(&all);
	for (uint64_t at = 0; at < c->sigAt && !bad; at += CHUNK) {
		const size_t n = c->sigAt - at < CHUNK ? (size_t)(c->sigAt - at) : CHUNK;
		if (!readAt(c->fd, b, n, at)) { bad = no("cannot be read to its end", NULL); break; }
		shaAdd(&all, b, n);
		for (size_t k = 0; k < n && !bad; k += PAGE) {
			const uint64_t page = (at + k) / PAGE;
			sha(b + k, PAGE, d);
			if (memcmp(d, was + page * 32, 32)) { bad = no("a page does not match its signature: the file is damaged", NULL); break; }
			if (out < 0 || !touched(c->b->site, at + k)) continue;
			putSites(c->b->site, b + k, at + k, to);
			sha(b + k, PAGE, slot + page * 32);
		}
		for (size_t k = 0; out >= 0 && !bad && k < n;) { ssize_t w = pwrite(out, b + k, n - k, (off_t)(at + k)); if (w <= 0) { if (w < 0 && errno == EINTR) continue; bad = no("cannot be written", strerror(errno)); } else k += (size_t)w; }
	}
	for (size_t k = 0; out >= 0 && !bad && k < c->sigSize;) { ssize_t w = pwrite(out, sig + k, c->sigSize - k, (off_t)(c->sigAt + k)); if (w <= 0) { if (w < 0 && errno == EINTR) continue; bad = no("cannot be written", strerror(errno)); } else k += (size_t)w; }
	shaAdd(&all, oldSig, c->sigSize);
	shaEnd(&all, d);
	for (int i = 0; i < 32; i++) sprintf(sum + 2 * i, "%02x", d[i]);
	free(b); free(sig); free(was); free(oldSig);
	return bad;
}

static int convert(const char *src, const char *dst, int from, int to)
{
	Cache a, z;
	char sa[65], sz[65];
	struct stat st;
	if (openCache(src, &a)) return 1;
	if (a.state != from) return no(a.state == to ? "the changes are there already" : a.state ? "the changes are not in it" : "only one of the two changes is in it", src);
	const int out = open(dst, O_RDWR | O_CREAT | O_EXCL, 0600);
	if (out < 0) return no("cannot be made", dst);
	int bad = pass(&a, out, to, sa);
	if (!bad && (fstat(a.fd, &st) || fchown(out, st.st_uid, st.st_gid) || fchmod(out, st.st_mode & 0777))) bad = no("cannot set owner and mode", dst);
#ifdef F_FULLFSYNC
	if (!bad && fcntl(out, F_FULLFSYNC)) bad = no("cannot be flushed to the disk", dst);
#endif
	if (!bad && fsync(out)) bad = no("cannot be flushed to the disk", dst);
	if (close(out) && !bad) bad = no("cannot be closed", dst);
	if (!bad) { // from the disk again: the right form, every page right, and only the known bytes different
		if ((bad = openCache(dst, &z)) == 0) {
#ifdef F_NOCACHE
			fcntl(z.fd, F_NOCACHE, 1);
#endif
			if (z.state != to || z.b != a.b || z.size != a.size || z.sigAt != a.sigAt || z.slots != a.slots) bad = no("came out wrong", dst);
			else bad = pass(&z, -1, 0, sz);
		}
	}
	if (bad) { unlink(dst); return 1; }
	printf("%s  %s\n%s  %s\n", sa, src, sz, dst);
	return 0;
}

static int tryIt(const char *path)
{
#ifdef __APPLE__
	Cache c;
	if (openCache(path, &c)) return 1;
	fsignatures_t s = { 0 };
	s.fs_file_start = 0; s.fs_blob_start = (void *)(uintptr_t)c.sigAt; s.fs_blob_size = c.sigSize;
	if (fcntl(c.fd, F_ADDFILESIGS_RETURN, &s) == -1) return no("the kernel refuses the signature", strerror(errno));
	if ((uint64_t)s.fs_file_start < c.sigAt) return no("the kernel's signature does not cover the file", NULL);
	fflush(NULL);
	const pid_t p = fork(); // a page that does not match kills the one who reads it
	if (!p) {
		const volatile uint8_t *m = mmap(NULL, c.sigAt, PROT_READ | PROT_EXEC, MAP_PRIVATE, c.fd, 0);
		if (m == MAP_FAILED) _exit(3);
		unsigned x = 0;
		for (uint64_t k = 0; k < c.sigAt; k += PAGE) x += m[k];
		__asm__ volatile("" :: "r"(x));
		_exit(0);
	}
	int st = 0;
	if (p < 0 || waitpid(p, &st, 0) != p) return no("no process", NULL);
	if (WIFSIGNALED(st)) return no("the kernel found a page that does not match", NULL);
	if (WEXITSTATUS(st)) return no("cannot be mapped as code", NULL);
	printf("the kernel takes it: %u pages\n", c.pages);
	return 0;
#else
	(void)path; return no("only on macOS", NULL);
#endif
}

int main(int argc, char **argv)
{
	constants();
	if (argc == 3 && !strcmp(argv[1], "state")) {
		Cache c;
		char s[65];
		if (openCache(argv[2], &c) || pass(&c, -1, 0, s)) return 1;
		if (!c.state) return no("only one of the two changes is in it", argv[2]);
		printf("%s %s\n", c.state == CARD ? "card" : "software", s);
		return 0;
	}
	if (argc == 3 && !strcmp(argv[1], "build")) { Cache c; if (openCache(argv[2], &c)) return 1; puts(c.b->name); return 0; }
	if (argc == 3 && !strcmp(argv[1], "try")) return tryIt(argv[2]);
	if (argc == 4 && !strcmp(argv[1], "make")) return convert(argv[2], argv[3], SOFTWARE, CARD);
	if (argc == 4 && !strcmp(argv[1], "back")) return convert(argv[2], argv[3], CARD, SOFTWARE);
	fprintf(stderr, "cachefix state FILE | build FILE | make SRC DST | back SRC DST | try FILE\n");
	return 2;
}
