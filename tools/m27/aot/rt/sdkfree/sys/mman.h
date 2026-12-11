/* Darwin mmap(2) values: PROT_* 0/1/2/4, MAP_PRIVATE 2, MAP_ANON 0x1000. */
#include "../_types.h"
#ifndef SDKFREE_SYS_MMAN_H
#define SDKFREE_SYS_MMAN_H
#ifdef __cplusplus
extern "C" {
#endif
#define PROT_NONE 0x00
#define PROT_READ 0x01
#define PROT_WRITE 0x02
#define PROT_EXEC 0x04
#define MAP_PRIVATE 0x0002
#define MAP_FIXED 0x0010
#define MAP_ANON 0x1000
#define MAP_FAILED ((void *)-1)
void *mmap(void *, size_t, int, int, int, off_t);
int mprotect(void *, size_t, int);
int munmap(void *, size_t);
#ifdef __cplusplus
}
#endif
#endif
