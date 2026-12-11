// Calls a Swift function with packed arm64 stack arguments. Build: swiftc -O -target arm64-apple-macos14
//   -I arm64 -L. -lPK tests/swift_pk_test.swift -Xlinker -rpath -Xlinker @executable_path
import PK
print(pkcall(1, 2, 3, 4, 5, 6, 7, 8, true, -300, 200, -70000, "str", true, 2.5))
print(pkcall(-1, -2, -3, -4, -5, -6, -7, -8, false, 12345, 7, 123456789, "two", false, -1.25))
