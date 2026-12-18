// A struct returned in memory by a function of another translated image, called through a pointer: the caller sets x8 to
// its buffer and the indirect call goes to the other image's entry. Both are arm code, so x8 stays the result address;
// shifting it into x0 as for an x86 callee gave the callee the buffer as its first argument (KeePassXC: QtGui called a
// QtWidgets virtual returning a QStringList and the virtual read its object from the buffer's 0xaa fill).
// Build the library from sret_xlib_lib.c as @rpath/libsretx.dylib and link this against it.
#include <stdio.h>
#include <string.h>

struct big {
  long a, b, c, d;
};
struct obj;
struct vt {
  struct big (*get)(struct obj *, long);
};
struct obj {
  const struct vt *vt;
  long base;
};
struct big (*big_maker(void))(long, long);
void obj_init(struct obj *, long);

int main(void) {
  struct big (*f)(long, long) = big_maker();
  struct big r;
  memset(&r, 0xaa, sizeof r);
  r = f(6, 7);
  printf("through a pointer: %ld %ld %ld %ld\n", r.a, r.b, r.c, r.d);
  struct obj o;
  obj_init(&o, 100);
  memset(&r, 0xaa, sizeof r);
  r = o.vt->get(&o, 5);
  printf("through a vtable: %ld %ld %ld %ld\n", r.a, r.b, r.c, r.d);
  return 0;
}
