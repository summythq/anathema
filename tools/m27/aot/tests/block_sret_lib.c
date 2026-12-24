// The other image of block_sret_test: it makes blocks the program calls, and calls one the program made.
#include <Block.h>
struct rect {
  double x, y, w, h;
};
struct xf {
  double a, b, c, d, tx, ty;
};
typedef struct xf (^mapper)(struct rect);
typedef struct xf (^plain)(long);

mapper make_mapper(double k) {
  return Block_copy(^(struct rect r) {
    struct xf t = {r.x * k, r.y * k, r.w * k, r.h * k, k, -k};
    return t;
  });
}
plain make_plain(double k) {
  return Block_copy(^(long n) {
    struct xf t = {n, k, n * k, n + k, n - k, 1};
    return t;
  });
}
double call_mapper(mapper m) {
  struct rect r = {1, 2, 3, 4};
  struct xf t = m(r);
  return t.a + t.b * 10 + t.c * 100 + t.d * 1000 + t.tx * 10000 + t.ty * 100000;
}
