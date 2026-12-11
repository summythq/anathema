/* C library surface that libc++ (aot_cxx.cpp) sees: layouts and constants. Compiles twice like check.c:
 * against the macOS SDK and its libc++, and against rt/sdkfree plus LLVM's libc++ headers (check.sh). */
#include <errno.h>
#include <ctype.h>
#include <time.h>
#include <wchar.h>
#include <wctype.h>
#include <locale.h>
#include <stdio.h>
#include <stdlib.h>
#include <math.h>
#include <stddef.h>
#include <string>
#include <locale>
#include <sstream>
#define SZ(t, n) static_assert(sizeof(t) == n, "sizeof " #t)
#define OFF(t, f, n) static_assert(offsetof(t, f) == n, "offsetof " #t "." #f)
#define EQ(a, b) static_assert((a) == (b), #a)
SZ(wchar_t, 4); SZ(wint_t, 4); SZ(time_t, 8); SZ(clock_t, 8); SZ(mbstate_t, 128); SZ(std::fpos<mbstate_t>, 136);
SZ(struct tm, 56); OFF(struct tm, tm_isdst, 32); OFF(struct tm, tm_gmtoff, 40); OFF(struct tm, tm_zone, 48);
SZ(struct timespec, 16); OFF(struct timespec, tv_nsec, 8);
SZ(struct lconv, 96); OFF(struct lconv, int_frac_digits, 80); OFF(struct lconv, int_n_sign_posn, 93);
SZ(div_t, 8); SZ(ldiv_t, 16); SZ(lldiv_t, 16); SZ(std::string, 24);
EQ(EOF, -1); EQ(WEOF, (wint_t)-1); EQ(FP_NAN, 1); EQ(FP_INFINITE, 2); EQ(FP_ZERO, 3); EQ(FP_NORMAL, 4); EQ(FP_SUBNORMAL, 5);
EQ(LC_ALL, 0); EQ(LC_COLLATE, 1); EQ(LC_CTYPE, 2); EQ(LC_MONETARY, 3); EQ(LC_NUMERIC, 4); EQ(LC_TIME, 5); EQ(LC_MESSAGES, 6);
EQ(CLOCKS_PER_SEC, 1000000); EQ(EXIT_FAILURE, 1); EQ(RAND_MAX, 0x7fffffff); EQ(SEEK_END, 2);
/* std::ctype_base::mask values: the dylib's classification code consumes these */
EQ((unsigned)std::ctype_base::space, 0x4000); EQ((unsigned)std::ctype_base::print, 0x40000); EQ((unsigned)std::ctype_base::cntrl, 0x200);
EQ((unsigned)std::ctype_base::upper, 0x8000); EQ((unsigned)std::ctype_base::lower, 0x1000); EQ((unsigned)std::ctype_base::alpha, 0x100);
EQ((unsigned)std::ctype_base::digit, 0x400); EQ((unsigned)std::ctype_base::punct, 0x2000); EQ((unsigned)std::ctype_base::xdigit, 0x10000);
EQ((unsigned)std::ctype_base::blank, 0x20000); EQ((unsigned)std::ctype_base::alnum, 0x500); EQ((unsigned)std::ctype_base::graph, 0x2500);
/* errno values: std::errc is these numbers */
EQ(EPERM, 1);
EQ(ENOENT, 2);
EQ(ESRCH, 3);
EQ(EINTR, 4);
EQ(EIO, 5);
EQ(ENXIO, 6);
EQ(E2BIG, 7);
EQ(ENOEXEC, 8);
EQ(EBADF, 9);
EQ(ECHILD, 10);
EQ(EDEADLK, 11);
EQ(ENOMEM, 12);
EQ(EACCES, 13);
EQ(EFAULT, 14);
EQ(ENOTBLK, 15);
EQ(EBUSY, 16);
EQ(EEXIST, 17);
EQ(EXDEV, 18);
EQ(ENODEV, 19);
EQ(ENOTDIR, 20);
EQ(EISDIR, 21);
EQ(EINVAL, 22);
EQ(ENFILE, 23);
EQ(EMFILE, 24);
EQ(ENOTTY, 25);
EQ(ETXTBSY, 26);
EQ(EFBIG, 27);
EQ(ENOSPC, 28);
EQ(ESPIPE, 29);
EQ(EROFS, 30);
EQ(EMLINK, 31);
EQ(EPIPE, 32);
EQ(EDOM, 33);
EQ(ERANGE, 34);
EQ(EAGAIN, 35);
EQ(EINPROGRESS, 36);
EQ(EALREADY, 37);
EQ(ENOTSOCK, 38);
EQ(EDESTADDRREQ, 39);
EQ(EMSGSIZE, 40);
EQ(EPROTOTYPE, 41);
EQ(ENOPROTOOPT, 42);
EQ(EPROTONOSUPPORT, 43);
EQ(ESOCKTNOSUPPORT, 44);
EQ(ENOTSUP, 45);
EQ(EPFNOSUPPORT, 46);
EQ(EAFNOSUPPORT, 47);
EQ(EADDRINUSE, 48);
EQ(EADDRNOTAVAIL, 49);
EQ(ENETDOWN, 50);
EQ(ENETUNREACH, 51);
EQ(ENETRESET, 52);
EQ(ECONNABORTED, 53);
EQ(ECONNRESET, 54);
EQ(ENOBUFS, 55);
EQ(EISCONN, 56);
EQ(ENOTCONN, 57);
EQ(ESHUTDOWN, 58);
EQ(ETOOMANYREFS, 59);
EQ(ETIMEDOUT, 60);
EQ(ECONNREFUSED, 61);
EQ(ELOOP, 62);
EQ(ENAMETOOLONG, 63);
EQ(EHOSTDOWN, 64);
EQ(EHOSTUNREACH, 65);
EQ(ENOTEMPTY, 66);
EQ(EPROCLIM, 67);
EQ(EUSERS, 68);
EQ(EDQUOT, 69);
EQ(ESTALE, 70);
EQ(EREMOTE, 71);
EQ(EBADRPC, 72);
EQ(ERPCMISMATCH, 73);
EQ(EPROGUNAVAIL, 74);
EQ(EPROGMISMATCH, 75);
EQ(EPROCUNAVAIL, 76);
EQ(ENOLCK, 77);
EQ(ENOSYS, 78);
EQ(EFTYPE, 79);
EQ(EAUTH, 80);
EQ(ENEEDAUTH, 81);
EQ(EPWROFF, 82);
EQ(EDEVERR, 83);
EQ(EOVERFLOW, 84);
EQ(EBADEXEC, 85);
EQ(EBADARCH, 86);
EQ(ESHLIBVERS, 87);
EQ(EBADMACHO, 88);
EQ(ECANCELED, 89);
EQ(EIDRM, 90);
EQ(ENOMSG, 91);
EQ(EILSEQ, 92);
EQ(ENOATTR, 93);
EQ(EBADMSG, 94);
EQ(EMULTIHOP, 95);
EQ(ENODATA, 96);
EQ(ENOLINK, 97);
EQ(ENOSR, 98);
EQ(ENOSTR, 99);
EQ(EPROTO, 100);
EQ(ETIME, 101);
EQ(EOPNOTSUPP, 102);
EQ(ENOPOLICY, 103);
EQ(ENOTRECOVERABLE, 104);
EQ(EOWNERDEAD, 105);
EQ(EQFULL, 106);
EQ(ENOTCAPABLE, 107);
EQ(ELAST, 107);
