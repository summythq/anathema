/* libSystem unistd: syscall wrappers, Darwin values of the constants. */
#include "_types.h"
#ifndef SDKFREE_UNISTD_H
#define SDKFREE_UNISTD_H
#ifdef __cplusplus
extern "C" {
#endif
#define F_OK 0
ssize_t read(int, void *, size_t);
ssize_t write(int, const void *, size_t);
int close(int);
int access(const char *, int);
int usleep(useconds_t);
pid_t getpid(void);
pid_t getppid(void);
uid_t getuid(void);
unsigned int alarm(unsigned int);
void _exit(int) __attribute__((noreturn));
#ifdef __cplusplus
}
#endif
#endif
