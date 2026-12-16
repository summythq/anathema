# Calls between two translated images lose arguments past 24 words

`probe` in `lib.swift` takes 28 `Int`s. Build `lib.swift` as `libSmall.dylib` (module `Small`) and
`main.swift` against it for arm64, then translate both with m27aot.

Native: prints 1 to 28. Translated: prints 1 to 24, then `0, 0, 0, 0`.

Cause: a call into another translated image goes through `aot_call_generic` (`rt/aot_rt.c`), which
carries x0 to x7 and 16 words of the arm stack. Anything after that is dropped. Swift strings take
two words each, so an initialiser with a dozen optional strings is already past the limit
(seen in NetNewsWire, `Articles.Article.init`: everything from the 13th argument on is lost, then a
NULL dereference).

Possible fix, not tried: when the target is a translated entry (`aot_is_entry` already detects this),
enter it with the arm register file and stack as they are instead of converting to the x86_64 ABI
and back.
