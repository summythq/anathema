/* Darwin ctype.h. The _CTYPE_* class bits (runetype.h) are the values std::ctype_base::mask uses;
 * _DefaultRuneLocale.__runetype is the table ctype<char>::classic_table() returns. */
#ifndef SDKFREE_CTYPE_H
#define SDKFREE_CTYPE_H
#ifdef __cplusplus
extern "C" {
#endif
#include "_types.h"
#define _CTYPE_A 0x00000100L
#define _CTYPE_C 0x00000200L
#define _CTYPE_D 0x00000400L
#define _CTYPE_G 0x00000800L
#define _CTYPE_L 0x00001000L
#define _CTYPE_P 0x00002000L
#define _CTYPE_S 0x00004000L
#define _CTYPE_U 0x00008000L
#define _CTYPE_X 0x00010000L
#define _CTYPE_B 0x00020000L
#define _CTYPE_R 0x00040000L
#define _CTYPE_I 0x00080000L
#define _CTYPE_T 0x00100000L
#define _CTYPE_Q 0x00200000L
typedef struct {
    char __magic[8];
    char __encoding[32];
    void *__sgetrune;
    void *__sputrune;
    int __invalid_rune;
    uint32_t __runetype[256];
    /* the rest of the structure is not used here */
} _RuneLocale;
extern _RuneLocale _DefaultRuneLocale;
int isalnum(int);
int isalpha(int);
int isblank(int);
int iscntrl(int);
int isdigit(int);
int isgraph(int);
int islower(int);
int isprint(int);
int ispunct(int);
int isspace(int);
int isupper(int);
int isxdigit(int);
int tolower(int);
int toupper(int);
int isascii(int);
#ifdef __cplusplus
}
#endif
#endif
