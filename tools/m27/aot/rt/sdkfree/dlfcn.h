/* libdyld. Dl_info layout: four pointers (fname, fbase, sname, saddr), 32 bytes. */
#ifndef SDKFREE_DLFCN_H
#define SDKFREE_DLFCN_H
typedef struct dl_info {
    const char *dli_fname;
    void *dli_fbase;
    const char *dli_sname;
    void *dli_saddr;
} Dl_info;
#define RTLD_LAZY 0x1
#define RTLD_NOW 0x2
#define RTLD_NOLOAD 0x10
#define RTLD_NODELETE 0x80
#define RTLD_DEFAULT ((void *)-2)
#ifdef __cplusplus
extern "C" {
#endif
int dladdr(const void *, Dl_info *);
void *dlsym(void *, const char *);
void *dlopen(const char *, int);
#ifdef __cplusplus
}
#endif
#endif
