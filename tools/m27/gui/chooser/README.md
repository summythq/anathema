# The start menu

The EFI program on Anathema's boot partition where another system is in the PC. `src/lib.rs` has the rules (tested on
the host with `cargo test`), `src/menu.rs` the program.

Build it from this folder, with the paths of the build machine mapped away, so that two people with the same Rust
version get the same file and no home folder is named in it. (The first two flags keep the time of the build and the
linker's debug id out of it.)

```sh
RUSTFLAGS="-Clink-arg=/Brepro -Clink-arg=/DEBUG:NONE --remap-path-prefix=$(git rev-parse --show-toplevel)=/anathema --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo --remap-path-prefix=${RUSTUP_HOME:-$HOME/.rustup}=/rustup" \
    cargo build --release --locked --target x86_64-unknown-uefi
! grep -a -q -e /home/ -e /Users/ target/x86_64-unknown-uefi/release/anathema-start-menu.efi
```

`make-font.py` remakes `src/font.rs` (needs Pillow).
