/* host test for the Quarantine responsibility answers in loadkexts.c (x86_64 host, the file has x86 asm):
 *   clang -O1 -Wall -Wno-unused-function -o /tmp/loadkexts_test tools/xcp/loadkexts_test.c && /tmp/loadkexts_test
 * kernel functions are mocks, user addresses are plain host pointers. the argument blocks are filled the way
 * libquarantine 27.3 does (__qtn_syscall_responsibility_get2/get3, responsibility_get_attribution_for_audittoken). */
#include <assert.h>
#include <stdio.h>
#include <string.h>

typedef unsigned long long U;
static char proc, task, csblob[0x100];
static int finds, reles, pathfail;
static const char xml[] = "<plist><dict><key>com.apple.private.tcc.allow</key><array/></dict></plist>";
static unsigned char ents[8 + sizeof xml];

static int m_copyin(U u, void *k, U n) { memcpy(k, (void *)u, n); return 0; }
static int m_copyout(const void *k, U u, U n) { memcpy((void *)u, k, n); return 0; }
static int m_copyoutstr(const char *s, U u, U cap, U *done)
{
	U n = strlen(s) + 1;
	if (n > cap)
		return 63;
	memcpy((void *)u, s, n);
	*done = n;
	return 0;
}
static void *m_proc_find(long pid) { return (int)pid == 42 ? (finds++, &proc) : 0; }
static void m_proc_rele(void *p) { assert(p == &proc); reles++; }
static int m_pidversion(void *p) { assert(p == &proc); return 7; }
static U m_uniqueid(void *p) { (void)p; return 0x1234; }
static void *m_task(void *p) { (void)p; return &task; }
static void m_token(void *t, unsigned *tok) { assert(t == &task); for (int i = 0; i < 8; i++) tok[i] = 100 + i; tok[5] = 42; }
static int m_pathinfo(void *p, U arg, char *buf, unsigned sz, int *r)
{
	(void)p, (void)arg, (void)r;
	assert(sz == 1024);
	strcpy(buf, "/System/Library/PrivateFrameworks/SkyLight.framework/Resources/WindowServer");
	return pathfail;
}
static const char *m_teamid(void *p) { (void)p; return 0; }
static const char *m_identity(void *p) { (void)p; return "com.apple.WindowServer"; }
static void *m_blob(void *p) { (void)p; return csblob; }
static int m_platbin(void *p) { (void)p; return 1; }
static int m_csflags(void *p, U *f) { (void)p; *f = 0x26000301; return 0; }
static int m_platform(void *p) { (void)p; return 1; }
static int m_sdk(void *p) { (void)p; return 0x1b0300; }

#define COPYIN ((U)m_copyin)
#define COPYOUT ((U)m_copyout)
#define COPYOUTSTR ((U)m_copyoutstr)
#define PROC_FIND ((U)m_proc_find)
#define PROC_RELE ((U)m_proc_rele)
#define PROC_PIDVERSION ((U)m_pidversion)
#define PROC_UNIQUEID ((U)m_uniqueid)
#define PROC_TASK ((U)m_task)
#define TASK_GET_AUDIT_TOKEN ((U)m_token)
#define PROC_PIDPATHINFO_INTERNAL ((U)m_pathinfo)
#define CSPROC_GET_TEAMID ((U)m_teamid)
#define CS_IDENTITY_GET ((U)m_identity)
#define CSPROC_GET_BLOB ((U)m_blob)
#define CSPROC_GET_PLATFORM_BINARY ((U)m_platbin)
#define PROC_CSFLAGS ((U)m_csflags)
#define PROC_PLATFORM ((U)m_platform)
#define PROC_SDK ((U)m_sdk)
#include "loadkexts.c"

int main(void)
{
	/* cs_blob+0xc0 -> generic blob: magic, big-endian length, xml */
	unsigned len = sizeof ents - 1; /* the kernel blob has no trailing NUL */
	memcpy(ents, "\xfa\xde\x71\x71", 4);
	ents[4] = len >> 24, ents[5] = len >> 16, ents[6] = len >> 8, ents[7] = len;
	memcpy(ents + 8, xml, sizeof xml);
	*(void **)(csblob + 0xc0) = ents;

	/* tccd: responsibility_get_responsible_audit_token_for_audit_token(tok, &out, 0, 0) */
	unsigned tok[8] = {0};
	U z = 0, a[25] = {42, 7, (U)tok, (U)&z, 0};
	assert(sbx_syscall(0, 0xb6, (U)a) == 0);
	assert(tok[0] == 100 && tok[5] == 42 && tok[7] == 107);

	/* responsibility_get_attribution_for_audittoken, first with a too small entitlement buffer */
	char path[0x400] = {0}, team[0x40] = {0}, sid[0x80] = {0}, ent[0x4000] = {0};
	U lpath = sizeof path, lteam = sizeof team, lsid = sizeof sid, lent = 16, plat = 0, csfl = 0, off = 0;
	unsigned platform = 0, sdk = 0;
	U b[25] = {42, 7, 0, (U)&lpath, (U)path, (U)&off, (U)&lteam, (U)team, (U)&lsid, (U)sid, 0, (U)&plat, (U)&lent,
		   (U)ent, 0, 0, 0, (U)&platform, (U)&sdk, (U)&csfl, 0, 0, 0, 0, 0};
	assert(sbx_syscall(0, 0xb6, (U)b) == 34);
	assert(lent == len - 8);
	lent = sizeof ent;
	assert(sbx_syscall(0, 0xb6, (U)b) == 0);
	assert(lent == len - 8 && memcmp(ent, xml, lent) == 0);
	assert(!strcmp(path, "/System/Library/PrivateFrameworks/SkyLight.framework/Resources/WindowServer"));
	assert(lpath == strlen(path) + 1);
	assert(lteam == 0 && lsid == sizeof "com.apple.WindowServer" && !strcmp(sid, "com.apple.WindowServer"));
	assert(plat == 1 && platform == 1 && sdk == 0x1b0300 && csfl == 0x26000301 && off == 0);

	/* no path: size 0, so libquarantine leaves the path pointer NULL */
	pathfail = 3, lpath = sizeof path;
	assert(sbx_syscall(0, 0xb6, (U)b) == 0 && lpath == 0);
	pathfail = 0;

	/* stale pidversion and an unknown pid */
	a[1] = 8;
	assert(sbx_syscall(0, 0xb6, (U)a) == 3);
	a[0] = 43;
	assert(sbx_syscall(0, 0xb6, (U)a) == 3);

	/* responsibility_get_responsible_for_pid(42, &pid, &uniqueid, &len, buf) */
	U rpid = 0, uid = 0, l = sizeof path;
	U c[5] = {42, (U)&rpid, (U)&uid, (U)&l, (U)path};
	assert(sbx_syscall(0, 0xb4, (U)c) == 0 && rpid == 42 && uid == 0x1234 && l == strlen(path) + 1);

	assert(finds == 6 && reles == finds);
	/* the old answers stay */
	assert(sbx_syscall(0, 4, 0) == 22 && sbx_syscall(0, 0xb5, 0) == 0 && sbx_syscall(0, 0x10, 0) == 0);
	puts("loadkexts_test: ok");
	return 0;
}
