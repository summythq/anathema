// Replays the recorded oracle (fixture.txt) without a Mac: rebuilds each layout from its text and converts the recorded
// bytes both ways. Then the cases the recording can't hold: whose rules apply, bad values, refusals.
#include "../../rt/aot_swlayout.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
void swl_seed(const void *md, const swl_type *t, int boxed);
static swl_env env;
static int bad, off; // off: leave the values as they are, to see how many need the converter

static size_t hex(const char *s, uint8_t *b) {
    size_t n = 0;
    for (unsigned v; *s != '-' && sscanf(s, "%2x", &v) == 1 && s[1] > ' '; s += 2) b[n++] = (uint8_t)v;
    return n;
}
static int check(const swl_type *t, const uint8_t *in, const uint8_t *want, size_t n, int from, int to) {
    uint8_t v[4096], m[4096] = {0};
    memcpy(v, in, n), memset(v + n, 0x5a, 16);
    int r = off ? SWL_SAME : swl_convert(&env, t, v, from, to);
    swl_defined(&env, t, want, to, m);
    if (r == SWL_REFUSED || n != swl_size(t)) return 1;
    for (size_t i = 0; i < n; i++) if ((v[i] ^ want[i]) & m[i]) return 1;
    for (int i = 0; i < 16; i++) if (v[n + i] != 0x5a) return 1;
    return 0;
}
static const swl_type *layout(const char *s) { return swl_parse(&env, &s); }
static void expect(const char *what, int ok) { if (!ok) bad++, printf("FAILED: %s\n", what); }

int main(int argc, char **argv) {
    static char line[1 << 20], again[1 << 20], a[1 << 16], x[1 << 16], shape[1 << 20];
    static uint8_t ba[4096], bx[4096];
    off = argc > 2 && !strcmp(argv[2], "off");
    FILE *f = argc > 1 ? fopen(argv[1], "r") : NULL;
    if (!f) return 2;
    const swl_type *t = NULL;
    int shapes = 0, values = 0, wrong = 0;
    while (fgets(line, sizeof line, f)) {
        line[strcspn(line, "\n")] = 0;
        if (line[0] == 'D') {
            char *s;
            uint64_t w = strtoull(line + 2, &s, 16);
            int boxed = (int)strtol(s, &s, 10);
            swl_seed((void *)w, layout(s), boxed);
        } else if (line[0] == 'T') {
            t = layout(line + 2), shapes++, strcpy(shape, line + 2);
            swl_print(t, again, sizeof again);
            if (strcmp(again, shape)) bad++, printf("text changed: %s\n -> %s\n", shape, again);
        } else if (line[0] == 'V' && sscanf(line + 2, "%65535s %65535s", a, x) == 2) {
            size_t n = hex(a, ba);
            hex(x, bx), values++;
            int w = check(t, ba, bx, n, SWL_ARM, SWL_X86) | check(t, bx, ba, n, SWL_X86, SWL_ARM);
            wrong += w;
            if (w && !off && wrong < 10) printf("wrong: %s\n  arm %s\n  x86 %s\n", shape, a, x);
        }
    }
    printf("%d shapes, %d values, %d wrong\n", shapes, values, wrong);
    if (off) return wrong == 0;

    uint64_t v = 3, big[8] = {0};
    expect("arm #3 of a class reference is 6 on x86_64", swl_convert(&env, layout("(o 5 (h))"), &v, SWL_ARM, SWL_X86) == SWL_CONVERTED && v == 6);
    v = 5;
    expect("an odd word is a value on x86_64, not an inhabitant", swl_convert(&env, layout("(o 5 (h))"), &v, SWL_X86, SWL_ARM) == SWL_CONVERTED && v == 5);
    v = 0;
    expect("T? is the same on both", swl_is_same(layout("(o 1 (h))")) && !swl_is_same(layout("(o 1 (o 1 (h)))")));
    v = 0x100001000;
    expect("a reference needs no write", swl_look(&env, layout("(o 1 (o 1 (h)))"), &v, SWL_ARM, 0) == SWL_SAME && swl_look(&env, layout("(o 1 (o 1 (h)))"), &v, SWL_X86, 0) == SWL_SAME);
    v = 1;
    expect("the nil inside an optional does", swl_look(&env, layout("(o 1 (o 1 (h)))"), &v, SWL_ARM, 0) == SWL_CONVERTED && v == 1);
    v = 9;
    expect("no case #9: refused, bytes kept", swl_convert(&env, layout("(o 5 (h))"), &v, SWL_ARM, SWL_X86) == SWL_REFUSED && v == 9 && env.refused[SWL_VALUE] == 1);
    big[0] = 1, big[1] = 0x600000000000, big[4] = 1000;
    uint64_t was[8];
    memcpy(was, big, sizeof was);
    expect("a refusal in one field leaves the others alone", swl_convert(&env, layout("(s 40 0 (o 1 (o 1 (h))) 8 (h) 16 (o 1 (o 1 (h))) 32 (o 2 (h)))"), big, SWL_ARM, SWL_X86) == SWL_REFUSED && !memcmp(was, big, sizeof was));
    uint64_t small[2] = {1, 2ull << 62 | 0x0ffffffffffffff8}; // the small payload's enum, garbage behind it
    expect("garbage behind a small payload doesn't reach the new side's spare bits", swl_convert(&env, layout("(m 1 (s 16 0 (i 8) 8 (h)) (s 16 0 (i 8) 8 (h)) (n 1 2))"), small, SWL_ARM, SWL_X86) != SWL_REFUSED && small[1] == (2ull << 62 | 0x00fffffffffffff8));
    char tags[4096] = "(m 0"; // 129 references: 7 spare bits hold the tag on arm64 only up to 128
    for (int i = 0; i < 129; i++) strcat(tags, " (h)");
    strcat(tags, ")");
    expect("different sizes are refused", swl_reason(layout(tags)) == SWL_SIZE);
    if (bad) printf("%d failed\n", bad);
    return bad || wrong || !values;
}
