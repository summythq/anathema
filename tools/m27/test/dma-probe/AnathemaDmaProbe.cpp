// SPDX-License-Identifier: MIT
// TEST ONLY, never shipped: which ways of asking for DMA memory "below 4 GiB" does this kernel keep to? Every start asks
// for 64 blocks in each way, holds them all, and writes down how many ended above the line, and the lowest and highest
// address: `ioreg -r -c AnathemaDmaProbe -l`. Says something only in a machine with memory above 4 GiB. README.md.
#include <IOKit/IOBufferMemoryDescriptor.h>
#include <IOKit/IODMACommand.h>
#include <IOKit/IOLib.h>
#include <IOKit/IOService.h>

#define N 64
#define CONTIG (kIODirectionInOut | kIOMemoryPhysicallyContiguous)
#define M32 0x00000000FFFFF000ULL
#define M31 0x000000007FFFF000ULL

static const struct { const char *name; IOOptionBits opt; vm_size_t len; mach_vm_address_t mask; bool cmd32; } ways[] = {
	{ "01 32 bit, contiguous, 2048 bytes", CONTIG, 2048, M32 },
	{ "02 32 bit, contiguous, 4096 bytes", CONTIG, 4096, M32 },
	{ "03 32 bit, contiguous, 4097 bytes", CONTIG, 4097, M32 },
	{ "04 32 bit, contiguous, 8192 bytes", CONTIG, 8192, M32 },
	{ "05 32 bit, contiguous, 64 KiB", CONTIG, 65536, M32 },
	{ "06 32 bit, scattered, 8192 bytes", kIODirectionInOut, 8192, M32 },
	{ "07 32 bit, scattered, 64 KiB", kIODirectionInOut, 65536, M32 },
	{ "08 32 bit, contiguous, 4096 bytes aligned to 8192", CONTIG, 4096, 0xFFFFE000ULL },
	{ "09 31 bit, contiguous, 4096 bytes", CONTIG, 4096, M31 },
	{ "10 31 bit, contiguous, 8192 bytes", CONTIG, 8192, M31 },
	{ "11 no limit, 4096 bytes", CONTIG, 4096, 0xFFFFFFFFFFFFF000ULL },
	{ "12 no limit, 4096 bytes, through a 32 bit IODMACommand", CONTIG, 4096, 0xFFFFFFFFFFFFF000ULL, true },
};

class AnathemaDmaProbe : public IOService {
	OSDeclareDefaultStructors(AnathemaDmaProbe)
public:
	bool start(IOService *p) override;
	void stop(IOService *p) override { IOService::stop(p); }
};
#define super IOService
OSDefineMetaClassAndStructors(AnathemaDmaProbe, IOService)

bool AnathemaDmaProbe::start(IOService *p)
{
	if (!super::start(p)) return false;
	static IOBufferMemoryDescriptor *md[N];
	static IODMACommand *cmd[N];
	for (size_t w = 0; w < sizeof(ways) / sizeof(ways[0]); w++) {
		uint64_t limit = ways[w].mask == M31 ? 1ULL << 31 : 1ULL << 32, lo = ~0ULL, hi = 0;
		unsigned got = 0, above = 0;
		for (int i = 0; i < N; i++) {
			md[i] = IOBufferMemoryDescriptor::inTaskWithPhysicalMask(kernel_task, ways[w].opt, ways[w].len, ways[w].mask);
			cmd[i] = nullptr;
			if (!md[i] || md[i]->prepare() != kIOReturnSuccess) { OSSafeReleaseNULL(md[i]); continue; }
			bool over = false, any = false;
			if (ways[w].cmd32) {
				cmd[i] = IODMACommand::withSpecification(kIODMACommandOutputHost64, 32, 0, IODMACommand::kMapped, 0, 1);
				UInt64 off = 0;
				IODMACommand::Segment64 s = {};
				UInt32 n = 1;
				if (cmd[i] && cmd[i]->setMemoryDescriptor(md[i]) == kIOReturnSuccess &&
				    cmd[i]->gen64IOVMSegments(&off, &s, &n) == kIOReturnSuccess && n == 1) {
					any = true; over = (s.fIOVMAddr + s.fLength) > limit;
					if (s.fIOVMAddr < lo) lo = s.fIOVMAddr;
					if (s.fIOVMAddr > hi) hi = s.fIOVMAddr;
				}
			} else for (vm_size_t o = 0; o < ways[w].len; o += PAGE_SIZE) {
				uint64_t a = md[i]->getPhysicalSegment(o, nullptr, kIOMemoryMapperNone);
				any = true; over |= a >= limit;
				if (a < lo) lo = a;
				if (a > hi) hi = a;
			}
			got += any; above += over;
		}
		for (int i = 0; i < N; i++) {
			if (cmd[i]) { cmd[i]->clearMemoryDescriptor(); cmd[i]->release(); }
			if (md[i]) { md[i]->complete(); md[i]->release(); md[i] = nullptr; }
		}
		char t[128];
		snprintf(t, sizeof t, "%u of %u above the limit, 0x%llx to 0x%llx", above, got, lo, hi);
		setProperty(ways[w].name, t);
		IOLog("AnathemaDmaProbe: %s: %s\n", ways[w].name, t);
	}
	return true;
}
