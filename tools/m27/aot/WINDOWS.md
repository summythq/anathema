# m27aot on Windows

m27aot has no dependencies, so it builds for Windows with plain cargo:

```
cargo build --release --target x86_64-pc-windows-msvc
```

(on a Windows machine with the MSVC build tools, or `cargo xwin build` from Linux/macOS). `cargo check --target x86_64-pc-windows-msvc` needs nothing but the target installed.

## What a Windows install needs next to `m27aot.exe`

The `--portable` mode (the only one off macOS) compiles the generated C with a clang and merges the objects itself; it never calls Apple's `ld` or `codesign`. The runtime objects are built once on a Mac and passed with `--rt-objs DIR` (`aot_rt.c.o`, `aot_abi.c.o`, `aot_x86.s.o`, `aot_cxx.cpp.o`, `rt.stamp`; `tools/m27/rt-manifest.sh`). `aot.h` is built into the program, so no source tree is needed.

The compiler is LLVM's clang, which you ship with the program. LLVM is Apache-2.0 with LLVM exceptions, which allows redistributing the binaries; include its `LICENSE.TXT` in the bundle.

1. Take the official `clang+llvm-<ver>-x86_64-pc-windows-msvc` archive from the LLVM release page (or install LLVM and copy from `C:\Program Files\LLVM`). It must be a build with the X86 target, which the official ones are.
2. Copy what clang needs into a folder `llvm` next to `m27aot.exe`:

   ```
   m27aot.exe
   llvm\bin\clang.exe          (and any DLLs it sits with; the official archive's clang.exe is self-contained)
   llvm\lib\clang\<ver>\include\   (the compiler's own headers: stdint.h, stddef.h and friends)
   llvm\LICENSE.TXT
   ```

   Only these are used. clang.exe is about 100 MB; `llvm-strip` does not help much, but `lld`, `clang-format`, `libclang` and the rest of the archive are not needed.
3. `find_cc` (`src/main.rs`) looks, in order, for `clang.exe` next to `m27aot.exe`, then `llvm\bin\clang.exe`, then `M27AOT_CC`, then `clang` and `clang-NN` on the PATH. It asks the chosen clang for `-print-resource-dir` and uses that folder's `include` as the only system header directory (`-nostdinc`), so the headers have to be where that clang expects them: `<clang dir>\..\lib\clang\<ver>` (the layout above does that for `llvm\bin\clang.exe`; a `clang.exe` placed directly next to `m27aot.exe` needs `lib\clang\<ver>` one folder above, so prefer the `llvm\` layout).
4. Check it with `m27aot.exe --portable --rt-objs <rt dir> <some arm64 Mach-O> -o out.x86`.

The target is `-target x86_64-apple-macos14.0`; clang's X86 backend writes the Mach-O object, so no macOS SDK is involved.
