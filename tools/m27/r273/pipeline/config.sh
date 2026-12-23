# Shared settings for the m27 (macOS 27.3 x86_64) pipeline. Sourced by every step; override any of these in the
# environment (or in $WORK/config.local.sh) before running.
P=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)           # this directory
M27T=$(cd "$P/../.." && pwd)                              # tools/m27
REPO=$(cd "$M27T/../.." && pwd)                           # repo root
: "${WORK:=$HOME/m27pipe}"                                  # host work dir (needs ~10 GB)
[ -f "$WORK/config.local.sh" ] && . "$WORK/config.local.sh"
: "${AOT_DIR:=$M27T/aot}"                                  # m27aot crate (in the repo, with the 27.3 runtime fixes)
: "${JOBS:=$(sysctl -n hw.perflevel0.physicalcpu 2>/dev/null || nproc 2>/dev/null || echo 4)}"
: "${M27_USER:=anathema}"                                   # login user created on the target
: "${TAHOE:=}"                                              # Tahoe 26.7.3 installer: .app, InstallAssistant.pkg or SharedSupport.dmg
: "${INSTALL:=host}"                                        # Linux: host = 81+82 (no macOS guest), guest = 60/80 (install helper or your own macOS VM)
if [ "$(uname -s)" = Linux ]; then
	: "${DEB:=local}"                                          # Linux: QEMU runs on this machine (no ssh, no toolbox VM)
	: "${DEBDIR:=$WORK/deb}"                                   # images for QEMU: inst.img, target.qcow2, stick
else
	: "${DEB:=debian-lan}"                                     # ssh host that runs QEMU/KVM
	: "${DEBDIR:=/mnt/MediaLibrary/m27pipe}"                   # its work dir (needs ~70 GB)
fi
: "${DEBM27:=\$HOME/m27}"                                   # its m27 dir (OVMF vars, install helper images)
: "${NAME:=pipe273}"                                        # name of the images made on the QEMU host
: "${KDK_DIR:=$WORK/kdk}"
. "$P/builds.conf"                                          # M27_BUILD (system) and M27_KDK_BUILD (kernel, kexts)
KDK273=$KDK_DIR/k_$M27_KDK_BUILD/kdk_files/System/Library
export WORK AOT_DIR JOBS M27_USER TAHOE DEB DEBDIR NAME KDK_DIR INSTALL
mkdir -p "$WORK"
log() { printf '[%s] %s\n' "$(date +%H:%M:%S)" "$*" >&2; }
die() { log "ERROR: $*"; exit 1; }
# Autologin is for TEST builds only. Default 0: the installed system stops at the login window and the account password
# (in $WORK/credentials/password) is typed there. M27_AUTOLOGIN=1 makes steps 50 and 80/81 build the autologin variant
# (autoLoginUser + /etc/kcpassword, no lock screen after an auto-login): VM test machines and the USB installer test stick.
: "${M27_AUTOLOGIN:=0}"
case $M27_AUTOLOGIN in 0|1) ;; *) die "M27_AUTOLOGIN=$M27_AUTOLOGIN (0 or 1)";; esac
export M27_AUTOLOGIN
# The build-time trust cache (tools/m27/kext/README.md): step 81 lists this build's m27aot outputs and Apple binaries,
# step 70 compiles the list into AnathemaAMFI. It RELAXES A SECURITY CHECK (those binaries pass `anchor apple`).
# The installs on Linux make one: INSTALL=host in step 81, INSTALL=guest in step 83 (DEB=local). Then m27aot also copies
# Apple's designated requirement into its signatures (M27AOT_KEEP_REQS), which our ad-hoc code satisfies only through
# that list.
: "${M27_TRUST_CACHE:=1}"
case $M27_TRUST_CACHE in 0|1) ;; *) die "M27_TRUST_CACHE=$M27_TRUST_CACHE (0 or 1)";; esac
if [ "$M27_TRUST_CACHE" = 1 ] && [ "$(uname -s)" = Linux ] && { [ "$INSTALL" = host ] || [ "$DEB" = local ]; }; then M27AOT_KEEP_REQS=1; else M27AOT_KEEP_REQS=0; fi
export M27_TRUST_CACHE M27AOT_KEEP_REQS
# stick_list_args [later]: the loader (anathema-xboot trustlist.rs) starts a kernel collection only with the volume's list
# in it, since the login window can hang without one. Step 70 asks here before it builds anything: prints the boot argument
# for a stick without a list on purpose, nothing for one with a list, and stops for one that lost it on the way.
# "later": step 83 can still put it in.
stick_list_args() {
	if [ "$M27_TRUST_CACHE" = 0 ]; then
		log "M27_TRUST_CACHE=0: this stick has no list of system programs. It starts all the same (anx_no_trust_list=1 in xargs.txt); a system that ran with a list before can hang at the login window"
		printf ' anx_no_trust_list=1'
	elif [ -s "$WORK/trustcache.bin" ]; then :
	elif [ "${1:-}" = later ] && [ "$INSTALL" = guest ] && [ "$DEB" = local ]; then
		log "no $WORK/trustcache.bin yet: the loader refuses this stick until step 83 has put the volume's list in"
	else
		die "no list of system programs for this stick ($WORK/trustcache.bin): the loader would refuse to start it. Step 81 (INSTALL=host) or step 83 (INSTALL=guest, DEB=local) makes one from the installed volume, both on Linux. M27_TRUST_CACHE=0 makes a stick without one on purpose"
	fi
}

