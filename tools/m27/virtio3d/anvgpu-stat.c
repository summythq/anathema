// anvgpu-stat: the screen side of AnathemaFB's virtio-gpu, for measurements. MIT.
//   anvgpu-stat                 one line: desktop flushes and direct-scanout flushes sent to the host (totals)
//   anvgpu-stat shown           1 when the host's display is known to show direct scanout (anfb_scanout=1), else 0
//   anvgpu-stat rate SECONDS    the same per second over that many seconds
//   build: clang -target x86_64-apple-macos13 -isysroot SDK -fuse-ld=lld -I../kext/AnathemaFB anvgpu-stat.c \
//          -framework IOKit -framework CoreFoundation -o anvgpu-stat
#include "AnathemaVirtGPU.h"
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>

static void sample(io_connect_t c, uint64_t v[2])
{
	v[0] = anvgpu_getparam(c, ANVGPU_PARAM_SCREEN_FLUSHES);
	v[1] = anvgpu_getparam(c, ANVGPU_PARAM_SCANOUT_FLUSHES);
}

int main(int argc, char **argv)
{
	io_connect_t c;
	if (anvgpu_open(&c)) { fprintf(stderr, "anvgpu-stat: no AnathemaVirtGPU\n"); return 1; }
	if (argc == 2 && !strcmp(argv[1], "shown")) {
		printf("%llu\n", (unsigned long long)anvgpu_getparam(c, ANVGPU_PARAM_SCANOUT_SHOWN));
		return 0;
	}
	uint64_t a[2], b[2];
	sample(c, a);
	if (argc == 3 && !strcmp(argv[1], "rate")) {
		double s = atof(argv[2]);
		usleep((useconds_t)(s * 1e6));
		sample(c, b);
		printf("screen flushes %.1f/s, direct-scanout flushes %.1f/s\n", (b[0] - a[0]) / s, (b[1] - a[1]) / s);
	} else {
		printf("%llu %llu\n", (unsigned long long)a[0], (unsigned long long)a[1]);
	}
	return 0;
}
