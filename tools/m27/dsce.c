#include <stdio.h>
#include <dlfcn.h>
typedef int (*fn)(const char*, const char*, void(^)(unsigned,unsigned));
int main(int c, char**v){ void*h=dlopen("/usr/lib/dsc_extractor.bundle",RTLD_LAZY); if(!h){puts(dlerror());return 1;}
 fn f=(fn)dlsym(h,"dyld_shared_cache_extract_dylibs_progress"); if(!f){puts("nosym");return 1;}
 return f(v[1],v[2],^(unsigned a,unsigned b){ if(a%200==0) fprintf(stderr,"%u/%u\n",a,b);});}
