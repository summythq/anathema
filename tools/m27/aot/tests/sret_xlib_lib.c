// The callee half of sret_xlib_test: a function returning a struct in memory (x8 on arm64), reached through a pointer.
struct big {
  long a, b, c, d;
};

struct big make_big(long x, long y) {
  struct big r = {x, y, x + y, x * y};
  return r;
}

// a C++-like virtual call: an object whose first word is its "vtable"
struct obj;
struct vt {
  struct big (*get)(struct obj *, long);
};
struct obj {
  const struct vt *vt;
  long base;
};
static struct big obj_get(struct obj *o, long k) {
  struct big r = {o->base, k, o->base + k, 7};
  return r;
}
static const struct vt the_vt = {obj_get};

struct big (*big_maker(void))(long, long) { return make_big; }
void obj_init(struct obj *o, long base) {
  o->vt = &the_vt;
  o->base = base;
}
