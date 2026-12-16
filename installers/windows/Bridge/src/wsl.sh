# Arguments are passed as separate wsl.exe --exec arguments. Only build consumes stdin.
set -euo pipefail
umask 077
export PATH=/usr/local/bin:/usr/bin:/bin
action=$1
token=$2
root="$HOME/.local/share/anathema/windows"
mkdir -p "$root"
cancel="$root/cancel-$token"
if [[ $action == cancel ]]; then
    : >"$cancel"
    exit 0
fi
if ! grep -qi 'microsoft.*WSL2' /proc/sys/kernel/osrelease; then
    echo 'Select a WSL 2 distribution as the default and try again.' >&2
    exit 1
fi
exec 8>"$root/run.lock"
busy=false
if ! flock -n 8; then
    if [[ $action == probe || $action == license ]]; then
        busy=true
    else
        echo 'Another Anathema build is still running in WSL.' >&2
        exit 1
    fi
fi
stage=$(mktemp -d "$root/stage.XXXXXXXX")
cleanup() {
    rm -f -- "$cancel"
    rm -rf -- "$stage"
}
trap cleanup EXIT
bundle=$(wslpath -u "$3")
windows=$(wslpath -u "$4")
expected=$5
value=$6
# The download cache stays on the WSL filesystem: whole write() calls are silently lost on drvfs (/mnt/c).
cache="$HOME/.cache/anathema"
if [[ $action == license ]]; then cache="$stage/terms-cache"; fi
out="$root/out"
mkdir -p "$cache" "$out" "$windows/out"
cp -- "$bundle" "$stage/bundle.tar.gz"
if [[ $(sha256sum "$stage/bundle.tar.gz" | cut -d' ' -f1) != "$expected" ]]; then
    echo 'The bundled core failed its SHA-256 check. Reinstall Anathema.' >&2
    exit 1
fi
tar --no-same-owner -xzf "$stage/bundle.tar.gz" -C "$stage"
home="$stage/anathema-beta1"
core="$home/anathema-core"
assets="$home/assets"
if ! "$core" check >"$stage/host-check" 2>"$stage/core-error"; then
    echo 'The core cannot run in the default WSL 2 distribution. Check its glibc version.' >&2
    tail -c 512 "$stage/core-error" >&2
    exit 1
fi
(
    cd "$assets/rt"
    grep -qx 'built macos-sdk' rt.manifest
    grep -qx 'format 1' rt.manifest
    # The same six files crates/anathema-core/src/rt.rs FILES verifies, each listed exactly once.
    [[ $(grep -c '^sha256 ' rt.manifest) == 6 ]]
    for f in aot_rt.c.o aot_abi.c.o aot_eh.c.o aot_x86.s.o aot_cxx.cpp.o rt.stamp; do
        [[ $(grep -cE "^sha256 [0-9a-f]{64} ${f//./\\.}\$" rt.manifest) == 1 ]]
    done
    awk '$1=="sha256"{print $2"  "$3}' rt.manifest | sha256sum -c --status -
) || { echo 'The Mac runtime manifest or a checksum is invalid.' >&2; exit 1; }

# Portable m27aot reads its header from --rt-objs. The runtime manifest
# does not list that header, so check it separately before the download.
if [[ $(sha256sum "$assets/rt/aot.h" | cut -d' ' -f1) != 51f752f8144507c6f51831e99b1ed03dc1a74874403575a74efa94ef13c2c4b9 ]]; then
    echo 'The compiler header does not match m27aot. Reinstall Anathema.' >&2
    exit 1
fi
unset CPATH C_INCLUDE_PATH CPLUS_INCLUDE_PATH

