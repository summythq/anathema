#!/bin/bash
# Step 45: Anathema.app, the companion app every install ships (docs/companion-app.md), as a root overlay tar.
#   input : COMPANION_APP, the arm64 bundle apps/companion/make-app.sh builds (Contents/MacOS/Anathema plus the
#           anathema-update-helper it embeds). Default $WORK/companion/Anathema.app. Our own code, no Apple binaries.
#   output: $DEBDIR/$NAME.companion.tar with root owners and modes:
#             Applications/Anathema.app            its programs translated by m27aot (x86_64), signed ad hoc
#             Library/Anathema/anathema-update-helper   the copy of the helper launchd runs (root:wheel 0755), outside
#                                                  the admin writable /Applications; app updates replace it
#             Library/Anathema/app-version         the app's version, root only: what app updates compare against
#             Library/Anathema/install.json        what this image is (the dashboard reads it, the updater rewrites it)
#             Library/Anathema/Updates/requests/   the updater's launchd spool, writable by admins (root:admin 1770, sticky)
#             Library/Logs/Anathema/
#             System/Library/LaunchDaemons/net.summyt.anathema.updater.plist   the root update helper's launch daemon
#             Library/LaunchAgents/net.summyt.anathema.update-check.plist   the daily look for updates, as the user (the app
#                                                  writes the same job for users of older installations: DailyCheck.swift)
#   81-install-host.sh unpacks it after the overlay and signed tars. Without COMPANION_APP the step only warns, so a
#   build without a Mac-built app still works (no companion in that image).
# Version facts: SYSTEM_VERSION (anathema-rootapply's, its only place) names the whole system and is what system-update-vX.Y.Z releases compare to;
# the loader version is anathema-xboot's crate version; the kernel is the source tree's SystemVersion.plist.
set -euo pipefail
. "$(dirname "$0")/config.sh"
: "${COMPANION_APP:=$WORK/companion/Anathema.app}"
: "${SRC_ROOT:=$WORK/root27}"
: "${AOT_RT_OBJS:=$WORK/prebuilt/rt}"
SYSTEM_VERSION=$(sed -n 's/^pub const SYSTEM_VERSION: &str = "\(.*\)";$/\1/p' "$(dirname "$0")/../../../../crates/anathema-rootapply/src/lib.rs")
[ -n "$SYSTEM_VERSION" ] || die "no SYSTEM_VERSION in crates/anathema-rootapply/src/lib.rs"
OUT=$DEBDIR/$NAME.companion.tar
if [ ! -x "$COMPANION_APP/Contents/MacOS/Anathema" ]; then
	log "WARNING: no companion app at $COMPANION_APP (build it with apps/companion/make-app.sh); this image ships without it"
	rm -f "$OUT"; exit 0
fi
for exe in anathema-update-helper anathema-driver anathema-flash; do
	[ -x "$COMPANION_APP/Contents/MacOS/$exe" ] || die "$COMPANION_APP has no $exe (make-app.sh without --no-helper)"
done
AOT=${M27AOT:-$WORK/aot-target/release/m27aot}
[ -x "$AOT" ] || die "no m27aot at $AOT (run 40-aot-portable.sh first or set M27AOT)"
O=$WORK/companion-aot; rm -rf "$O"; mkdir -p "$O"
cp -R "$COMPANION_APP" "$O/Anathema.app"
rm -rf "$O/Anathema.app/Contents/_CodeSignature"
for exe in Anathema anathema-update-helper anathema-driver anathema-flash; do
	src=$COMPANION_APP/Contents/MacOS/$exe
	[ "$("$AOT" --arch "$src")" = arm64 ] || die "$src is not thin arm64"
	"$AOT" --dump-ents "$src" > "$O/$exe.ents" 2>/dev/null || true
	E=(); [ -s "$O/$exe.ents" ] && E=(--entitlements "$O/$exe.ents")
	log "aot $exe"
	"$AOT" "$src" -o "$O/$exe.x86" --work "$O/$exe.work" --jobs "$JOBS" --portable --rt-objs "$AOT_RT_OBJS" ${E[@]+"${E[@]}"} > "$O/$exe.log" 2>&1 \
		|| { tail -20 "$O/$exe.log"; die "m27aot failed for $exe (log $O/$exe.log)"; }
	[ "$("$AOT" --arch "$O/$exe.x86")" = x86_64 ] || die "$exe.x86 is not thin x86_64"
	rm -rf "$O/$exe.work"
