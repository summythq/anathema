/* Test of fix88-demux27.S: clang -arch x86_64 -DTEST -o t fix88-demux27-test.c fix88-demux27.S && ./t */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

struct routine { void *impl, *stub; uint32_t argc, descr; void *argd; uint64_t maxreply; };
struct subsystem { void *server; int32_t start, end; uint64_t maxsize, reserved; struct routine r[22]; };

bool demux27(void *ctx, const struct subsystem *const *subs, size_t n, void *dmsg);

static const uint64_t ndr = 0x1122334455667788ull;
const uint64_t *mock_ndrp = &ndr;
static struct subsystem seen;
static void *seen_ctx, *seen_dmsg;
static size_t seen_n;
static int calls, bad;

#define CHECK(c, ...) do { if (!(c)) { bad++; printf(__VA_ARGS__); putchar('\n'); } } while (0)

/* what libdispatch does with the table, while it is still alive on demux27's stack */
bool mock_demux(void *ctx, const struct subsystem *const *subs, size_t n, void *dmsg)
{
	calls++;
	seen_ctx = ctx, seen_n = n, seen_dmsg = dmsg;
	memcpy(&seen, subs[0], sizeof seen);
	for (int id = 1; id <= 18; id += 17) {
		uint32_t reply[16] = {0};
		((void (*)(void *, void *))subs[0]->r[id].stub)(NULL, reply);
		uint64_t got;
		memcpy(&got, &reply[6], 8);
		CHECK(got == ndr && reply[8] == (uint32_t)-303, "id %d: bad MIG_BAD_ID reply", id);
	}
	return n != 7;
}

int main(void)
{
	/* index: macOS 27 id, value: Tahoe id (-1: new in 27) */
	static const int want[22] = {0, -1, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, -1, 17, 18, 19};
	static struct { struct subsystem s; } old;
	old.s = (struct subsystem){.server = (void *)0xabcd, .start = 0, .end = 20, .maxsize = 0x38};
	for (int i = 0; i < 20; i++)
		old.s.r[i] = (struct routine){.stub = (void *)(uintptr_t)(0x1000 + i), .argc = 100 + i,
					      .maxreply = 0x200 + i};
	const struct subsystem *subs[] = {&old.s};
	int ctx, dmsg;

	bool ok = demux27(&ctx, subs, 1, &dmsg);
	CHECK(ok && calls == 1, "result or call count wrong");
	CHECK(seen_ctx == &ctx && seen_dmsg == &dmsg && seen_n == 1, "arguments not passed through");
	CHECK(seen.server == old.s.server && seen.start == 0 && seen.end == 22 && seen.maxsize == 0x38 && !seen.reserved,
	      "header wrong: start %d end %d", seen.start, seen.end);
	for (int id = 0; id < 22; id++) {
		struct routine *r = &seen.r[id];
		if (want[id] < 0)
			CHECK(r->stub && !r->impl && !r->argd && r->maxreply == 0x24, "id %d: hole wrong", id);
		else
			CHECK(!memcmp(r, &old.s.r[want[id]], sizeof *r), "id %d: not Tahoe id %d", id, want[id]);
	}
	printf("failures %d\n", bad);
	return bad != 0;
}
