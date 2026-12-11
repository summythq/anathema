// pfoff: ask WindowServer to turn CoreDisplay's page flip mode off (debug option 0x80000048, handled by
// WS::Displays::CoreDisplayManager::set_debug_options -> CGXDisplaySetPageFlip), or on with "on".
// Opens the main connection first: without one SLSSetDebugOptions returns 1002 (invalid connection).
#include <dlfcn.h>
#include <stdio.h>
#include <string.h>
int main(int argc, char **argv) {
	void *h = dlopen("/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight", RTLD_NOW);
	if (!h) { printf("pfoff: %s\n", dlerror()); return 1; }
	int (*mainconn)(void) = (int (*)(void))dlsym(h, "SLSMainConnectionID");
	int (*set)(unsigned) = (int (*)(unsigned))dlsym(h, "SLSSetDebugOptions");
	unsigned opt = (argc > 1 && !strcmp(argv[1], "on")) ? 0x80000047 : 0x80000048;
	printf("pfoff: main connection 0x%x\n", mainconn ? mainconn() : -1);
	printf("pfoff: SLSSetDebugOptions(0x%x) -> %d\n", opt, set ? set(opt) : -1);
	return 0;
}
