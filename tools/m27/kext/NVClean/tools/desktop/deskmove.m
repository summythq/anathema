// deskmove move|scroll|still|invert [SECONDS]: gives WindowServer something to draw and says how many frames reached the display. A window that moves in a circle, a
// text that scrolls, or a window that does nothing. The frames are the display pipe's own count (NVCleanPipeFrames of the framebuffer), not the program's. MIT licence.
#import <AppKit/AppKit.h>
#import <IOKit/IOKitLib.h>
#import <QuartzCore/QuartzCore.h>
#include <math.h>
@interface NSObject (DeskmoveFilter)
+ (id)filterWithType:(NSString *)type; // CAFilter's
@end
static long long count(NSString *name)
{
	io_service_t s = IOServiceGetMatchingService(MACH_PORT_NULL, IOServiceMatching("NVCleanFB"));
	if (!s) return -1;
	NSNumber *n = CFBridgingRelease(IORegistryEntryCreateCFProperty(s, (__bridge CFStringRef)name, NULL, 0));
	IOObjectRelease(s);
	return n ? n.longLongValue : -1;
}
int main(int argc, char **argv)
{
	@autoreleasepool {
		const char *what = argc > 1 ? argv[1] : "move";
		const double secs = argc > 2 ? atof(argv[2]) : 10;
		[NSApplication sharedApplication]; [NSApp setActivationPolicy:NSApplicationActivationPolicyRegular];
		const NSRect scr = NSScreen.mainScreen.visibleFrame;
		if (!scr.size.width) { printf("deskmove %s: no screen\n", what); return 2; }
		NSWindow *w = [[NSWindow alloc] initWithContentRect:NSMakeRect(NSMidX(scr) - 450, NSMidY(scr) - 300, 900, 600) styleMask:NSWindowStyleMaskTitled | NSWindowStyleMaskClosable
		                                            backing:NSBackingStoreBuffered defer:NO];
		w.title = [NSString stringWithFormat:@"deskmove: %s", what];
		NSScrollView *sv = [[NSScrollView alloc] initWithFrame:w.contentView.bounds];
		NSTextView *tv = [[NSTextView alloc] initWithFrame:sv.bounds];
		NSMutableString *t = [NSMutableString string];
		for (int i = 0; i < 2000; i++) [t appendFormat:@"%4d  The quick brown fox jumps over the lazy dog, and the desktop draws it.  %08x\n", i, i * 2654435761u];
		tv.string = t; tv.font = [NSFont monospacedSystemFontOfSize:13 weight:NSFontWeightRegular]; sv.documentView = tv; sv.hasVerticalScroller = YES; w.contentView = sv;
		if (!strcmp(what, "invert")) {                    // a filter that asks whether the display is inverted. WindowServer died of it on 26C62 (metal/runtime/nullcall.mm)
			CAGradientLayer *g = [CAGradientLayer layer];
			g.frame = CGRectMake(100, 100, 300, 300); g.colors = @[(id)NSColor.redColor.CGColor, (id)NSColor.blueColor.CGColor];
			g.filters = @[[NSClassFromString(@"CAFilter") filterWithType:@"colorInvertDisplayAware"]];
			w.contentView = [NSView new]; w.contentView.wantsLayer = YES; [w.contentView.layer addSublayer:g];
		}
		[w makeKeyAndOrderFront:nil]; [NSApp activateIgnoringOtherApps:YES];
		id awake = [NSProcessInfo.processInfo beginActivityWithOptions:NSActivityUserInitiated | NSActivityLatencyCritical reason:@"a measurement"]; (void)awake;
		const NSPoint o = w.frame.origin;
		__block int steps = 0; __block double t0 = 0; __block long long f0 = 0;
		[NSTimer scheduledTimerWithTimeInterval:0.004 repeats:YES block:^(NSTimer *tm) {
			const double now = CACurrentMediaTime();
			if (!t0) t0 = now + 1.5;                      // the window's own appearance is not counted
			if (now < t0) { f0 = count(@"NVCleanPipeFrames"); return; }
			const double e = now - t0;
			if (e >= secs) {
				const long long f = count(@"NVCleanPipeFrames");
				if (f < 0) printf("deskmove %s: no display pipe, %d steps in %.1f s\n", what, steps, e);
				else printf("deskmove %s: %.1f frames a second on the display (%lld in %.1f s, %d steps)\n", what, (f - f0) / e, f - f0, e, steps);
				fflush(stdout); exit(f < 0 ? 3 : 0);
			}
			steps++;
			if (!strcmp(what, "move")) [w setFrameOrigin:NSMakePoint(o.x + 200 * sin(e * 2.5), o.y + 100 * cos(e * 2.5) - 100)];
			else if (!strcmp(what, "scroll")) { [sv.contentView scrollToPoint:NSMakePoint(0, fmod(e * 900, 20000))]; [sv reflectScrolledClipView:sv.contentView]; }
		}];
		[NSApp run];
	}
	return 0;
}
