// dstate: what CoreGraphics thinks of the display and the console session
#include <CoreGraphics/CoreGraphics.h>
#include <stdio.h>
int main(void) {
	CGDirectDisplayID d[8]; uint32_t n = 0;
	CGGetOnlineDisplayList(8, d, &n);
	printf("dstate: online %u main 0x%x\n", n, CGMainDisplayID());
	for (uint32_t i = 0; i < n; i++) {
		CGRect b = CGDisplayBounds(d[i]);
		CGDisplayModeRef m = CGDisplayCopyDisplayMode(d[i]);
		printf("dstate: 0x%x active %d online %d asleep %d main %d builtin %d gl %d bounds %.0fx%.0f mode %zux%zu %.1fHz capturedAll %d\n",
		       d[i], CGDisplayIsActive(d[i]), CGDisplayIsOnline(d[i]), CGDisplayIsAsleep(d[i]), CGDisplayIsMain(d[i]),
		       CGDisplayIsBuiltin(d[i]), CGDisplayUsesOpenGLAcceleration(d[i]), b.size.width, b.size.height,
		       m ? CGDisplayModeGetWidth(m) : 0, m ? CGDisplayModeGetHeight(m) : 0, m ? CGDisplayModeGetRefreshRate(m) : 0.0,
		       CGDisplayIsCaptured(d[i]));
		if (m) CGDisplayModeRelease(m);
	}
	CFDictionaryRef s = CGSessionCopyCurrentDictionary();
	if (s) { CFShow(s); CFRelease(s); } else printf("dstate: no session dictionary\n");
	return 0;
}
