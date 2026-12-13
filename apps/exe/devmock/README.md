Native (no-deps) dev mock of anathema-core for Windows click-through. The python mock in
apps/shared/mock needs a real python; this one does not. Build: rustc -O mock.rs -o
anathema-core-mock.exe, then set ANATHEMA_CORE to the built exe. Same events/exit codes as
the python mock for the ok / bad-hardware / no-disks paths.
