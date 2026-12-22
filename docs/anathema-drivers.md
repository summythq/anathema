# anathema-drivers

The installer can look at the PC's parts, match them against a signed list of our own kexts and link the ones the person
ticks into the installed system. A bad driver can stop macOS from starting, so every such install keeps a kernel
collection without them and goes back to it by itself.

## The way back

An install with added drivers has, under `anathema/` on the boot partition:

| File | What it is |
|---|---|
| `xkc.bin` | the kernel collection with the added drivers; a trailer after it names them and their boot arguments |
| `xkc-plain.bin` | the collection exactly as an install without them would have it |
| `drivers-state` | `trying`, `confirmed` or `backed-out`, the count of starts, and the driver ids |

The loader (`crates/anathema-xboot/src/drivers.rs`) only chooses which file to start. It never renames or copies one.

- **trying**: it writes the count, then starts the drivers. After three starts that nobody confirmed, the fourth takes
  `xkc-plain.bin` and marks the record `backed-out`. A panic, a hang ended with the power button and a reset during early
  start all count, because the count is on disk before the kernel runs. If it cannot be written, the plain collection
  starts.
- **confirmed**: the drivers start, and the loader writes nothing more.
- **backed-out**: the plain collection, from then on. The ids stay in the record.
- A record that is missing or cannot be read: the plain collection.
- No `xkc-plain.bin`: there is nothing to go back to, so `xkc.bin` starts and the loader says so.

The record is marked `confirmed` by the update helper (`crates/anathema-update/src/extra.rs`), which every install has as
a LaunchDaemon; the companion app does not have to be opened. A system update is confirmed as soon as the helper runs.
That is too early for a driver, so added drivers also need all of these:

- the running kernel has `anxdrivers=1`, which the loader adds only when it started the drivers
- somebody stays logged in at the console for 120 seconds

So three short starts that never reach a two-minute login also back the drivers out. That errs on the safe side. A panic
that only happens after the confirmation is not covered; use one of the manual ways then.

### By hand

- Put a file named `no-extra-drivers` (no extension) into the `anathema` folder of the boot partition.
- Or press N when the loader prints `press N now to start without the added drivers` (it waits about a second).

Neither changes the record, and neither can confirm anything. The loader prints one line saying which collection it
starts and why; the line is also in `boot.log` and in the loader's hardware report. `anathema-core report --esp DIR`
includes the record, so a report shows which drivers were on and whether they were backed out.

### System updates

A system update writes its own `xkc.bin`, which has no trailer: the loader starts it as it is, and the added drivers are
not part of the new system. The update helper logs that to `updater.log` when the update is confirmed and adds
`dropped=<version>` to `drivers-state`, which a report includes. `xkc-plain.bin`, `drivers-state` and `no-extra-drivers` cannot be targets of an update
(`manifest.rs`, `esp_path`). If the update is undone, the old `xkc.bin` returns and the record still decides, so drivers
that were backed out stay out. Bringing added drivers back after an update is not built yet: that is for later.

## Commands

JSON lines, like the rest of `anathema-core`.

```
anathema-core drivers list [--catalog URL|FOLDER] [--cache DIR] [--hardware ROOT]
anathema-core drivers fetch --select ID,ID --cache DIR [--catalog URL|FOLDER]
anathema-core build ... --installed --drivers ID,ID --cache DIR
```

`list` verifies the signature, then reads PCI, USB and ACPI ids and the CPU vendor and flags from `/sys` and
`/proc/cpuinfo`. It reads no serial numbers and sends nothing anywhere. One event per part:

```
{"event":"driver","id":"net.summyt.anathema.rge","name":"…","device":"… [10ec:8125]","state":"add","tested":"vm","bytes":188928,"description":"…"}
{"event":"drivers","count":N}
```

`state` is `add`, `included` (every install has it; `id` and `tested` are null) or `none` (we have no driver). `--hardware`
reads a saved tree with `sys/`, `proc/cpuinfo` and optionally `usr/share/hwdata/pci.ids` instead of `/`.

