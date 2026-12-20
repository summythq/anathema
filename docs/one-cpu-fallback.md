# Starting with one CPU

Anathema starts every processor. `cpus=1` is no longer in the shipped boot arguments (the commpage CPU count and the
spinlock timeout under a hypervisor were fixed, and the earlier multi-CPU hang is gone).

If a machine stops early in the boot with several CPUs (for example an "IPI timeout" panic), start it with one CPU once:

1. On the EFI partition of the Anathema disk, open `\anathema\xargs.txt` and copy its single line.
2. Save that line, with `cpus=1` added, as `\anathema\xargs-try.txt` in the same folder.
3. Restart. The loader boots once with the trial file and renames it to `xargs-tried.txt`, so the start after that uses
   `xargs.txt` again (see `boot-report.md`).

To keep one CPU for good, add `cpus=1` to the line in `xargs.txt` itself. Please send the boot report of the failed
start to the Anathema team.
