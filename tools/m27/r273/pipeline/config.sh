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
: "${DEB:=debian-lan}"                                      # ssh host that runs QEMU/KVM
: "${DEBDIR:=/mnt/MediaLibrary/m27pipe}"                    # its work dir (needs ~70 GB)
: "${DEBM27:=\$HOME/m27}"                                   # its m27 dir (OVMF vars, install helper images)
: "${NAME:=pipe273}"                                        # name of the images made on the QEMU host
: "${KDK_DIR:=$WORK/kdk}"                                   # KDKs: $KDK_DIR/k_26C5056a and k_25G342 (kdk_files/...)
export WORK AOT_DIR JOBS M27_USER TAHOE DEB DEBDIR NAME KDK_DIR
mkdir -p "$WORK"
log() { printf '[%s] %s\n' "$(date +%H:%M:%S)" "$*" >&2; }
die() { log "ERROR: $*"; exit 1; }
