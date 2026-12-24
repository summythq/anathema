#include <stdio.h>
#include <string.h>
typedef unsigned long u64; typedef unsigned u32;
#include "aot_pop.h"
static aot_site sites[AOT_SITES]; static int trapped;
static u64 callers[AOT_CALLERS]; static const char *caller_lib; static int asked; static const char *lib(u64 r){ (void)r; asked++; return caller_lib; }
#define CONC "/usr/lib/swift/libswift_Concurrency.dylib"
extern u64 word; extern void *callfn; long shift(void);
static u64 w[14]; static int nw;
void _aot_enter_c(u64 *f){ u64 *rsp=(u64*)f[12]; for(int i=0;i<nw;i++) w[i]= i<6? f[i] : rsp[i-5]; f[384/8]=0; f[392/8]=0; u64 e=f[11]; if(aot_async_ret(e,rsp)&&aot_async_caller(callers,rsp[0],lib)){ f[392/8]=aot_async_pop(sites,rsp[0],rsp[-1],(u64)rsp,(e>>40&255)*8); if(!f[392/8]) trapped++; } }
void native_1(void);void native_2(void);void native_3(void);void native_4(void);void native_5(void);void native_6(void);void native_7(void);void native_8(void);void native_9(void);void native_10(void);void native_11(void);void native_12(void);void native_13(void);void native_14(void);
static void *fn[]={0,native_1,native_2,native_3,native_4,native_5,native_6,native_7,native_8,native_9,native_10,native_11,native_12,native_13,native_14};
static u64 area_of(int n){ int s=n-6; return s<=1?8:(s&1?8*s:8*s+8); }
static int bad;
static void one(const char *what,int n,u64 lo){ nw=n; callfn=fn[n]; word=(lo/8)<<40; trapped=0; long d=shift(); int args=1; for(int i=0;i<n;i++) args&=w[i]==100u+i;
 int ok=!d&&args&&!trapped; bad+=!ok; printf("%-34s %2d words, at least %3lu: rsp %ld too low, args %s%s: %s\n",what,n,lo,d,args?"ok":"WRONG",trapped?", trap":"",ok?"ok":"FAIL"); }
long plain_shift(void);
int main(void){
 /* a plain function m27aot could not classify, called by a library that has `sub rsp, 8` after the call: nothing popped */
 word=1ul<<40; const char *no[]={"/System/Library/Frameworks/SwiftUICore.framework/Versions/A/SwiftUICore","/usr/lib/swift/libswiftCore.dylib"};
 for(int i=0;i<2;i++){ memset(callers,0,sizeof callers); caller_lib=no[i]; asked=0; long d=plain_shift(), d2=plain_shift(); int ok=!d&&!d2&&asked==1; bad+=!ok; printf("plain call from %s: rsp off by %ld, %ld, asked %d: %s\n",strrchr(no[i],'/')+1,d,d2,asked,ok?"ok":"FAIL"); }
 memset(callers,0,sizeof callers); memset(sites,0,sizeof sites); trapped=0; caller_lib=CONC;
 one("first entry at a site is large",8,24); one("then a small one",1,8);
 for(int n=1;n<=14;n++) one("signature known",n,area_of(n));
 for(int n=1;n<=14;n++) one("last arguments unread (bound 8)",n,8);
 memset(sites,0,sizeof sites); one("fresh table, small first",1,8); one("then large, unread",14,8); one("old translation, no bound",9,0);
 /* contradictions: pure arithmetic, no stack involved */
 aot_site t[AOT_SITES]; memset(t,0,sizeof t); u64 f=0x10000; int c=0;
 for(int i=0;i<100;i++) c+=aot_async_pop(t,0x4000,f+0x88+8,f,8)!=8;
 c+=aot_async_pop(t,0x4000,f+0x88+8+16,f,8)!=24; c+=aot_async_pop(t,0x4000,f+0x88+8+12*8,f,8)!=104;
 c+=aot_async_pop(t,0x4000,f+0x88+8+8,f,8)!=0;      /* misaligned: trap */
 c+=aot_async_pop(t,0x4000,f+0x88+8,f,24)!=0;       /* settled site, signature says more: trap */
 c+=aot_async_pop(t,0x4000,f+0x88+8+4096,f,8)!=0;   /* larger than any call can be: trap */
 c+=aot_async_pop(t,0x4000,f-64,f,24)!=24;          /* rbp is no frame pointer: the signature */
 /* a bound larger than the frame is wrong: the site's numbers win, and a fresh site takes the minimum */
 memset(t,0,sizeof t); for(int i=0;i<3;i++) c+=aot_async_pop(t,0x5000,f+112+8,f,8)!=8;
 c+=aot_async_pop(t,0x5000,f+112+8,f,184)!=8; c+=aot_async_pop(t,0x6000,f+112+8,f,152)!=8;
 printf("contradictions: %d wrong\n",c); bad+=c;
 /* the frame sret_cb_call builds for a native adapter: no return address, a 32-bit entry word (no ret bit) */
 static u64 stk[19]; u64 *volatile sp=stk; int r=aot_async_ret(5,sp); printf("adapter frame without a return address: %s\n",r?"FAIL":"ok"); bad+=r;
 printf("%d failed\n",bad); return bad!=0; }
