// WindowServer only: a call from QuartzCore to address 0 answers 0 instead of ending WindowServer, and with it the session.
//
// macOS 26C62, x86_64: for the filter colorInvertDisplayAware ("is this display inverted?") QuartzCore's Metal renderer
// calls a function that nobody has given it. One app that uses the filter is enough (Digital Color Meter does). The crash
// report shows it: pc 0, called from QuartzCore's prepare_one_filter. 0 is "not inverted".
// Every other fault, and a call to 0 from anywhere else, crashes as before, with its report.
#import <Foundation/Foundation.h>
#include "vk.h"
#include <atomic>
#include <dlfcn.h>
#include <cstring>
#include <stdlib.h>
#include <mach-o/getsect.h>
#include <signal.h>
#include <sys/ucontext.h>

#if defined(__x86_64__)
static uintptr_t gLow, gHigh; // QuartzCore's code
static struct sigaction gBefore;

static void onFault(int sig, siginfo_t *info, void *ctx)
{
	auto &s = ((ucontext_t *)ctx)->uc_mcontext->__ss;
	if (!s.__rip) {
		uintptr_t back = *(uintptr_t *)s.__rsp; // the call has just pushed it, so the stack is readable
		if (back >= gLow && back < gHigh) {
			static std::atomic<bool> said;
			if (!said.exchange(true))
				anaLog("QuartzCore called a function that is not there (from its code + 0x%lx): answered with 0", (unsigned long)(back - gLow));
			s.__rax = 0;
			s.__rip = back;
			s.__rsp += 8;
			return;
		}
	}
	sigaction(sig, &gBefore, nullptr); // the same instruction faults again, for whoever was there before
}

__attribute__((constructor)) static void anaCatchNullCalls(void)
{
	if (strcmp(getprogname(), "WindowServer")) return;
	Dl_info d;
	void *p = dlsym(RTLD_DEFAULT, "CACurrentMediaTime");
	unsigned long n = 0;
	if (!p || !dladdr(p, &d) || !getsegmentdata((const mach_header_64 *)d.dli_fbase, "__TEXT", &n) || !n) return;
	gLow = (uintptr_t)d.dli_fbase;
	gHigh = gLow + n;
	struct sigaction a = {};
	a.sa_sigaction = onFault;
	a.sa_flags = SA_SIGINFO;
	sigaction(SIGSEGV, &a, &gBefore);
}
#endif
