// SPDX-License-Identifier: MIT
// manifest.h: the test case description shared by vkrun (SPIR-V on Vulkan, Linux or macOS) and mtltest (MSL on
// Metal, macOS). One test per file, line oriented, '#' starts a comment:
//   kernel NAME                       the kernel function
//   msl FILE.metal                    its source (relative to the manifest)
//   threads X Y Z | groups X Y Z      dispatchThreads: grid in threads / dispatchThreadgroups: grid in groups
//   tg X Y Z                          threads per threadgroup
//   buffer SLOT in FILE               input buffer (raw bytes, relative to the manifest)
//   buffer SLOT out BYTES FILE KIND TOL   output buffer: zero-filled BYTES, compared with FILE when done; KIND is
//                                     f32|f16|i32|u32|i64|u64|bytes, TOL the absolute tolerance (floats: also NaN==NaN)
//   buffer SLOT inout FILE EXPECT KIND TOL  input that is also compared
//   bytes SLOT FILE                   setBytes data
//   tgmem SLOT BYTES                  setThreadgroupMemoryLength:atIndex:
//   ptr DST DSTOFF SRC SRCOFF         before the dispatch: write the GPU address of buffer SRC + SRCOFF (8 bytes) into
//                                     buffer DST at byte DSTOFF (pointers in memory, 03-T1-29)
// KIND f32r compares floats with a relative tolerance: |got - want| <= TOL * max(1, |want|)
#pragma once
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>

enum { MF_IN = 1, MF_OUT = 2, MF_BYTES = 4 };

struct mf_buffer {
	int slot, mode;
	char in[512], expect[512], kind[16];
	double tol;
	size_t size;
	uint8_t *data, *want;
	size_t want_size;
};

struct manifest {
	char dir[512], kernel[128], msl[512];
	int threads; // 1: dispatchThreads, 0: dispatchThreadgroups
	uint32_t grid[3], tg[3];
	struct mf_buffer buf[40];
	int nbuf;
	uint32_t tgmem[31];
	struct { int dst, src; unsigned long dstoff, srcoff; } ptrs[16];
	int nptr;
};

static uint8_t *mf_read(const char *dir, const char *name, size_t *size)
{
	char path[1100];
	snprintf(path, sizeof path, "%s/%s", dir, name);
	FILE *f = fopen(path, "rb");
	if (!f) return NULL;
	fseek(f, 0, SEEK_END);
	long n = ftell(f);
	fseek(f, 0, SEEK_SET);
	uint8_t *d = (uint8_t *)malloc(n ? n : 1);
	if (fread(d, 1, n, f) != (size_t)n) { fclose(f); free(d); return NULL; }
	fclose(f);
	*size = n;
	return d;
}

// 0 on success; errors go to stderr
static int mf_load(struct manifest *m, const char *path)
{
	memset(m, 0, sizeof *m);
	const char *slash = strrchr(path, '/');
	if (slash) snprintf(m->dir, sizeof m->dir, "%.*s", (int)(slash - path), path);
	else strcpy(m->dir, ".");
	FILE *f = fopen(path, "r");
	if (!f) { perror(path); return -1; }
	char line[1024];
	m->tg[0] = m->tg[1] = m->tg[2] = 1;
	while (fgets(line, sizeof line, f)) {
		char *h = strchr(line, '#');
		if (h) *h = 0;
		char a[64] = "", b[512] = "", c[512] = "";
		int slot = 0;
		if (sscanf(line, "%63s", a) != 1) continue;
		if (!strcmp(a, "kernel")) sscanf(line, "%*s %127s", m->kernel);
		else if (!strcmp(a, "msl")) sscanf(line, "%*s %511s", m->msl);
		else if (!strcmp(a, "threads") || !strcmp(a, "groups")) {
			m->threads = !strcmp(a, "threads");
			sscanf(line, "%*s %u %u %u", &m->grid[0], &m->grid[1], &m->grid[2]);
		} else if (!strcmp(a, "tg")) sscanf(line, "%*s %u %u %u", &m->tg[0], &m->tg[1], &m->tg[2]);
		else if (!strcmp(a, "ptr") && m->nptr < 16) {
			sscanf(line, "%*s %d %lu %d %lu", &m->ptrs[m->nptr].dst, &m->ptrs[m->nptr].dstoff, &m->ptrs[m->nptr].src, &m->ptrs[m->nptr].srcoff);
			m->nptr++;
		} else if (!strcmp(a, "tgmem")) {
			unsigned n = 0;
			sscanf(line, "%*s %d %u", &slot, &n);
			if (slot >= 0 && slot < 31) m->tgmem[slot] = n;
		} else if (!strcmp(a, "buffer") || !strcmp(a, "bytes")) {
			struct mf_buffer *bf = &m->buf[m->nbuf++];
			if (!strcmp(a, "bytes")) {
				sscanf(line, "%*s %d %511s", &bf->slot, bf->in);
				bf->mode = MF_IN | MF_BYTES;
			} else {
				sscanf(line, "%*s %d %511s %511s", &bf->slot, b, c);
				if (!strcmp(b, "in")) { bf->mode = MF_IN; strcpy(bf->in, c); }
				else if (!strcmp(b, "out")) {
					bf->mode = MF_OUT;
					bf->size = strtoull(c, NULL, 0);
					sscanf(line, "%*s %*d %*s %*s %511s %15s %lf", bf->expect, bf->kind, &bf->tol);
				} else if (!strcmp(b, "inout")) {
					bf->mode = MF_IN | MF_OUT;
					strcpy(bf->in, c);
					sscanf(line, "%*s %*d %*s %*s %511s %15s %lf", bf->expect, bf->kind, &bf->tol);
				} else { fprintf(stderr, "%s: bad buffer line: %s", path, line); fclose(f); return -1; }
			}
			if (bf->mode & MF_IN) {
				bf->data = mf_read(m->dir, bf->in, &bf->size);
				if (!bf->data) { fprintf(stderr, "%s: cannot read %s\n", path, bf->in); fclose(f); return -1; }
			} else
				bf->data = (uint8_t *)calloc(1, bf->size ? bf->size : 1);
			if (bf->mode & MF_OUT) {
				bf->want = mf_read(m->dir, bf->expect, &bf->want_size);
				if (!bf->want) { fprintf(stderr, "%s: cannot read %s\n", path, bf->expect); fclose(f); return -1; }
			}
		} else { fprintf(stderr, "%s: unknown line: %s", path, line); fclose(f); return -1; }
	}
	fclose(f);
	return 0;
}

