// Blocks that return a struct in memory (x8 on arm64, a hidden first argument on x86_64) and take one by value, called
// from another translated image. Such an invoke has a typed entry, which takes the x86_64 convention; the caller's
// aot_icall_sret must marshal by its signature. With the word mapping the block's own address was taken for the result
// buffer, so the result was written over the block and the caller's buffer kept its fill.
// Build the library from block_sret_lib.c as @rpath/libblocksret.dylib, translate both, and link this against it:
//   clang -fblocks; as a difftest case: flags="-O1 -fblocks" xlib=block_sret_lib.c:libblocksret.dylib
#include <Block.h>
#include <stdio.h>
#include <string.h>

struct rect {
  double x, y, w, h;
};
struct xf {
  double a, b, c, d, tx, ty;
};
typedef struct xf (^mapper)(struct rect);
typedef struct xf (^plain)(long);
mapper make_mapper(double);
plain make_plain(double);
double call_mapper(mapper);

static void show(const char *what, const struct xf *t) {
  printf("%s: %g %g %g %g %g %g\n", what, t->a, t->b, t->c, t->d, t->tx, t->ty);
}

int main(void) {
  setvbuf(stdout, 0, _IOLBF, 0);
  mapper m = make_mapper(2);
  struct xf t;
  for (int i = 0; i < 2; i++) { // twice: the first call must leave the block as it was
    memset(&t, 0xaa, sizeof t);
    t = m((struct rect){1 + i, 2, 3, 4});
    show("takes a rect, returns a transform", &t);
  }
  plain p = make_plain(0.5);
  memset(&t, 0xaa, sizeof t);
  t = p(7);
  show("returns a transform", &t);
  double k = 3;
  printf("the other way: %g\n", call_mapper(^(struct rect r) {
           struct xf u = {r.x + k, r.y, r.w, r.h, 5, 6};
           return u;
         }));
  Block_release(m);
  Block_release(p);
  return 0;
}
