// exitwhy PATH [args...]: spawn PATH, keep it as a zombie when it dies (WNOWAIT), and print the
// kernel's exit reason (namespace, code, flags, description) from proc_pidinfo before reaping it.
// If it is still alive after 3 s, report that and kill it.
#include <errno.h>
#include <signal.h>
#include <spawn.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/wait.h>
#include <unistd.h>
#include <libproc.h>

struct basic {
	uint32_t ns;
	uint64_t code;
	uint64_t flags;
	uint32_t bufsize;
} __attribute__((packed));

struct full {
	uint32_t ns;
	uint64_t code;
	uint64_t flags;
	uint32_t bufsize;
	uint64_t buf;
} __attribute__((packed));

#define PROC_PIDEXITREASONINFO 24
#define PROC_PIDEXITREASONBASICINFO 25

extern char **environ;

int main(int argc, char **argv) {
	if (argc < 2) return 2;
	pid_t pid;
	int e = posix_spawn(&pid, argv[1], NULL, NULL, argv + 1, environ);
	if (e) {
		printf("exitwhy: spawn %s: %s\n", argv[1], strerror(e));
		return 1;
	}
	siginfo_t si;
	int dead = 0;
	for (int i = 0; i < 300 && !dead; i++) {
		memset(&si, 0, sizeof si);
		if (waitid(P_PID, pid, &si, WEXITED | WNOHANG | WNOWAIT) == 0 && si.si_pid == pid) dead = 1;
		else usleep(10000);
	}
	if (!dead) {
		printf("exitwhy: %s pid %d still alive after 3s, killing\n", argv[1], pid);
		kill(pid, SIGKILL);
		waitpid(pid, NULL, 0);
		return 0;
	}
	printf("exitwhy: %s pid %d si_code %d si_status %d\n", argv[1], pid, si.si_code, si.si_status);
	struct basic b;
	memset(&b, 0, sizeof b);
	int n = proc_pidinfo(pid, PROC_PIDEXITREASONBASICINFO, 0, &b, sizeof b);
	if (n <= 0) printf("exitwhy:   basicinfo failed: %d errno %d %s\n", n, errno, strerror(errno));
	else printf("exitwhy:   namespace %u code 0x%llx flags 0x%llx bufsize %u\n", b.ns, (unsigned long long)b.code, (unsigned long long)b.flags, b.bufsize);
	static unsigned char kcd[16384];
	struct full f;
	memset(&f, 0, sizeof f);
	f.bufsize = sizeof kcd;
	f.buf = (uint64_t)(uintptr_t)kcd;
	n = proc_pidinfo(pid, PROC_PIDEXITREASONINFO, 1, &f, sizeof f);
	if (n <= 0) printf("exitwhy:   info failed: %d errno %d %s\n", n, errno, strerror(errno));
	else {
		// the description is a kcdata blob; print its printable runs
		uint32_t len = f.bufsize < sizeof kcd ? f.bufsize : sizeof kcd;
		char run[256];
		int r = 0;
		for (uint32_t i = 0; i <= len; i++) {
			unsigned char c = i < len ? kcd[i] : 0;
			if (c >= 32 && c < 127 && r < 255) run[r++] = c;
			else {
				if (r >= 4) run[r] = 0, printf("exitwhy:   desc \"%s\"\n", run);
				r = 0;
			}
		}
	}
	waitpid(pid, NULL, 0);
	return 0;
}
