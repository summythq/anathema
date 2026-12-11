/* Darwin open(2) flags: O_RDONLY 0 O_WRONLY 1 O_RDWR 2 O_APPEND 8 O_CREAT 0x200. */
#ifndef SDKFREE_FCNTL_H
#define SDKFREE_FCNTL_H
#ifdef __cplusplus
extern "C" {
#endif
#define O_RDONLY 0x0000
#define O_WRONLY 0x0001
#define O_RDWR 0x0002
#define O_APPEND 0x0008
#define O_CREAT 0x0200
int open(const char *, int, ...);
#ifdef __cplusplus
}
#endif
#endif
