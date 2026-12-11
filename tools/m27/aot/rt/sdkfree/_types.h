/* Darwin x86_64 (LP64) basic types shared by the sdkfree headers. ABI: size_t/ssize_t/off_t are 8
 * bytes, pid_t/uid_t/int are 4, errors in errno.h are plain ints. */
#ifndef SDKFREE_TYPES_H
#define SDKFREE_TYPES_H
#include <stddef.h>
#include <stdint.h>
#include <stdarg.h>
typedef long ssize_t;
typedef int pid_t;
typedef unsigned int uid_t;
typedef unsigned int id_t;
typedef long long off_t;
typedef unsigned short mode_t;
typedef unsigned int useconds_t;
typedef struct __sFILE FILE;
typedef signed char __int8_t;
typedef unsigned char __uint8_t;
typedef short __int16_t;
typedef unsigned short __uint16_t;
typedef int __int32_t;
typedef unsigned int __uint32_t;
typedef long long __int64_t;
typedef unsigned long long __uint64_t;
typedef int wint_t;
typedef long time_t;
typedef unsigned long clock_t;
/* Darwin: mbstate_t is a 128-byte union aligned to 8 (its typedef name __mbstate_t is part of the mangled
 * names libc++ exports, e.g. fpos<__mbstate_t>; ABI:
 * libc++'s fpos<mbstate_t> and every stream position type inherit this size). */
typedef union { char __mbstate8[128]; long long _mbstateL; } __mbstate_t;
typedef __mbstate_t mbstate_t;
#endif
