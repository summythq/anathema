/* Differential test for m27aot's LD1-4/ST1-4 (multiple structures) and LD1R-4R lowering. Build natively for
 * arm64, recompile with m27aot, run both and diff. */
#include <stdint.h>
#include <stdio.h>
#include <string.h>
static uint8_t mem[256], out[256];
static uint8_t vr[64];
static void fill(void) { for (int i = 0; i < 256; i++) mem[i] = (uint8_t)(i * 37 + 11); for (int i = 0; i < 64; i++) vr[i] = (uint8_t)(i * 91 + 7); memset(out, 0xee, sizeof out); }
static void dump(int k, const uint8_t *p, int n, uint64_t d) { printf("%d %llu", k, (unsigned long long)d); for (int i = 0; i < n; i++) printf(" %02x", p[i]); printf("\n"); }
int main(void) {
    uint8_t r[64]; uint64_t p;
    fill(); memset(r, 0xcc, 64); p = (uint64_t)mem;
    asm volatile("ldr q0, [%2]\n\tldr q1, [%2, #16]\n\tldr q2, [%2, #32]\n\tldr q3, [%2, #48]\n\tmov x1, #40\n\t" "ld1 {v0.16b}, [%0]" "\n\tstr q0, [%1]\n\tstr q1, [%1, #16]\n\tstr q2, [%1, #32]\n\tstr q3, [%1, #48]"
                 : "+r"(p) : "r"(r), "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    asm volatile("" ::: "memory");
    dump(0, r, 64, p - (uint64_t)mem);
    fill(); memset(r, 0xcc, 64); p = (uint64_t)mem;
    asm volatile("ldr q0, [%2]\n\tldr q1, [%2, #16]\n\tldr q2, [%2, #32]\n\tldr q3, [%2, #48]\n\tmov x1, #40\n\t" "ld1 {v0.8b}, [%0], #8" "\n\tstr q0, [%1]\n\tstr q1, [%1, #16]\n\tstr q2, [%1, #32]\n\tstr q3, [%1, #48]"
                 : "+r"(p) : "r"(r), "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    asm volatile("" ::: "memory");
    dump(1, r, 64, p - (uint64_t)mem);
    fill(); memset(r, 0xcc, 64); p = (uint64_t)mem;
    asm volatile("ldr q0, [%2]\n\tldr q1, [%2, #16]\n\tldr q2, [%2, #32]\n\tldr q3, [%2, #48]\n\tmov x1, #40\n\t" "ld1 {v0.4s, v1.4s}, [%0], #32" "\n\tstr q0, [%1]\n\tstr q1, [%1, #16]\n\tstr q2, [%1, #32]\n\tstr q3, [%1, #48]"
                 : "+r"(p) : "r"(r), "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    asm volatile("" ::: "memory");
    dump(2, r, 64, p - (uint64_t)mem);
    fill(); memset(r, 0xcc, 64); p = (uint64_t)mem;
    asm volatile("ldr q0, [%2]\n\tldr q1, [%2, #16]\n\tldr q2, [%2, #32]\n\tldr q3, [%2, #48]\n\tmov x1, #40\n\t" "ld1 {v0.2d, v1.2d, v2.2d}, [%0]" "\n\tstr q0, [%1]\n\tstr q1, [%1, #16]\n\tstr q2, [%1, #32]\n\tstr q3, [%1, #48]"
                 : "+r"(p) : "r"(r), "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    asm volatile("" ::: "memory");
    dump(3, r, 64, p - (uint64_t)mem);
    fill(); memset(r, 0xcc, 64); p = (uint64_t)mem;
    asm volatile("ldr q0, [%2]\n\tldr q1, [%2, #16]\n\tldr q2, [%2, #32]\n\tldr q3, [%2, #48]\n\tmov x1, #40\n\t" "ld1 {v0.8h, v1.8h, v2.8h, v3.8h}, [%0], #64" "\n\tstr q0, [%1]\n\tstr q1, [%1, #16]\n\tstr q2, [%1, #32]\n\tstr q3, [%1, #48]"
                 : "+r"(p) : "r"(r), "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    asm volatile("" ::: "memory");
    dump(4, r, 64, p - (uint64_t)mem);
    fill(); memset(r, 0xcc, 64); p = (uint64_t)mem;
    asm volatile("ldr q0, [%2]\n\tldr q1, [%2, #16]\n\tldr q2, [%2, #32]\n\tldr q3, [%2, #48]\n\tmov x1, #40\n\t" "ld1 {v0.1d, v1.1d}, [%0], x1" "\n\tstr q0, [%1]\n\tstr q1, [%1, #16]\n\tstr q2, [%1, #32]\n\tstr q3, [%1, #48]"
                 : "+r"(p) : "r"(r), "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    asm volatile("" ::: "memory");
    dump(5, r, 64, p - (uint64_t)mem);
    fill(); memset(r, 0xcc, 64); p = (uint64_t)mem;
    asm volatile("ldr q0, [%2]\n\tldr q1, [%2, #16]\n\tldr q2, [%2, #32]\n\tldr q3, [%2, #48]\n\tmov x1, #40\n\t" "ld2 {v0.16b, v1.16b}, [%0]" "\n\tstr q0, [%1]\n\tstr q1, [%1, #16]\n\tstr q2, [%1, #32]\n\tstr q3, [%1, #48]"
                 : "+r"(p) : "r"(r), "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    asm volatile("" ::: "memory");
    dump(6, r, 64, p - (uint64_t)mem);
    fill(); memset(r, 0xcc, 64); p = (uint64_t)mem;
    asm volatile("ldr q0, [%2]\n\tldr q1, [%2, #16]\n\tldr q2, [%2, #32]\n\tldr q3, [%2, #48]\n\tmov x1, #40\n\t" "ld2 {v0.4h, v1.4h}, [%0], #16" "\n\tstr q0, [%1]\n\tstr q1, [%1, #16]\n\tstr q2, [%1, #32]\n\tstr q3, [%1, #48]"
                 : "+r"(p) : "r"(r), "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    asm volatile("" ::: "memory");
    dump(7, r, 64, p - (uint64_t)mem);
    fill(); memset(r, 0xcc, 64); p = (uint64_t)mem;
    asm volatile("ldr q0, [%2]\n\tldr q1, [%2, #16]\n\tldr q2, [%2, #32]\n\tldr q3, [%2, #48]\n\tmov x1, #40\n\t" "ld2 {v0.2d, v1.2d}, [%0], x1" "\n\tstr q0, [%1]\n\tstr q1, [%1, #16]\n\tstr q2, [%1, #32]\n\tstr q3, [%1, #48]"
                 : "+r"(p) : "r"(r), "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    asm volatile("" ::: "memory");
    dump(8, r, 64, p - (uint64_t)mem);
    fill(); memset(r, 0xcc, 64); p = (uint64_t)mem;
    asm volatile("ldr q0, [%2]\n\tldr q1, [%2, #16]\n\tldr q2, [%2, #32]\n\tldr q3, [%2, #48]\n\tmov x1, #40\n\t" "ld3 {v0.8b, v1.8b, v2.8b}, [%0], #24" "\n\tstr q0, [%1]\n\tstr q1, [%1, #16]\n\tstr q2, [%1, #32]\n\tstr q3, [%1, #48]"
                 : "+r"(p) : "r"(r), "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    asm volatile("" ::: "memory");
    dump(9, r, 64, p - (uint64_t)mem);
    fill(); memset(r, 0xcc, 64); p = (uint64_t)mem;
    asm volatile("ldr q0, [%2]\n\tldr q1, [%2, #16]\n\tldr q2, [%2, #32]\n\tldr q3, [%2, #48]\n\tmov x1, #40\n\t" "ld3 {v0.4s, v1.4s, v2.4s}, [%0]" "\n\tstr q0, [%1]\n\tstr q1, [%1, #16]\n\tstr q2, [%1, #32]\n\tstr q3, [%1, #48]"
                 : "+r"(p) : "r"(r), "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    asm volatile("" ::: "memory");
    dump(10, r, 64, p - (uint64_t)mem);
    fill(); memset(r, 0xcc, 64); p = (uint64_t)mem;
    asm volatile("ldr q0, [%2]\n\tldr q1, [%2, #16]\n\tldr q2, [%2, #32]\n\tldr q3, [%2, #48]\n\tmov x1, #40\n\t" "ld4 {v0.4h, v1.4h, v2.4h, v3.4h}, [%0], #32" "\n\tstr q0, [%1]\n\tstr q1, [%1, #16]\n\tstr q2, [%1, #32]\n\tstr q3, [%1, #48]"
                 : "+r"(p) : "r"(r), "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    asm volatile("" ::: "memory");
    dump(11, r, 64, p - (uint64_t)mem);
    fill(); memset(r, 0xcc, 64); p = (uint64_t)mem;
    asm volatile("ldr q0, [%2]\n\tldr q1, [%2, #16]\n\tldr q2, [%2, #32]\n\tldr q3, [%2, #48]\n\tmov x1, #40\n\t" "ld4 {v0.16b, v1.16b, v2.16b, v3.16b}, [%0]" "\n\tstr q0, [%1]\n\tstr q1, [%1, #16]\n\tstr q2, [%1, #32]\n\tstr q3, [%1, #48]"
                 : "+r"(p) : "r"(r), "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    asm volatile("" ::: "memory");
    dump(12, r, 64, p - (uint64_t)mem);
    fill(); memset(r, 0xcc, 64); p = (uint64_t)mem;
    asm volatile("ldr q0, [%2]\n\tldr q1, [%2, #16]\n\tldr q2, [%2, #32]\n\tldr q3, [%2, #48]\n\tmov x1, #40\n\t" "ld4 {v0.2d, v1.2d, v2.2d, v3.2d}, [%0], #64" "\n\tstr q0, [%1]\n\tstr q1, [%1, #16]\n\tstr q2, [%1, #32]\n\tstr q3, [%1, #48]"
                 : "+r"(p) : "r"(r), "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    asm volatile("" ::: "memory");
    dump(13, r, 64, p - (uint64_t)mem);
    fill(); memset(r, 0xcc, 64); p = (uint64_t)mem;
    asm volatile("ldr q0, [%2]\n\tldr q1, [%2, #16]\n\tldr q2, [%2, #32]\n\tldr q3, [%2, #48]\n\tmov x1, #40\n\t" "ld1r {v0.4h}, [%0]" "\n\tstr q0, [%1]\n\tstr q1, [%1, #16]\n\tstr q2, [%1, #32]\n\tstr q3, [%1, #48]"
                 : "+r"(p) : "r"(r), "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    asm volatile("" ::: "memory");
    dump(14, r, 64, p - (uint64_t)mem);
    fill(); memset(r, 0xcc, 64); p = (uint64_t)mem;
    asm volatile("ldr q0, [%2]\n\tldr q1, [%2, #16]\n\tldr q2, [%2, #32]\n\tldr q3, [%2, #48]\n\tmov x1, #40\n\t" "ld1r {v0.16b}, [%0], #1" "\n\tstr q0, [%1]\n\tstr q1, [%1, #16]\n\tstr q2, [%1, #32]\n\tstr q3, [%1, #48]"
                 : "+r"(p) : "r"(r), "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    asm volatile("" ::: "memory");
    dump(15, r, 64, p - (uint64_t)mem);
    fill(); memset(r, 0xcc, 64); p = (uint64_t)mem;
    asm volatile("ldr q0, [%2]\n\tldr q1, [%2, #16]\n\tldr q2, [%2, #32]\n\tldr q3, [%2, #48]\n\tmov x1, #40\n\t" "ld1r {v0.2d}, [%0], x1" "\n\tstr q0, [%1]\n\tstr q1, [%1, #16]\n\tstr q2, [%1, #32]\n\tstr q3, [%1, #48]"
                 : "+r"(p) : "r"(r), "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    asm volatile("" ::: "memory");
    dump(16, r, 64, p - (uint64_t)mem);
    fill(); memset(r, 0xcc, 64); p = (uint64_t)mem;
    asm volatile("ldr q0, [%2]\n\tldr q1, [%2, #16]\n\tldr q2, [%2, #32]\n\tldr q3, [%2, #48]\n\tmov x1, #40\n\t" "ld2r {v0.4s, v1.4s}, [%0], #8" "\n\tstr q0, [%1]\n\tstr q1, [%1, #16]\n\tstr q2, [%1, #32]\n\tstr q3, [%1, #48]"
                 : "+r"(p) : "r"(r), "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    asm volatile("" ::: "memory");
    dump(17, r, 64, p - (uint64_t)mem);
    fill(); memset(r, 0xcc, 64); p = (uint64_t)mem;
    asm volatile("ldr q0, [%2]\n\tldr q1, [%2, #16]\n\tldr q2, [%2, #32]\n\tldr q3, [%2, #48]\n\tmov x1, #40\n\t" "ld3r {v0.8b, v1.8b, v2.8b}, [%0]" "\n\tstr q0, [%1]\n\tstr q1, [%1, #16]\n\tstr q2, [%1, #32]\n\tstr q3, [%1, #48]"
                 : "+r"(p) : "r"(r), "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    asm volatile("" ::: "memory");
    dump(18, r, 64, p - (uint64_t)mem);
    fill(); memset(r, 0xcc, 64); p = (uint64_t)mem;
    asm volatile("ldr q0, [%2]\n\tldr q1, [%2, #16]\n\tldr q2, [%2, #32]\n\tldr q3, [%2, #48]\n\tmov x1, #40\n\t" "ld4r {v0.8h, v1.8h, v2.8h, v3.8h}, [%0], #8" "\n\tstr q0, [%1]\n\tstr q1, [%1, #16]\n\tstr q2, [%1, #32]\n\tstr q3, [%1, #48]"
                 : "+r"(p) : "r"(r), "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    asm volatile("" ::: "memory");
    dump(19, r, 64, p - (uint64_t)mem);
    fill(); p = (uint64_t)out;
    asm volatile("ldr q0, [%1]\n\tldr q1, [%1, #16]\n\tldr q2, [%1, #32]\n\tldr q3, [%1, #48]\n\tmov x1, #40\n\t" "st1 {v0.16b}, [%0], #16"
                 : "+r"(p) : "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    dump(100, out, 80, p - (uint64_t)out);
    fill(); p = (uint64_t)out;
    asm volatile("ldr q0, [%1]\n\tldr q1, [%1, #16]\n\tldr q2, [%1, #32]\n\tldr q3, [%1, #48]\n\tmov x1, #40\n\t" "st1 {v0.2s, v1.2s}, [%0]"
                 : "+r"(p) : "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    dump(101, out, 80, p - (uint64_t)out);
    fill(); p = (uint64_t)out;
    asm volatile("ldr q0, [%1]\n\tldr q1, [%1, #16]\n\tldr q2, [%1, #32]\n\tldr q3, [%1, #48]\n\tmov x1, #40\n\t" "st1 {v0.4s, v1.4s, v2.4s, v3.4s}, [%0], #64"
                 : "+r"(p) : "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    dump(102, out, 80, p - (uint64_t)out);
    fill(); p = (uint64_t)out;
    asm volatile("ldr q0, [%1]\n\tldr q1, [%1, #16]\n\tldr q2, [%1, #32]\n\tldr q3, [%1, #48]\n\tmov x1, #40\n\t" "st2 {v0.16b, v1.16b}, [%0], #32"
                 : "+r"(p) : "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    dump(103, out, 80, p - (uint64_t)out);
    fill(); p = (uint64_t)out;
    asm volatile("ldr q0, [%1]\n\tldr q1, [%1, #16]\n\tldr q2, [%1, #32]\n\tldr q3, [%1, #48]\n\tmov x1, #40\n\t" "st2 {v0.2d, v1.2d}, [%0]"
                 : "+r"(p) : "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    dump(104, out, 80, p - (uint64_t)out);
    fill(); p = (uint64_t)out;
    asm volatile("ldr q0, [%1]\n\tldr q1, [%1, #16]\n\tldr q2, [%1, #32]\n\tldr q3, [%1, #48]\n\tmov x1, #40\n\t" "st2 {v0.4h, v1.4h}, [%0], x1"
                 : "+r"(p) : "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    dump(105, out, 80, p - (uint64_t)out);
    fill(); p = (uint64_t)out;
    asm volatile("ldr q0, [%1]\n\tldr q1, [%1, #16]\n\tldr q2, [%1, #32]\n\tldr q3, [%1, #48]\n\tmov x1, #40\n\t" "st3 {v0.8h, v1.8h, v2.8h}, [%0], #48"
                 : "+r"(p) : "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    dump(106, out, 80, p - (uint64_t)out);
    fill(); p = (uint64_t)out;
    asm volatile("ldr q0, [%1]\n\tldr q1, [%1, #16]\n\tldr q2, [%1, #32]\n\tldr q3, [%1, #48]\n\tmov x1, #40\n\t" "st4 {v0.8b, v1.8b, v2.8b, v3.8b}, [%0]"
                 : "+r"(p) : "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    dump(107, out, 80, p - (uint64_t)out);
    fill(); p = (uint64_t)out;
    asm volatile("ldr q0, [%1]\n\tldr q1, [%1, #16]\n\tldr q2, [%1, #32]\n\tldr q3, [%1, #48]\n\tmov x1, #40\n\t" "st4 {v0.4s, v1.4s, v2.4s, v3.4s}, [%0], #64"
                 : "+r"(p) : "r"(vr) : "v0", "v1", "v2", "v3", "x1", "memory");
    dump(108, out, 80, p - (uint64_t)out);
    return 0;
}
