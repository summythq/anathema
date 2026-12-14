/* Darwin open(2) flags: O_RDONLY 0 O_WRONLY 1 O_RDWR 2 O_APPEND 8 O_CREAT 0x200 O_NOCTTY 0x20000
 * O_NOFOLLOW 0x100 O_CLOEXEC 0x1000000; fcntl F_GETPATH 50 F_DUPFD_CLOEXEC 67. */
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
#define O_NOFOLLOW 0x0100
#define O_NOCTTY 0x00020000
#define O_CLOEXEC 0x01000000
#define F_GETPATH 50
#define F_DUPFD_CLOEXEC 67
int open(const char *, int, ...);
int fcntl(int, int, ...);
#ifdef __cplusplus
}
#endif
#endif
