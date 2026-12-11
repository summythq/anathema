// winprobe: open a full-screen solid red window for 25 s, to check the display path end to end
#import <AppKit/AppKit.h>
int main(void) {
	setvbuf(stdout, NULL, _IONBF, 0);
	printf("winprobe: start\n");
	@autoreleasepool {
		[NSApplication sharedApplication];
		printf("winprobe: app up\n");
		[NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
		NSRect f = [[NSScreen mainScreen] frame];
		printf("winprobe: screens %lu main %.0fx%.0f\n", (unsigned long)[[NSScreen screens] count], f.size.width, f.size.height);
		if (f.size.width < 1) f = NSMakeRect(0, 0, 1280, 800);
		NSWindow *w = [[NSWindow alloc] initWithContentRect:f styleMask:NSWindowStyleMaskBorderless backing:NSBackingStoreBuffered defer:NO];
		[w setBackgroundColor:[NSColor redColor]];
		[w setLevel:NSScreenSaverWindowLevel];
		[w orderFrontRegardless];
		[w display];
		printf("winprobe: window %ld visible %d\n", (long)[w windowNumber], [w isVisible]);
		fflush(stdout);
		[[NSRunLoop currentRunLoop] runUntilDate:[NSDate dateWithTimeIntervalSinceNow:25]];
		printf("winprobe: done\n");
	}
	return 0;
}
