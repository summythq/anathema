#!/bin/sh
# Run once at system launch. Install.ps1 pins the SanDisk EFI partition GUID.
PATH=/usr/bin:/bin:/usr/sbin:/sbin
LC_ALL=C
export PATH LC_ALL
umask 077
uuid='@PARTITION_GUID@'
db=/private/var/db
owned=

log() { logger -t anathema-nvclean "anathema-nvclean: $*" || echo "$*" >&2; }
fail() { log "$*"; exit 1; }
field() { printf '%s\n' "$1" | plutil -extract "$2" raw -o - - 2>/dev/null; }

# Only partition 1 is provisioned by Windows. Never mount a candidate to identify it.
inspect() {
    info=$(diskutil info -plist "$1" 2>/dev/null) &&
        [ "$(field "$info" DeviceIdentifier)" = "$device" ] &&
        [ "$(field "$info" DiskUUID)" = "$uuid" ] &&
        [ "$(field "$info" BusProtocol)" = USB ] &&
        [ "$(field "$info" Internal)" = false ] &&
        [ "$(field "$info" Content)" = EFI ] &&
        [ "$(field "$info" FilesystemType)" = msdos ] &&
        point=$(field "$info" MountPoint)
}

find_stick() {
    printf '%s\n' "$uuid" | grep -Eq '^[0-9A-F]{8}(-[0-9A-F]{4}){3}-[0-9A-F]{12}$' ||
        fail "missing or invalid partition GUID"
    list=$(diskutil list -plist external physical) || fail "cannot list external disks"
    count=$(field "$list" AllDisks) || fail "cannot read external disk list"
    case $count in ''|*[!0-9]*) fail "invalid external disk list" ;; esac
    found=
    i=0
    while [ "$i" -lt "$count" ]; do
        device=$(field "$list" "AllDisks.$i") || fail "incomplete disk list"
        i=$((i + 1))
        printf '%s\n' "$device" | grep -Eq '^disk[0-9]+s1$' || continue
        inspect "$device" || continue
        [ -z "$found" ] || fail "duplicate USB EFI partition GUID"
        found=$device
    done
    [ -n "$found" ] || fail "no external USB FAT EFI with the configured partition GUID"
    device=$found
    inspect "$device" || fail "USB identity changed"
}

cleanup() {
    cd / || return
    [ -n "$owned" ] || return 0
    # A removed stick's disk number may already belong to another device.
    if inspect "$device" && [ -n "$point" ] && [ "$point" = "$owned" ]; then
        diskutil unmount "$device" >/dev/null || log "could not unmount $device"
    else
        log "mount changed, skipping unmount"
    fi
}

enter_stick() {
    find_stick
    if [ -z "$point" ]; then
        diskutil mount nobrowse "$device" >/dev/null || fail "cannot mount $device"
        inspect "$device" && [ -n "$point" ] || fail "cannot verify newly mounted USB"
        owned=$point
    fi
    # Hold the actual directory while writing. Never recreate a vanished /Volumes path.
    case "$point" in /Volumes/?*) ;; *) fail "unexpected USB mount path" ;; esac
    cd -P "$point" && [ "$PWD" = "$point" ] && inspect "$PWD" && [ "$point" = "$PWD" ] ||
        fail "mount path does not resolve to the verified USB"
    fs=$(stat -f %d .) || fail "cannot identify mounted filesystem"
    [ ! -L anathema ] && cd -P anathema && [ "$(stat -f %d .)" = "$fs" ] ||
        fail "missing or unsafe anathema directory"
    [ -d nvclean-results ] || mkdir nvclean-results || fail "cannot create results directory"
    [ ! -L nvclean-results ] && cd -P nvclean-results && [ "$(stat -f %d .)" = "$fs" ] ||
        fail "unsafe results directory"
}

prune() {
    # C locale sorts UTC names oldest first. Never recursively delete USB content.
    set --
    for dir in ????????T??????Z; do
        [ -d "$dir" ] && [ ! -L "$dir" ] || continue
        printf '%s\n' "$dir" | grep -Eq '^[0-9]{8}T[0-9]{6}Z$' || continue
        [ "$(stat -f %d "$dir")" = "$fs" ] || continue
        [ -f "$dir/summary.txt" ] || continue
        set -- "$@" "$dir"
    done
    while [ "$#" -gt 20 ]; do
        dir=$1
        shift
        rm -f "$dir/nvclean.history" "$dir/nvclean.state" "$dir/nvclean.prev.state" \
            "$dir/uname.txt" "$dir/sw_vers.txt" "$dir/summary.txt" &&
            rmdir "$dir" || log "could not fully prune $dir"
    done
}

capture() {
    stamp=$(date -u +%Y%m%dT%H%M%SZ) || fail "UTC time unavailable"
    tmp=".$stamp.partial"
    [ ! -e "$stamp" ] && mkdir "$tmp" || fail "cannot start snapshot $stamp"
    {
        for name in nvclean.history nvclean.state nvclean.prev.state; do
            if [ ! -f "$db/$name" ] || [ -L "$db/$name" ]; then
                echo "missing or not a regular file: $name"
            elif cat "$db/$name" >"$tmp/$name"; then
                echo "copied: $name"
            else
                rm -f "$tmp/$name"
                echo "copy failed: $name"
            fi
        done
        uname -a >"$tmp/uname.txt" || echo "uname failed"
        sw_vers >"$tmp/sw_vers.txt" || echo "sw_vers failed"
    } >"$tmp/summary.txt" || fail "cannot write summary"
    mv "$tmp" "$stamp" || fail "cannot publish $stamp"
    prune
    log "saved $stamp on $device"
}

main() {
    # A LaunchDaemon starts before login. Ignore loginwindow and setup accounts.
    while :; do
        user_id=$(stat -f %u /dev/console 2>/dev/null)
        if [ "$user_id" -ge 501 ] 2>/dev/null && pgrep -u "$user_id" -x 'Dock|Finder' >/dev/null; then
            sleep 120
            [ "$(stat -f %u /dev/console)" = "$user_id" ] && break
        fi
        sleep 5
    done
    trap cleanup EXIT
    trap 'exit 1' HUP INT TERM
    enter_stick
    capture
}

main
