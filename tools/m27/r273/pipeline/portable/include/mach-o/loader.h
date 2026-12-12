/* The few Mach-O definitions dsmos.c needs, for hosts without Apple's headers (30-root-portable.sh). */
#ifndef M27_PORTABLE_MACH_O_LOADER_H
#define M27_PORTABLE_MACH_O_LOADER_H
#include <stdint.h>
#define MH_MAGIC_64 0xfeedfacfU
#define LC_SEGMENT_64 0x19U
#define SG_PROTECTED_VERSION_1 0x8U
struct mach_header_64 {
	uint32_t magic;
	int32_t cputype;
	int32_t cpusubtype;
	uint32_t filetype;
	uint32_t ncmds;
	uint32_t sizeofcmds;
	uint32_t flags;
	uint32_t reserved;
};
struct load_command {
	uint32_t cmd;
	uint32_t cmdsize;
};
struct segment_command_64 {
	uint32_t cmd;
	uint32_t cmdsize;
	char segname[16];
	uint64_t vmaddr;
	uint64_t vmsize;
	uint64_t fileoff;
	uint64_t filesize;
	int32_t maxprot;
	int32_t initprot;
	uint32_t nsects;
	uint32_t flags;
};
#endif
