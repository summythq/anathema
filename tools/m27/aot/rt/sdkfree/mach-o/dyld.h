/* dyld image list. */
#include "../_types.h"
#ifndef SDKFREE_MACHO_DYLD_H
#define SDKFREE_MACHO_DYLD_H
struct mach_header;
uint32_t _dyld_image_count(void);
const struct mach_header *_dyld_get_image_header(uint32_t);
const char *_dyld_get_image_name(uint32_t);
#endif
