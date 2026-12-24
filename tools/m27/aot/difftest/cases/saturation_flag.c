// difftest: flags=-O1
// FPSR.QC, the flag that tells that a saturating instruction saturated, in every shape of them.
#include <arm_neon.h>
#include <stdint.h>
#include <stdio.h>
#define R(name, op) { uint64_t f; uint64x2_t r; __asm__ volatile("msr fpsr, xzr" ::: "memory"); __asm__ volatile(op : "=w"(r) : "w"(a), "w"(b)); __asm__ volatile("mrs %0, fpsr" : "=r"(f)::"memory"); printf(" " name "=%d", (int)(f >> 27 & 1)); sum = sum * 31 + r[0] + r[1] * 7; }
#define A4(o) R(#o " 4s", #o " %0.4s, %1.4s, %2.4s") R(#o " 8b", #o " %0.8b, %1.8b, %2.8b") R(#o " 8h", #o " %0.8h, %1.8h, %2.8h") R(#o " 2d", #o " %0.2d, %1.2d, %2.2d") R(#o " d", #o " %d0, %d1, %d2") R(#o " h", #o " %h0, %h1, %h2")
static uint64_t sum;
__attribute__((noinline)) static void run(uint64x2_t a, uint64x2_t b) {
  A4(sqadd) A4(uqadd) A4(sqsub) A4(uqsub) R("sqdmulh", "sqdmulh %0.4s, %1.4s, %2.4s") R("sqxtn", "sqxtn %0.2s, %1.2d") R("sqabs", "sqabs %0.16b, %1.16b") R("sqshl", "sqshl %0.4s, %1.4s, #3")
  printf(" %016llx\n", (unsigned long long)sum);
}
int main(void) {
  run((uint64x2_t){0, 0}, (uint64x2_t){0, 0}); run((uint64x2_t){1, 2}, (uint64x2_t){1, 1}); run((uint64x2_t){0x7fffffffffffffff, 5}, (uint64x2_t){1, 1});
  run((uint64x2_t){0x8000000080008080, 0x80}, (uint64x2_t){0x8000000080008080, 1}); run((uint64x2_t){1, ~0ull}, (uint64x2_t){1, 1}); run((uint64x2_t){0, 0}, (uint64x2_t){0, 1});
}
