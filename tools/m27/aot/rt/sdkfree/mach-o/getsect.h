/* Mach-O 64-bit header (loader.h): 32 bytes {magic cputype cpusubtype filetype ncmds sizeofcmds flags reserved}. */
#include "../_types.h"
#ifndef SDKFREE_MACHO_GETSECT_H
#define SDKFREE_MACHO_GETSECT_H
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
uint8_t *getsectiondata(const struct mach_header_64 *, const char *segname, const char *sectname, unsigned long *size);
#endif
