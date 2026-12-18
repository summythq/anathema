// MIT. airgen: compiles our own MSL sources with Apple's compiler service (through whatever Metal device the system
// gives; on Anathema that is our layer, or the probe device) and writes each function's AIR, as the device sees it
// in -[MTLFunction bitcodeData], to OUT/<source>.<function>.air. The outputs are compiler output: test input only,
// not committed (owner's rule).
//   airgen OUTDIR FILE.metal...      (options: -std=X.Y sets the language version, -fast-math off by default)
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#include <stdio.h>

static NSData *bitcode(id fn)
{
	id bc = [fn respondsToSelector:@selector(bitcodeData)] ? [fn performSelector:@selector(bitcodeData)] : nil;
	if (!bc) return nil;
	if ([bc isKindOfClass:[NSData class]]) return bc;
	// dispatch_data_t is an NSData subclass on macOS, but be safe
	NSMutableData *d = [NSMutableData data];
	dispatch_data_apply((dispatch_data_t)bc, ^bool(dispatch_data_t r, size_t off, const void *buf, size_t size) {
		[d appendBytes:buf length:size];
		return true;
	});
	return d;
}

int main(int argc, char **argv)
{
	@autoreleasepool {
		if (argc < 3) { fprintf(stderr, "usage: airgen OUTDIR FILE.metal...\n"); return 2; }
		NSString *outdir = @(argv[1]);
		id<MTLDevice> dev = MTLCreateSystemDefaultDevice();
		if (!dev) { fprintf(stderr, "airgen: no Metal device\n"); return 1; }
		MTLCompileOptions *opt = [[MTLCompileOptions alloc] init];
		opt.mathMode = MTLMathModeSafe;
		int bad = 0;
		for (int i = 2; i < argc; i++) {
			NSString *path = @(argv[i]);
			NSError *e = nil;
			NSString *src = [NSString stringWithContentsOfFile:path encoding:NSUTF8StringEncoding error:&e];
			id<MTLLibrary> lib = src ? [dev newLibraryWithSource:src options:opt error:&e] : nil;
			if (!lib) { fprintf(stderr, "%s: %s\n", argv[i], e.description.UTF8String); bad++; continue; }
			NSString *base = [[path lastPathComponent] stringByDeletingPathExtension];
			for (NSString *name in lib.functionNames) {
				id fn = [lib newFunctionWithName:name];
				NSData *d = bitcode(fn);
				NSString *o = [outdir stringByAppendingPathComponent:[NSString stringWithFormat:@"%@.%@.air", base, name]];
				if (!d || ![d writeToFile:o atomically:YES]) { fprintf(stderr, "%s: no bitcode\n", o.UTF8String); bad++; continue; }
				printf("%s %lu\n", o.UTF8String, (unsigned long)d.length);
			}
		}
		return bad ? 1 : 0;
	}
}
