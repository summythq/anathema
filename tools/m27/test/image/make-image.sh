#!/bin/bash
# Makes an installed macOS 27.3 disk from a checkout, on the Linux KVM host, without the installer's screens:
# bundle -> anathema-core build -> one disk (ESP + APFS) -> first start: login, ssh on, screen saver off.
# Run it again after a break (a power cut): finished stages are kept, and anathema-core keeps its own finished steps.
#
# make-image.sh W
#   W/bundle-build/src   the checkout          W/from-mac/          build-mac.sh's out folder (kexts and rt)
#   W/cache/             InstallAssistant.pkg, its sha256, the accepted license, kdk
#   W/old-bundle.tar.gz  a release bundle, for Anathema.app and M27Installer.app
#   SWEEP_TOOLS  folder of the sweep's vm.py (first-start.py)
#   MUSL_GCC  a musl gcc (build-linux.sh)      BUILDRUN, VMRUN  optional commands that queue a build or a VM
# Result: W/disk.raw (read-only), W/vars.fd, W/password, W/key, W/bundle-main-<commit>.tar.gz
set -euo pipefail
W=$(realpath "$1"); here=$(dirname "$(realpath "$0")")
B=$W/bundle-build; src=$B/src; commit=$(git -C $src rev-parse HEAD); c=${commit:0:8}; t=x86_64-unknown-linux-musl
M=$W/done-$c; out=$W/out-$c; part=$W/apfs-$c.part; mkdir -p $M
say() { echo "== $(date +%T) $*"; }
# fsync of the named files only: a whole-system sync can take many minutes on a busy host
mark() { local n=$1; shift; [ $# = 0 ] || sync "$@"; touch $M/$n; }

if [ ! -e $M/bundle ]; then
	say "programs"
	${BUILDRUN:-} bash $here/build-linux.sh $W
	say "the bundle"
	rm -rf $W/bundle; mkdir -p $W/bundle; tar -xzf $W/old-bundle.tar.gz -C $W/bundle
	b=$W/bundle/$(ls $W/bundle); a=$b/assets
	rm -rf $a/*.kext $a/rt
	cp -a $W/from-mac/*.kext $W/from-mac/rt $a/
	install -m 755 $B/target/$t/release/anathema-core $b/anathema-core
	install -m 755 $B/target-aot/$t/release/m27aot $a/m27aot
	cp $B/target/x86_64-unknown-uefi/release/anathema-xboot.efi $a/BOOTX64.EFI
	cp $src/THIRD_PARTY_CRATES.txt $b/LICENSES/
	{ echo "Anathema test bundle, cut from main $commit. Anathema.app and M27Installer.app are the old bundle's (their sources are unchanged). No Metal layer. Not for publishing."
	  echo; (cd $b && { echo anathema-core; find assets -type f | sort; } | xargs sha256sum); } > $b/BUILD-INFO.txt
	tar -C $W/bundle -czf $W/bundle-main-$c.tar.gz $(basename $b)
	mark bundle $W/bundle-main-$c.tar.gz
fi
b=$W/bundle/$(ls $W/bundle); SIZE=$((64 << 30))

(umask 077; [ -s $W/password ] || python3 -c 'import secrets,string;print("".join(secrets.choice(string.ascii_lowercase+string.digits) for _ in range(14)))' > $W/password)

if [ ! -e $M/core ]; then
	say "anathema-core build"
	[ -f $part ] || truncate -s $SIZE $part
	${BUILDRUN:-} $b/anathema-core build --cache $W/cache --out $out --assets $b/assets --installed --target $part --size $SIZE \
		--aot all --jobs 4 --store packs --user ada --full-name Ada --keyboard us --password-stdin < $W/password
	mark core
fi

if [ ! -e $M/disk ]; then
	say "one disk"
	esp=$out/esp.img; rm -f $esp; truncate -s 200M $esp
	/usr/sbin/mkfs.fat -F 32 -h 2048 -n ESP $esp > /dev/null
	MTOOLS_SKIP_CHECK=1 mcopy -s -i $esp $out/esp/EFI $out/esp/anathema ::/
	start=$((2048 + 200 * 2048)); sectors=$((SIZE / 512))
	# the volume becomes the disk without being copied: room for the table and the ESP is put in front of it
	[ $(stat -c %s $part) != $SIZE ] || fallocate --insert-range --offset 0 --length $((start * 512)) $part
	truncate -s $(( (start + sectors + 2048) * 512 )) $part
	/usr/sbin/sgdisk -o -n 1:2048:+200M -t 1:ef00 -c 1:ESP -n 2:$start:+$sectors -t 2:af0a -c 2:macOS $part > /dev/null
	dd if=$esp of=$part bs=1M seek=1 conv=notrunc status=none
	mv $part $W/disk.raw
	cp /usr/share/OVMF/OVMF_VARS_4M.fd $W/vars.fd
	mark disk $W/disk.raw $W/vars.fd
	rm -rf $out
fi

if [ ! -e $M/started ]; then
	say "first start"
	${VMRUN:-} python3 $here/first-start.py $W
	chmod a-w $W/disk.raw $W/vars.fd
	mark started $W/disk.raw
fi
say "MAKE-DONE"
