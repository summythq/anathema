/* SPDX-License-Identifier: MIT */
/* build.py --host-driver: the layer on xb_host.c with the real drm, ttm and amdgpu objects */
#include <stdio.h>
int xkpi_init(int verbose);
int xkpi_driver_memory(void);

int
main(void)
{
	setvbuf(stdout, NULL, _IONBF, 0);
	xkpi_init(0);
	return xkpi_driver_memory() != 0;
}