if [[ $action == probe || $action == build ]]; then
    version=0
    for tool in clang clang-21 clang-20 clang-19 clang-18 clang-17; do
        if command -v "$tool" >/dev/null; then
            number=$("$tool" -dumpversion)
            if [[ ${number%%.*} =~ ^[0-9]+$ ]] && (( ${number%%.*} >= 17 )); then
                version=${number%%.*}
                export M27AOT_CC="$tool"
                break
            fi
        fi
    done
    if (( version >= 17 )); then
        inc=$("$M27AOT_CC" -print-resource-dir)/include
        printf '#include "aot.h"\n' | "$M27AOT_CC" -target x86_64-apple-macos14.0 -mcx16 -nostdinc -isystem "$inc" -I"$assets/rt" -fsyntax-only -x c - || {
            echo 'Clang could not include the Anathema runtime header.' >&2
            exit 1
        }
    fi
    free=$(df -B1 --output=avail "$out" | tail -1 | tr -d ' ')
    # Blocks the distribution already uses. Windows compares this with the size of its virtual disk:
    # space freed inside Linux is reused by the virtual disk without growing it on the host drive.
    used=$(df -B1 --output=used "$out" | tail -1 | tr -d ' ')
    cached=0
    if [[ -s $cache/InstallAssistant.sha256 && -f $cache/InstallAssistant.pkg ]]; then
        cached=$(stat -c %s "$cache/InstallAssistant.pkg")
    fi
    resume=false
    if [[ -s $out/.done/esp && -s $out/apfs.img && -s $out/esp/anathema/xargs.txt ]]; then resume=true; fi
    if [[ $action == probe ]]; then
        printf '{"event":"probe","free":%s,"used":%s,"clang":%s,"cached":%s,"resume":%s,"busy":%s}\n' "$free" "$used" "$version" "$cached" "$resume" "$busy"
        printf '{"event":"done"}\n'
        exit 0
    fi
    (( version >= 17 )) || { echo 'Install clang 17 or later in the WSL distribution.' >&2; exit 1; }
    if [[ $resume != true ]] && (( free < 42949672960 )); then
        echo 'The Linux build directory needs at least 40 GiB free.' >&2; exit 1
    fi
fi

# A WSL client process is not the parent of the Linux toolchain on Windows.
# Give the command its own process group. Only this instance may signal it.
exec 7<&0
phase() {
    [[ ! -e $cancel ]] || return 130
    setsid "$@" <&7 7<&- 8>&- &
    local pid=$!
    while kill -0 "$pid" 2>/dev/null; do
        if [[ -e $cancel ]]; then
            kill -TERM -- "-$pid" 2>/dev/null || true
            for _ in {1..10}; do
                kill -0 -- "-$pid" 2>/dev/null || break
                sleep .1
            done
            kill -KILL -- "-$pid" 2>/dev/null || true
            wait "$pid" || true
            return 130
        fi
        sleep .25
    done
    wait "$pid"
}

case "$action" in
    license)
        phase "$core" fetch --cache "$cache"
        ;;
    fetch)
        # The user approved the displayed text only. Recheck it before the full download.
        rc=0
        phase "$core" fetch --cache "$cache" >"$stage/terms" || rc=$?
        [[ $rc == 3 ]] || { cat "$stage/terms"; exit 1; }
        grep -Fq "\"sha256\":\"$value\"" "$stage/terms" || {
            echo 'Apple’s terms changed. Go back and review them again.' >&2; exit 1;
        }
        phase "$core" fetch --accept-license --cache "$cache"
        grep -Fxq "sha256 $value" "$cache/license-accepted.txt" || {
            echo 'The license changed during the download. Review it again before building.' >&2; exit 1;
        }
        ;;
    build)
        [[ -s "$cache/license-accepted.txt" && -s "$cache/InstallAssistant.sha256" ]] || {
            echo 'Use the License and Download steps first.' >&2; exit 1;
        }
        printf '{"event":"step","id":"source","title":"Checking the cached installer"}\n'
        phase sha256sum "$cache/InstallAssistant.pkg" >"$stage/package"
        [[ $(cut -d' ' -f1 "$stage/package") == "$(cat "$cache/InstallAssistant.sha256")" ]] || {
            echo 'The cached installer failed its checksum.' >&2; exit 1;
        }
        phase "$core" build --cache "$cache" --out "$out" --assets "$assets" --user "$value" --password-stdin
        image="image:$windows/out/stick-$token.partial"
        [[ ! -e ${image#image:} && ! -L ${image#image:} ]] || exit 1
        phase "$core" write-stick --disk "$image" --confirm "$image" --out "$out"
        ;;
    *) exit 2 ;;
esac
