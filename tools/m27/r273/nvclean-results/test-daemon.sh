#!/bin/sh
# Run under sh (including Git Bash). All disk and login operations are simulated.
set -eu
here=$(cd "$(dirname "$0")" && pwd -P)
sh -n "$here/anathema-nvclean.sh"
root=$(mktemp -d)
root=$(cd "$root" && pwd -P)
trap 'rm -rf "$root"' EXIT
mkdir -p "$root/USB EFI/anathema" "$root/db"
# Use the actual daemon with a temporary mount prefix and fixture db.
sed -e 's|^PATH=.*|:|' -e 's|^db=.*|db="$root/db"|' -e 's|/Volumes/|"$root"/|' \
    -e '/^main$/d' "$here/anathema-nvclean.sh" >"$root/daemon"
. "$root/daemon"
uuid=12345678-ABCD-4000-8000-000000000001
mount="$root/USB EFI"
results="$mount/anathema/nvclean-results"
calls=$root/calls
scenario=normal

logger() { echo "$*" >>"$calls"; }
pgrep() { return 0; }
sleep() { echo "sleep $1" >>"$calls"; }
stat() {
    if [ "$2" = %u ]; then
        if [ ! -e "$root/login" ]; then touch "$root/login"; echo 0; else echo 501; fi
    else echo 123; fi
}
sw_vers() { echo 'ProductVersion: 27.3'; }
diskutil() {
    case "$1" in
        list) echo list ;;
        info) echo "$3" ;;
        mount) echo "mount $3" >>"$calls"; touch "$root/mounted" ;;
        unmount) echo "unmount $2" >>"$calls"; rm "$root/mounted" ;;
        *) exit 1 ;;
    esac
}
plutil() {
    IFS= read -r target
    case "$2" in
        AllDisks) echo 3 ;;
        AllDisks.0) echo disk2 ;;
        AllDisks.1) echo disk2s1 ;;
        AllDisks.2) echo disk3s1 ;;
        DeviceIdentifier)
            if [ "$target" = "$mount" ]; then
                if [ "$scenario" = redirected ]; then echo disk2s1; else echo disk3s1; fi
            else echo "$target"; fi ;;
        DiskUUID)
            if [ "$scenario" = absent ] || { [ "$target" = disk2s1 ] && [ "$scenario" != duplicate ]; } ||
               { [ "$scenario" = swapped ] && [ -e "$root/mounted" ]; }; then
                echo DIFFERENT
            else echo "$uuid"; fi ;;
        BusProtocol) if [ "$scenario" = sata ]; then echo SATA; else echo USB; fi ;;
        Internal) if [ "$scenario" = internal ]; then echo true; else echo false; fi ;;
        Content) if [ "$scenario" = data ]; then echo Basic; else echo EFI; fi ;;
        FilesystemType) if [ "$scenario" = apfs ]; then echo apfs; else echo msdos; fi ;;
        MountPoint)
            if [ "$scenario" = incomplete ]; then return 1; fi
            if [ -e "$root/mounted" ]; then echo "$mount"; else echo ''; fi ;;
        *) return 1 ;;
    esac
}

for scenario in absent sata internal data apfs duplicate incomplete swapped redirected; do
    : >"$calls"
    rm -f "$root/mounted"
    if (main); then echo "unexpected success: $scenario"; exit 1; fi
    [ ! -e "$results" ]
    grep -q anathema-nvclean "$calls"
    case "$scenario" in
        swapped) ! grep -q '^unmount' "$calls" || exit 1 ;;
        redirected) grep -q '^unmount disk3s1' "$calls" ;;
        *) ! grep -Eq '^(un)?mount' "$calls" || exit 1 ;;
    esac
    echo "rejected $scenario"
done
scenario=normal
if [ "$(uname -s)" = Linux ]; then
    rm -f "$root/mounted"
    : >"$calls"
    mkdir "$root/other"
    ln -s "$root/other" "$results"
    if (main); then echo "followed results symlink"; exit 1; fi
    grep -q '^unmount disk3s1' "$calls"
    [ -z "$(ls -A "$root/other")" ]
    rm "$results"
    echo 'rejected results symlink and released owned mount'
fi
rm -f "$root/login" "$root/mounted"
: >"$calls"
(main)
grep -q '^sleep 5$' "$calls"
grep -q '^sleep 120$' "$calls"
grep -q '^mount disk3s1' "$calls"
grep -q '^unmount disk3s1' "$calls"
[ "$(grep -c missing "$results"/*/summary.txt)" = 3 ]
echo 'delayed capture without driver, owned mount released'

touch "$root/mounted"
: >"$calls"
for f in nvclean.history nvclean.state nvclean.prev.state; do echo "$f" >"$db/$f"; done
mkdir "$results/unrelated"
touch "$results/unrelated/keep"
for i in $(seq 1 21); do
    folder=$(printf '%s/202001%02dT010101Z' "$results" "$i")
    mkdir "$folder"
    touch "$folder/summary.txt"
done
date() { echo 20990101T120000Z; }
(main)
! grep -Eq '^(un)?mount' "$calls" || exit 1
[ -e "$results/unrelated/keep" ]
[ ! -e "$results/20200103T010101Z" ]
set -- "$results"/*T*Z
[ "$#" = 20 ]
for f in nvclean.history nvclean.state nvclean.prev.state; do cmp "$db/$f" "$results/$(date)/$f"; done
for f in uname.txt sw_vers.txt summary.txt; do [ -s "$results/$(date)/$f" ]; done
echo 'pre-mounted capture, all files, 20 snapshots retained'