# A missing line in aot_targets.txt can also mean that 27.3 already has an Intel slice.
bootlog_targets() {
	local extras rel
	[ "${M27_BOOTLOG:-0}" = 1 ] || return 0
	extras=$(python3 -IB "$P/bootlog_tools.py" "$1") || die "bootlog utility check failed"
	while IFS= read -r rel; do
		[ -n "$rel" ] || continue
		grep -Fxq "$rel" "$P/aot_targets.txt" || TARGETS+=("$rel")
	done <<< "$extras"
}

# Step 50 reuses the payload directory. Never carry a diagnostic daemon into an ordinary build.
stage_bootlog() {
	local dir=$1 bin=$WORK/prebuilt/anathema-bootlog
	rm -f "$dir/anathema-bootlog" "$dir/com.anathema.bootlog.plist"
	[ "${M27_BOOTLOG:-0}" = 1 ] || return 0
	# Check MH_MAGIC_64, CPU_TYPE_X86_64 and MH_EXECUTE independent of file(1)'s wording.
	[ -s "$bin" ] && python3 -I -c '
import struct, sys
with open(sys.argv[1], "rb") as f:
    magic, cpu, subtype, kind = struct.unpack("<4I", f.read(16))
sys.exit((magic, cpu, kind) != (0xfeedfacf, 0x01000007, 2))
' "$bin" ||
		die "M27_BOOTLOG=1 needs an Intel macOS executable at $bin"
	cp "$bin" "$dir/anathema-bootlog"
	cp "$P/guest/com.anathema.bootlog.plist" "$dir/"
}
# Step 70 can also run directly, without run.sh's preflight.
require_target_kdk() {
	local kernel=$KDK273/Kernels/kernel
	[ -f "$kernel" ] && [ -s "$kernel" ] || die "missing or empty kernel at $kernel (extract KDK $M27_KDK_BUILD)"
	[ -d "$KDK273/Extensions" ] || die "missing extensions directory at $KDK273/Extensions (extract KDK $M27_KDK_BUILD)"
}
# media_bin: path of anathema-media (ANATHEMA_MEDIA, else the repo build, else PATH; built with cargo when missing)
media_bin() {
	local b=${ANATHEMA_MEDIA:-$REPO/target/release/anathema-media}
	[ -x "$b" ] || b=$(command -v anathema-media || true)
	if [ -z "$b" ]; then
		command -v cargo >/dev/null || die "no anathema-media: set ANATHEMA_MEDIA or install cargo"
		log "building anathema-media"; ( cd "$REPO" && cargo build --release -q -p anathema-media ) >&2
		b=$(cd "$REPO" && cargo metadata --format-version 1 --no-deps | python3 -c "import json,sys; print(json.load(sys.stdin)['target_directory'])")/release/anathema-media
	fi
	[ -x "$b" ] || die "no anathema-media at $b"
	echo "$b"
}
