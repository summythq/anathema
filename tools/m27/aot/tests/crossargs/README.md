# Calls between two translated images lose arguments past 24 words

`probe` in `lib.swift` takes 28 `Int`s. Build `lib.swift` as `libSmall.dylib` (module `Small`) and
`main.swift` against it for arm64, then translate both with m27aot.

Native and translated should both print 1 to 28.

Before the fix the translated run printed 1 to 24, then `0, 0, 0, 0`: a call into another translated
image goes through `aot_call_generic` (`rt/aot_rt.c`), which carried x0 to x7 and only 16 words of
the arm stack, and `aot_enter_c` copied the same 16 back. Swift strings take two words each, so an
initialiser with a dozen optional strings was past the limit (seen in NetNewsWire,
`Articles.Article.init`: everything from the 13th argument on was lost, then a NULL dereference).

Both sides now carry up to 128 stack words between translated images. The count the callee takes is
not known at run time, so anything past x0 to x7 plus 128 words is still dropped.
