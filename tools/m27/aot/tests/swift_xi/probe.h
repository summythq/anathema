/* What a single reference's value witnesses do with the empty cases: one line per question. main.c asks the runtime's
 * arm-rule copies, arm64_ref.c the real ones of an arm64 Mac's libswiftCore (its output is arm64.expected). */
#define PROBE(n, t, self) do { \
    const unsigned long long in[] = { 0, 1, 2, 3, 4, 5, 0x7ffffffd, 0x7ffffffe, 0x7fffffff, 0x80000000, 0xfffffffe, 0xffffffff, 0x100000000, 0x600000001230 }; \
    const unsigned tags[] = { 0, 1, 2, 3, 4, 0x7ffffffe, 0x7fffffff, 0x80000000, 0x80000002 }; \
    printf("%s size %llu stride %llu flags %x xi %x\n", n, (unsigned long long)(t)->size, (unsigned long long)(t)->stride, (t)->flags, (t)->xi_count); \
    for (unsigned i = 0; i < sizeof in / 8; i++) printf("%s get %llx = %x\n", n, in[i], (t)->get_tag(&in[i], 0x7fffffff, self)); \
    for (unsigned i = 0; i < sizeof tags / 4; i++) { \
        unsigned e = tags[i] > 0x7fffffff ? 0x80000004 : 0x7fffffff; \
        unsigned char b[16]; memset(b, 0xaa, 16); (t)->store_tag(b, tags[i], e, self); \
        unsigned long long w; memcpy(&w, b, 8); \
        printf("%s store %x of %x = %llx tagbyte %x reads %x\n", n, tags[i], e, w, b[8], (t)->get_tag(b, e, self)); \
    } } while (0)
