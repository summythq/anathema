// difftest: flags=-Os
// A10: a computed goto over label differences: a table without a bounds check, its base a label from the constant pool.
// Interpreters use the form; there the dispatch is copied to the end of every case, with table and base in registers.
#include <stdio.h>
#define N __attribute__((noinline))
N static long rel(int k, long a) { static const int t[] = {&&x - &&x, &&y - &&x, &&z - &&x}; goto *(&&x + t[k]); x: a++; y: a += 20; z: return a * 2; }
N static long back(int k, long a) { static const int t[] = {&&x - &&z, &&y - &&z, &&z - &&z}; goto *(&&z + t[k]); x: a++; y: a += 20; z: return a * 2; }
N static long run(const unsigned char *p, long a) {
  static const int t[] = {&&end - &&end, &&inc - &&end, &&dbl - &&end, &&neg - &&end, &&out - &&end, &&loop - &&end}; long st[8] = {a}; int sp = 0, left = 3; const unsigned char *s = p;
#define NEXT goto *(&&end + t[*p++])
  NEXT;
  inc: st[sp] += 1; NEXT;
  dbl: st[sp + 1] = st[sp] * 2; sp++; NEXT;
  neg: st[sp] = -st[sp]; NEXT;
  out: printf("  sp %d %ld\n", sp, st[sp]); NEXT;
  loop: if (left-- > 0) p = s, sp &= 1; NEXT;
  end: return st[sp] + sp; }
int main(void) { for (volatile int i = 0; i < 3; i++) printf("%ld %ld\n", rel(i, 5), back(i, 5));
  printf("%ld\n", run((const unsigned char[]){1, 2, 3, 4, 1, 5, 2, 4, 0}, 7)); }
