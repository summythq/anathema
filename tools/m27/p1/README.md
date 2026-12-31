# ThinkPad P1 Gen 7 platform checks

These checks target a Core Ultra 7 165H, 3840 × 2400 internal display,
macOS 27.3 (26C62) and KDK 26C60. The controller IDs, processor counts,
firmware tables and patch counts are machine-specific. The P1 exposes
low-power S0 idle. Its running ACPI namespace did not expose S3.

## Build and test

Use the driver revision in the gitlink. A source archive of the parent
alone omits the driver code.

```sh
git submodule update --init
git ls-tree HEAD tools/m27/kext
git -C tools/m27/kext rev-parse HEAD
cargo test --locked
python3 -B -m unittest discover -s tools/m27/p1
tools/build-loader.sh --locked
```

Run `CC=clang bash tools/ci/kext-host-tests.sh` on x86-64 Linux with
Clang, sanitizers and the Python cryptography package. For driver build
comparisons set `LC_ALL=C` so object order is stable. Record the SDK,
compiler versions, build host, active bundle hashes and boot arguments.
Rust 1.99.1 produced identical EFI bytes across two Mac build directories.
A Fedora build of the same loader sources previously differed. Keep the
tested EFI hash with the boot record.

Follow the [portable pipeline](../r273/pipeline/README-portable.md).
Use a source build for step 70. On Linux this requires `M27_KEXT_LINUX=1`
and kernel headers. Select the following options as needed.

| Option | What to check |
| --- | --- |
| `M27_CPUS=0 M27_HWP=1` | Leave out the single-CPU limit and set `anxhwp=2`. With the `xnosmt` marker, require 16 online CPUs and 16 request readbacks. This does not measure clock speed. |
| `M27_NET=1 M27_NET_URE_DRIVER=1` | Include the vendor-mode RTL8153 driver. Verify which service owns the interface. The separate `M27_NET_URE=1` option adds Apple CDC drivers. |
| `M27_FBMEM=1` | On this panel and PCI identity, expect `AnathemaFBMem bytes` to be 36864000. This describes boot console memory only. |
| `M27_NODGPUFB=1` | Restrict IONDRVSupport matching to VGA on muxless systems. Separately, `lynx_nodgpu=1` filters the inactive discrete PCI device only with matching hardware and an active Intel display. |
| `M27_LAPTOP=0 M27_LID=observe` | Probe EC and lid without sending clamshell events. Optional `M27_LPS0_METRICS=1` adds firmware constraints and the LPIT counter. |

Keep a working EFI, collection, matching helper binaries, arguments and
markers together. Verify independent recovery before testing changes to
the only wired interface. Change one feature at a time and restore the
working pair if the display, input, network or recovery path fails.
The accelerated desktop used in earlier development boots relied on
external drivers. One older framebuffer panicked during early boot after
the loader got faster. Do not infer compatibility from a previous pairing.

## Check the collection and hardware

Compare Python and Rust linker output on the same inputs. Keep the XML
plist within 516096 bytes. Check the matching 26C60 collection and helper
locally before booting. This test mutates only in-memory copies.

```sh
P1_XKC=stick/xkc.bin P1_XCP3=stick/xcp3.bin \
  cargo test -p anathema-xboot --test p1_collection -- --ignored
```

Keep the raw evidence private. Save a fresh ESP `boot.log` for each boot.
Start with `xlidopen` present as the forced-open control. Record the marker
independently. Its absence from a log alone cannot establish an unmasked lid.

```sh
sysctl -n hw.ncpu
ioreg -r -c AnathemaHWP -l -w0 > hwp.txt
{
  ioreg -r -c AnathemaLid -l -w0 | grep '"AnathemaLid '
  ioreg -r -c AnathemaEC -l -w0 | grep '"AnathemaEC read"'
} > lid.txt
{
  printf 'boot %s\n' "$(sysctl -n kern.bootsessionuuid)"
  ioreg -r -c AnathemaURE -l -w0
} > ure.txt
python3 tools/m27/p1/verify.py boot.log --power hwp.txt --lid lid.txt --ure ure.txt
```

After independently verifying the lid is open, preserve the marker for
rollback and remove it for a separate boot. Recollect the files above and
add `--lid-mode observe`. For a physical cycle, also use `--reopen` with
the second snapshot. Select `M27_LID=policy` and `--lid-mode policy` only
after verifying real events. Do not remove system sleep guards. A display
power change, wake descriptor or lid transition alone cannot prove suspend.

Verify 14 split writes and 17 split reads, both xHCI controllers with eight
MSI vectors each and 22 converted MADT entries before SMT filtering.
Exercise USB keyboard and mouse input. Check wired speed and bidirectional
transfers with matching hashes. Record the parent controller of each
device. On the test P1 the adapter and keyboard both used 00:14.0.
A device on 00:0d.0 is still needed to exercise that controller separately.

## Hardware run on 2026-12-31

The parent code at `51cf9625` and driver revision `94affe67` produced the
boot files for this run. Both collection linkers agreed on all 106 kexts
and the 417,322-byte plist. We used the Mac-built EFI and the following
step 70 options after the earlier lid tests.

```sh
export LC_ALL=C M27_NET=1 M27_NET_URE_DRIVER=1 M27_CPUS=0 M27_HWP=1
export M27_FBMEM=1 M27_NODGPUFB=1 M27_LID=policy M27_LPS0_METRICS=1
```

| File | SHA-256 |
| --- | --- |
| BOOTX64.EFI | `b43e3d917c2f229849f315be3134cb7d8e4e6e49f901140b673f93714c9a2db5` |
| xkc.bin | `f9fb4adc8dd284a635e5ee61ac0e6cda0d8017689ecfc36719fdb87739e8410d` |
| xcp3.bin | `dd70fed4a69d2612fc7279a058ac4b873037029624afd89c1289ed8236553a04` |

We used the existing ESP, system volume and its trust cache. The collection
hash depends on those inputs. The [test image exceptions](../../../PROGRESS.md#2026-12-31)
still apply. No XeGfx kext loaded. An existing helper mapped a private
Vulkan library. This run establishes boot framebuffer output only.

The loader checks above passed. The lid reported open and the driver read
46 firmware targets. The test did not exercise lid movement or system sleep.
The optional USB power trace was off. IONDRVFramebuffer drove the desktop
at 3840 × 2400. The console size was 36,864,000 bytes. The KVM mouse moved
and clicked. A KVM Shift tap changed the modifier flags and reset the HID
idle timer. RTL8153 negotiated 1000baseT full duplex. All 200 pings
returned and a 300 MiB file matched its SHA-256 in both directions.
