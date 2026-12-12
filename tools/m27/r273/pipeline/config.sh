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
: "${KDK_DIR:=$WORK/kdk}"                                   # KDKs: $KDK_DIR/k_26C5056a and k_25G342 (kdk_files/...)
export WORK AOT_DIR JOBS M27_USER TAHOE DEB DEBDIR NAME KDK_DIR INSTALL
mkdir -p "$WORK"
log() { printf '[%s] %s\n' "$(date +%H:%M:%S)" "$*" >&2; }
die() { log "ERROR: $*"; exit 1; }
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
