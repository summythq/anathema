/* libSystem string. */
#include "_types.h"
#ifndef SDKFREE_STRING_H
#define SDKFREE_STRING_H
#ifdef __cplusplus
extern "C" {
#endif
void *memcpy(void *, const void *, size_t);
void *memmove(void *, const void *, size_t);
void *memset(void *, int, size_t);
void *memchr(const void *, int, size_t);
int memcmp(const void *, const void *, size_t);
size_t strlen(const char *);
int strcmp(const char *, const char *);
int strncmp(const char *, const char *, size_t);
char *strchr(const char *, int);
char *strrchr(const char *, int);
char *strstr(const char *, const char *);
char *strerror(int);
/* _FORTIFY_SOURCE=2 as the macOS SDK does it, so objects match an SDK build: with a known destination
 * size the call becomes libSystem's __memcpy_chk (clang folds it back to memcpy when provably safe). */
int strcoll(const char *, const char *);
size_t strxfrm(char *, const char *, size_t);
char *strcpy(char *, const char *);
char *strncpy(char *, const char *, size_t);
size_t strlcpy(char *, const char *, size_t);
char *strcat(char *, const char *);
char *strncat(char *, const char *, size_t);
size_t strcspn(const char *, const char *);
size_t strspn(const char *, const char *);
char *strpbrk(const char *, const char *);
char *strtok(char *, const char *);
#ifndef __cplusplus /* libc++ declares std::memcpy etc. itself */
#define memcpy(d, s, n) __builtin___memcpy_chk(d, s, n, __builtin_object_size(d, 0))
#define memmove(d, s, n) __builtin___memmove_chk(d, s, n, __builtin_object_size(d, 0))
#define memset(d, c, n) __builtin___memset_chk(d, c, n, __builtin_object_size(d, 0))
#endif
#ifdef __cplusplus
}
#endif
#endif
