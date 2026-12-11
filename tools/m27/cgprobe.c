// cgprobe: ask WindowServer what displays it has and what state they are in, and print the console session
#include <CoreGraphics/CoreGraphics.h>
#include <stdio.h>

int main(void) {
	CGDirectDisplayID ids[16];
	uint32_t n = 0, a = 0;
	CGError e1 = CGGetOnlineDisplayList(16, ids, &n);
	printf("cgprobe: online err %d count %u\n", e1, n);
	for (uint32_t i = 0; i < n; i++) {
		CGDirectDisplayID d = ids[i];
		CGDisplayModeRef m = CGDisplayCopyDisplayMode(d);
		CGRect b = CGDisplayBounds(d);
		printf("cgprobe:  id 0x%x active %d online %d asleep %d main %d builtin %d bounds %.0fx%.0f@%.0f,%.0f mode %s %zux%zu ioid %d\n",
		       d, CGDisplayIsActive(d), CGDisplayIsOnline(d), CGDisplayIsAsleep(d), CGDisplayIsMain(d), CGDisplayIsBuiltin(d),
		       b.size.width, b.size.height, b.origin.x, b.origin.y, m ? "yes" : "none", m ? CGDisplayModeGetWidth(m) : 0,
		       m ? CGDisplayModeGetHeight(m) : 0, m ? CGDisplayModeGetIODisplayModeID(m) : -1);
		CFArrayRef all = CGDisplayCopyAllDisplayModes(d, NULL);
		printf("cgprobe:  modes %ld\n", all ? CFArrayGetCount(all) : -1L);
	}
	CGError e2 = CGGetActiveDisplayList(16, ids, &a);
	printf("cgprobe: active err %d count %u main 0x%x\n", e2, a, CGMainDisplayID());
	CFDictionaryRef s = CGSessionCopyCurrentDictionary();
	if (s) { CFShow(s); } else printf("cgprobe: no session dictionary\n");
	return 0;
}
