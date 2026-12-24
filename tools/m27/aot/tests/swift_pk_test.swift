// Calls a Swift function with packed arm64 stack arguments. Build: swiftc -O -target arm64-apple-macos14
//   -I arm64 -L. -lPK tests/swift_pk_test.swift -Xlinker -rpath -Xlinker @executable_path
import PK
print(pkcall(1, 2, 3, 4, 5, 6, 7, 8, true, -300, 200, -70000, "str", true, 2.5))
print(pkcall(-1, -2, -3, -4, -5, -6, -7, -8, false, 12345, 7, 123456789, "two", false, -1.25))
let long = "collapsed-states-of-a-list-long-enough-to-live-on-the-heap"
let r = PKRow("title in two registers, long enough for the heap", 1, 2, 3, 4, 5, 6, true, false, long + "-end", true)
print(r.title, r.x, r.y, r.name ?? "nil", r.z)
