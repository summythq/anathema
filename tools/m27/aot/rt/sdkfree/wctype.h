/* Darwin wctype.h. wctype_t is an unsigned int; wctrans_t an int. */
#include "wchar.h"
#ifndef SDKFREE_WCTYPE_H
#define SDKFREE_WCTYPE_H
#ifdef __cplusplus
extern "C" {
#endif
typedef unsigned int wctype_t;
typedef int wctrans_t;
int iswalnum(wint_t);
int iswalpha(wint_t);
int iswblank(wint_t);
int iswcntrl(wint_t);
int iswdigit(wint_t);
int iswgraph(wint_t);
int iswlower(wint_t);
int iswprint(wint_t);
int iswpunct(wint_t);
int iswspace(wint_t);
int iswupper(wint_t);
int iswxdigit(wint_t);
int iswctype(wint_t, wctype_t);
wint_t towlower(wint_t);
wint_t towupper(wint_t);
wint_t towctrans(wint_t, wctrans_t);
wctrans_t wctrans(const char *);
wctype_t wctype(const char *);
#ifdef __cplusplus
}
#endif
#endif