static int mf_feq(double x, double y, double tol)
{
	if (x != x && y != y) return 1;
	if (x == y) return 1;
	double d = x - y;
	return (d < 0 ? -d : d) <= tol;
}

static double mf_half(uint16_t h)
{
	int s = h >> 15, e = (h >> 10) & 31, f = h & 1023;
	double v = e == 0 ? f / 1024.0 * 6.103515625e-05 : e == 31 ? (f ? 0.0 / 0.0 : 1.0 / 0.0) : (1 + f / 1024.0) * (double)(1u << e) / 32768.0;
	return s ? -v : v;
}

// compares one output; prints the first mismatches; returns the number of mismatching elements
static long mf_compare(const struct mf_buffer *bf, const uint8_t *got, const char *label)
{
	long bad = 0;
	size_t n = bf->want_size < bf->size ? bf->want_size : bf->size;
	const char *k = bf->kind;
	size_t es = !strcmp(k, "f16") ? 2 : (!strcmp(k, "i64") || !strcmp(k, "u64")) ? 8 : !strcmp(k, "bytes") ? 1 : 4;
	for (size_t i = 0; i + es <= n; i += es) {
		int ok;
		double x = 0, y = 0;
		if (!strcmp(k, "f32")) { float a, b; memcpy(&a, got + i, 4); memcpy(&b, bf->want + i, 4); x = a; y = b; ok = mf_feq(x, y, bf->tol); }
		else if (!strcmp(k, "f32r")) { float a, b; memcpy(&a, got + i, 4); memcpy(&b, bf->want + i, 4); x = a; y = b; ok = mf_feq(x, y, bf->tol * (fabs(y) > 1 ? fabs(y) : 1)); }
		else if (!strcmp(k, "f16")) { uint16_t a, b; memcpy(&a, got + i, 2); memcpy(&b, bf->want + i, 2); x = mf_half(a); y = mf_half(b); ok = mf_feq(x, y, bf->tol); }
		else if (!strcmp(k, "i32")) { int32_t a, b; memcpy(&a, got + i, 4); memcpy(&b, bf->want + i, 4); x = a; y = b; ok = mf_feq(x, y, bf->tol); }
		else if (!strcmp(k, "i64") || !strcmp(k, "u64")) { uint64_t a, b; memcpy(&a, got + i, 8); memcpy(&b, bf->want + i, 8); x = (double)a; y = (double)b; ok = a == b; }
		else { ok = !memcmp(got + i, bf->want + i, es); uint32_t a = 0, b = 0; memcpy(&a, got + i, es); memcpy(&b, bf->want + i, es); x = a; y = b; }
		if (!ok && bad++ < 5)
			fprintf(stderr, "%s: buffer %d element %zu: got %.9g want %.9g\n", label, bf->slot, i / es, x, y);
	}
	if (bf->want_size > bf->size) {
		fprintf(stderr, "%s: buffer %d: expected %zu bytes, have %zu\n", label, bf->slot, bf->want_size, bf->size);
		bad++;
	}
	return bad;
}
