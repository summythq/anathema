// SPDX-License-Identifier: MIT
// mtldevs: what Metal's device lookups return in this process: MTLCopyAllDevices, MTLCreateSystemDefaultDevice and
// MTLCopyDeviceForRegistryID(id) (Metal SPI; assumed uint64 in, retained device out), with class and registry id.
//   mtldevs [REGISTRY_ID_HEX...]
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#include <dlfcn.h>
#include <objc/runtime.h>

static void show(const char *what, id<MTLDevice> d)
{
	printf("%s -> %s %p registryID 0x%llx name '%s'\n", what, d ? class_getName(object_getClass(d)) : "nil", (__bridge void *)d,
	       d ? d.registryID : 0ULL, d ? d.name.UTF8String : "");
}

int main(int argc, char **argv)
{
	@autoreleasepool {
		NSArray<id<MTLDevice>> *all = MTLCopyAllDevices();
		printf("MTLCopyAllDevices -> %lu\n", (unsigned long)all.count);
		for (id<MTLDevice> d in all) show("  device", d);
		show("MTLCreateSystemDefaultDevice", MTLCreateSystemDefaultDevice());
		id (*copyFor)(uint64_t) = (id (*)(uint64_t))dlsym(RTLD_DEFAULT, "MTLCopyDeviceForRegistryID");
		printf("MTLCopyDeviceForRegistryID symbol %p\n", (void *)copyFor);
		for (int i = 1; i < argc && copyFor; i++) {
			uint64_t r = strtoull(argv[i], NULL, 16);
			char what[64];
			snprintf(what, sizeof what, "MTLCopyDeviceForRegistryID(0x%llx)", r);
			show(what, copyFor(r));
		}
		for (id<MTLDevice> d in all) {
			char what[64];
			snprintf(what, sizeof what, "MTLCopyDeviceForRegistryID(own 0x%llx)", d.registryID);
			if (copyFor) show(what, copyFor(d.registryID));
		}
	}
	return 0;
}
