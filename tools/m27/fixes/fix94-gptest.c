// take a user-mode #GP(0) on purpose: call through a non-canonical pointer (the same kind of value libunwind called
// in boot179's freeze). A healthy kernel turns it into SIGSEGV/SIGBUS for this process only.
#include <stdio.h>
int main(void) {
	void (*f)(void) = (void (*)(void))0x0020019008070c10ULL;
	fprintf(stderr, "gptest: calling %p\n", (void *)f); fflush(stderr);
	f();
	fprintf(stderr, "gptest: returned?\n");
	return 0;
}