done
# weaken what the x86 dyld cache lacks, like 40 does for Apple's binaries
mkdir -p "$O/ic"; cp "$O/Anathema.x86" "$O/anathema-update-helper.x86" "$O/anathema-driver.x86" "$O/anathema-flash.x86" "$O/ic/"
printf 'Applications/Anathema.app/Contents/MacOS/Anathema\tAnathema.x86\nApplications/Anathema.app/Contents/MacOS/anathema-update-helper\tanathema-update-helper.x86\nApplications/Anathema.app/Contents/MacOS/anathema-driver\tanathema-driver.x86\nApplications/Anathema.app/Contents/MacOS/anathema-flash\tanathema-flash.x86\n' > "$O/ic/list.tsv"
SRC_ROOT=$SRC_ROOT M27AOT=$AOT PATH="$P/portable/bin:$PATH" python3 "$M27T/importcheck.py" aot "$O/ic" > "$O/importcheck.log" 2> "$O/importcheck.err" \
	|| { cat "$O/importcheck.err" >&2; die "importcheck failed"; }
for exe in Anathema anathema-update-helper anathema-driver anathema-flash; do cp "$O/ic/$exe.x86" "$O/Anathema.app/Contents/MacOS/$exe"; done
# sealed last: the seal names the translated programs. SEAL_APP: a built seal_app, for hosts without cargo
if [ -z "${SEAL_APP:-}" ]; then
	command -v cargo > /dev/null || die "set SEAL_APP to a built seal_app (crates/anathema-translate/examples), or install cargo"
	( cd "$REPO" && CARGO_TARGET_DIR=$WORK/aot-target cargo build --release -q -p anathema-translate --example seal_app )
	SEAL_APP=$WORK/aot-target/release/examples/seal_app
fi
"$SEAL_APP" "$O/Anathema.app" || die "can't seal Anathema.app"
# the driver manager's launch daemon has one place, the installer's
DRIVER_PLIST=$O/driver.plist
sed -n '/^const DRIVER_PLIST/,/^"#;/p' "$REPO/crates/anathema-rootapply/src/lib.rs" | sed -e '1s/^.*r#"//' -e '$d' > "$DRIVER_PLIST"
grep -q '^</plist>$' "$DRIVER_PLIST" || die "no DRIVER_PLIST in crates/anathema-rootapply/src/lib.rs"
KERNEL=$(python3 - "$SRC_ROOT/System/Library/CoreServices/SystemVersion.plist" <<'EOF'
import plistlib, sys
try:
    d = plistlib.load(open(sys.argv[1], 'rb')); print(f"{d['ProductVersion']} ({d['ProductBuildVersion']})")
except Exception:
    print("27.3")
EOF
)
LOADER=$(sed -n 's/^version = "\(.*\)"/\1/p' "$REPO/crates/anathema-xboot/Cargo.toml" | head -1)
BUILD=$(git -C "$REPO" rev-parse --short HEAD 2>/dev/null || echo unknown)
log "companion.tar: system $SYSTEM_VERSION, loader $LOADER, kernel $KERNEL, build $BUILD"
python3 - "$O/Anathema.app" "$OUT" "$SYSTEM_VERSION" "$LOADER" "$KERNEL" "$BUILD" "$DRIVER_PLIST" <<'EOF'
import io, json, os, plistlib, stat, sys, tarfile, time
app, out, system, loader, kernel, build, driver_plist = sys.argv[1:]
now = int(time.time())
tf = tarfile.open(out, 'w', format=tarfile.PAX_FORMAT)
def entry(rel, kind, mode, uid=0, gid=0, data=None):
    ti = tarfile.TarInfo(rel); ti.type = kind; ti.mode = mode; ti.uid = uid; ti.gid = gid; ti.mtime = now
    if data is not None: ti.size = len(data)
    tf.addfile(ti, io.BytesIO(data) if data is not None else None)
for d in ('Applications', 'Library', 'Library/Anathema', 'Library/Anathema/Updates', 'Library/Logs', 'Library/Logs/Anathema'):
    # Applications is root:admin 0775 on a Mac; the rest root:wheel 0755
    entry(d, tarfile.DIRTYPE, 0o775 if d == 'Applications' else 0o755, gid=80 if d == 'Applications' else 0)
