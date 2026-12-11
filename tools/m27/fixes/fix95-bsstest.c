// check that zero-fill (bss) pages past a segment's file data read as zeros, in the main executable and in a
// dlopen'd dylib. boot: m27aot saw whole bss pages filled from the bytes that follow __DATA in the file.
#include <stdio.h>
#include <dlfcn.h>
#include <mach-o/getsect.h>
#include <mach-o/ldsyms.h>
static unsigned char big[256 * 1024];
int initd[4096] = { 1, 2, 3 }; /* puts file-backed bytes in __DATA so bss follows real file data */
int *keep_initd(void) { return initd; }
#ifdef DYLIB
static unsigned char dbig[256 * 1024];
int bss_check(const char *who) { unsigned char *p = dbig; size_t n = sizeof dbig;
#else
int bss_check(const char *who) { unsigned char *p = big; size_t n = sizeof big;
#endif
	size_t bad = 0, first = (size_t)-1;
	for (size_t i = 0; i < n; i++) if (p[i]) { bad++; if (first == (size_t)-1) first = i; }
	printf("bsstest %s: %zu of %zu bss bytes nonzero", who, bad, n);
	if (bad) printf(", first at +0x%zx (%p): %02x %02x %02x %02x %02x %02x %02x %02x", first, p + first,
		p[first], p[first+1], p[first+2], p[first+3], p[first+4], p[first+5], p[first+6], p[first+7]);
	printf("\n"); return bad != 0;
}
#ifndef DYLIB
int main(int argc, char **argv) {
	unsigned long sz = 0; const struct segment_command_64 *s = getsegbyname("__DATA");
	if (s) printf("bsstest exe __DATA fileoff 0x%llx filesize 0x%llx vmsize 0x%llx\n", s->fileoff, s->filesize, s->vmsize);
	(void)sz; int r = bss_check("exe");
	void *h = dlopen(argc > 1 ? argv[1] : "/usr/local/lib/bsstest.dylib", RTLD_NOW);
	if (!h) { printf("bsstest dlopen: %s\n", dlerror()); return 2; }
	int (*f)(const char *) = (int (*)(const char *))dlsym(h, "bss_check");
	return r | (f ? f("dylib") : 4);
}
#endif
