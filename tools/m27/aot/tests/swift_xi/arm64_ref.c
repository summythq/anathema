/* On an arm64 Mac: clang arm64_ref.c -L$(xcrun --show-sdk-path)/usr/lib/swift -lswiftCore && ./a.out > arm64.expected */
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include "probe.h"
typedef struct { void *copies[6]; unsigned (*get_tag)(const void *, unsigned, const void *);
                 void (*store_tag)(void *, unsigned, unsigned, const void *); uint64_t size, stride; uint32_t flags, xi_count; } vwt;
extern const vwt bo __asm__("_$sBoWV"), bO __asm__("_$sBOWV"), bb __asm__("_$sBbWV");
extern const char mo __asm__("_$sBoN"), mO __asm__("_$sBON"), mb __asm__("_$sBbN");
int main(void) { PROBE("Bo", &bo, &mo); PROBE("BO", &bO, &mO); PROBE("Bb", &bb, &mb); }
