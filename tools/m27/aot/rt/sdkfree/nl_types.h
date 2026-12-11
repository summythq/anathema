/* Darwin message catalogs: nl_catd is a pointer, NL_CAT_LOCALE 1. */
#ifndef SDKFREE_NL_TYPES_H
#define SDKFREE_NL_TYPES_H
#ifdef __cplusplus
extern "C" {
#endif
typedef int nl_item;
typedef void *nl_catd;
#define NL_SETD 1
#define NL_CAT_LOCALE 1
nl_catd catopen(const char *, int);
char *catgets(nl_catd, int, int, const char *);
int catclose(nl_catd);
#ifdef __cplusplus
}
#endif
#endif