`fetch` downloads the chosen drivers and everything they need. It checks the signature, sizes and hashes, what the tars
hold, the needs, conflicts and boot arguments, and that the kexts are x86_64 and were not checked against another macOS
build. All of that fails here, before the installer touches a drive. It ends with
`{"event":"drivers-fetched","ids":[…],"drivers":[{"id":…,"name":…,"tested":"pc"|"vm"}]}`, both lists with the added
needs in them, so a screen can name a driver that no part of the PC led to. Without `--catalog` it uses the one `list` used.

`build --drivers` takes kexts only from that cache and checks them all again. By then the drive has been erased, so a
driver never stops the install. A driver with a missing symbol or library is left out with whatever needs it, or all of
them when the fault cannot be pinned on one. Anything else that rules the drivers out (the cache changed, a loader or
helper that cannot undo them) leaves all of them out. The install is then what it would be without `--drivers`, with a
log line and `{"event":"drivers-skipped","ids":[…],"reason":"…"}`. Without `--drivers` the output is what it was before.

Error codes: `drivers-network`, `drivers-signature`, `drivers`.

Without `--catalog` the list comes from the newest `drivers-vX.Y.Z` release on GitHub. The release tagged `revoked` must
then exist, and a version it withdraws is refused.

## Adding a driver to the list

1. The kext is in `tools/m27/kext/<Name>/` with a `build.sh`, needs no firmware downloaded onto the PC, and links with no
   missing symbols (`the_real_collections` below).
2. Add it to `tools/release/drivers.json`:

| Key | Meaning |
|---|---|
| `kext` | folder name, without `.kext` |
| `title`, `description` | what the person sees |
| `tested` | `pc` only when the code on main has run on a real card or machine that is written down; otherwise `vm` |
| `match` | only if the Info.plist's PCI and USB ids are not enough (ACPI ids, CPU, subsystem) |
| `pci_class` | class prefixes such as `"0280"`, one more way to match PCI |
| `needs`, `conflicts` | bundle ids. `needs` are added by themselves. A `com.apple.` conflict is left in the collection without code or personalities |
| `boot_args` | only those in `BOOT_ARGS_ALLOWED` (`crates/anathema-core/src/drivers.rs`) and `drivers-update.sh` |
| `id` | defaults to the kext's bundle id |

All the new manifest keys are optional. Older readers ignore them. `drivers-release.sh --kdk` also writes `kdk`, the build
it linked against, and `fetch` refuses a driver that names another one.

## Making a release

```
tools/release/drivers-release.sh --kdk CACHE [--kexts DIR] [--notes FILE] <version> <out-dir> <key.pem>
```

`--kdk` is a `build --cache` folder with the unpacked KDK. Every driver is then linked against it, alone and together, and
one that does not link stops the release with nothing written. Without `--kdk` the script says loudly that the release is
NOT LINK CHECKED.

It builds (or takes from `--kexts`) every kext in `drivers.json`, packs them and signs the manifest. It uploads nothing.
AnathemaRGE's build downloads Realtek's microcode, which ends up inside the kext with its licence. Upload everything in
`<out-dir>` to a release tagged `drivers-v<version>`. To withdraw one, see `tools/release/revoke.sh`.

The check is this test, which can also be run by hand, with a release signed by a throwaway key:

```
ANATHEMA_KC_CACHE=<cache with the KDK> ANATHEMA_KC_ASSETS=<built kexts> ANATHEMA_KC_DRIVERS=<release folder> \
ANATHEMA_KC_KEY=<raw public key, base64> ANATHEMA_KC_OUT=<folder> \
cargo test --release -p anathema-core --lib the_real_collections -- --ignored --nocapture
```

Replacing Apple's driver: AnathemaRGE leaves `AppleEthernetRL` without code. The RTL8125CP has the same PCI ids as the
others (only a register tells it apart), AnathemaRGE does not drive it, and so a PC with that chip has no wired network
while the driver is added. Its description says to leave it off when the port already works.

## Not proven yet

Nothing here has started a real or virtual machine. Still to show: the loader's fallback on firmware (a panic, a forced
power-off, a read-only partition), the helper finding the boot partition and confirming after a login on an installed
system, and each driver on its hardware.