# the spool: admins drop requests here, launchd starts the root helper; it trusts only what it verifies itself
entry('Library/Anathema/Updates/requests', tarfile.DIRTYPE, 0o1770, gid=80)
info = {"format": 1, "system": system, "build": build, "built": time.strftime('%Y-%m-%d', time.gmtime(now)),
        "components": {"loader": loader, "kexts": system, "kernel": kernel}, "previous": None, "updated": None}
# The root helper is preinstalled as a plain launch daemon: SMAppService needs a valid code signature and our translated
# app has none (register() fails with -67056), and the image is trusted to ship its own daemon. The app sees this file
# and skips registering. launchd starts the helper whenever a request lands in the spool, and once at boot.
daemon = """<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>net.summyt.anathema.updater</string>
  <key>ProgramArguments</key>
  <array><string>/Library/Anathema/anathema-update-helper</string></array>
  <key>QueueDirectories</key>
  <array><string>/Library/Anathema/Updates/requests</string></array>
  <key>RunAtLoad</key><true/>
  <key>StandardErrorPath</key><string>/Library/Logs/Anathema/updater.err</string>
  <key>StandardOutPath</key><string>/Library/Logs/Anathema/updater.log</string>
</dict>
</plist>
"""
entry('System/Library/LaunchDaemons', tarfile.DIRTYPE, 0o755)
entry('System/Library/LaunchDaemons/net.summyt.anathema.updater.plist', tarfile.REGTYPE, 0o644, data=daemon.encode())
agent = plistlib.dumps({"Label": "net.summyt.anathema.update-check",
                        "ProgramArguments": ["/Applications/Anathema.app/Contents/MacOS/Anathema", "--check-updates"],
                        "AssociatedBundleIdentifiers": ["net.summyt.anathema"], "RunAtLoad": True, "StartInterval": 7200,
                        "ProcessType": "Background", "LimitLoadToSessionType": "Aqua"})
entry('Library/LaunchAgents', tarfile.DIRTYPE, 0o755)
entry('Library/LaunchAgents/net.summyt.anathema.update-check.plist', tarfile.REGTYPE, 0o644, data=agent)
entry('Library/Anathema/install.json', tarfile.REGTYPE, 0o644, data=(json.dumps(info, indent=2) + '\n').encode())
# the helper trusts this over the Info.plist in /Applications, which admins can edit
with open(os.path.join(app, 'Contents/Info.plist'), 'rb') as f:
    version = plistlib.load(f)['CFBundleShortVersionString']
entry('Library/Anathema/app-version', tarfile.REGTYPE, 0o600, data=(version + '\n').encode())
# root runs this copy, never the one in /Applications
entry('Library/Anathema/anathema-update-helper', tarfile.REGTYPE, 0o755,
      data=open(os.path.join(app, 'Contents/MacOS/anathema-update-helper'), 'rb').read())
entry('Library/Anathema/anathema-driver', tarfile.REGTYPE, 0o755, data=open(os.path.join(app, 'Contents/MacOS/anathema-driver'), 'rb').read())
entry('System/Library/LaunchDaemons/net.summyt.anathema.driver.plist', tarfile.REGTYPE, 0o644, data=open(driver_plist, 'rb').read())
for d in ('usr/local', 'usr/local/bin'):
    entry(d, tarfile.DIRTYPE, 0o755)
ti = tarfile.TarInfo('usr/local/bin/anathema-driver'); ti.type = tarfile.SYMTYPE; ti.linkname = '/Library/Anathema/anathema-driver'; ti.mtime = now
tf.addfile(ti)
for base, dirs, files in os.walk(app):
    dirs.sort()
    rel = 'Applications/Anathema.app' + base[len(app):]
    entry(rel, tarfile.DIRTYPE, 0o755)
    for f in sorted(files):
        p = os.path.join(base, f)
        if os.path.islink(p):
            ti = tarfile.TarInfo(f'{rel}/{f}'); ti.type = tarfile.SYMTYPE; ti.linkname = os.readlink(p); ti.mtime = now
            tf.addfile(ti); continue
        mode = 0o755 if os.stat(p).st_mode & stat.S_IXUSR else 0o644
        entry(f'{rel}/{f}', tarfile.REGTYPE, mode, data=open(p, 'rb').read())
tf.close()
EOF
log "done: $OUT ($(du -h "$OUT" | cut -f1))"
