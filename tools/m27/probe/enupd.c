// enupd: send SLSInitialEnableOfDisplayUpdates. WindowServer composites nothing until a client (normally
// loginwindow at the end of boot) makes this one-time call (CGXInitialEnableOfDisplayUpdates::isEnabled).
#include <dlfcn.h>
#include <stdio.h>
int main(void) {
	void *h = dlopen("/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight", RTLD_NOW);
	if (!h) { printf("enupd: %s\n", dlerror()); return 1; }
	int (*mainconn)(void) = (int (*)(void))dlsym(h, "SLSMainConnectionID");
	int (*en)(void) = (int (*)(void))dlsym(h, "SLSInitialEnableOfDisplayUpdates");
	printf("enupd: main connection 0x%x\n", mainconn ? mainconn() : -1);
	printf("enupd: SLSInitialEnableOfDisplayUpdates -> %d\n", en ? en() : -1);
	return 0;
}
