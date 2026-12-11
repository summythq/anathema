# rootapply-verify: spliced into inst.sh right after apply.sh (before the payload dir is removed).
# Dumps what apply.sh produced, plus the helper's own dslocal (root-apply's --dslocal-src), onto the raw OUT disk
# (the one whose first 8 bytes read M27OUT01): [MiB 0: "M27OUT01 <tar bytes>\n"][MiB 1: tar].
vd() {
	D=/private/var/m27dump; /bin/rm -rf $D; /bin/mkdir -p $D
	( cd "$MP" && /usr/bin/find . -x \( -path ./.fseventsd -o -path ./.Spotlight-V100 -o -path ./.Trashes \
		-o -path ./.DocumentRevisions-V100 -o -path ./private/var/m27pay -o -path ./private/var/m27dump \) -prune -o -print0 | \
		/usr/bin/xargs -0 /usr/bin/stat -f '%u %g %p %f %HT %z %N' ) > $D/stat.txt 2>$D/stat.err
	( cd "$MP" && /usr/bin/find . -x -type f \( -path ./private/var/m27pay -o -path ./private/var/m27dump -o -path './System/Library/dyld/*' \
		-o -path './System/DriverKit/System/Library/dyld/*' -o -path ./.Spotlight-V100 -o -path ./.fseventsd \) -prune -o -type f -print0 | \
		/usr/bin/xargs -0 /usr/bin/shasum -a 256 ) > $D/sha.txt 2>$D/sha.err
	( cd "$MP" && /usr/bin/tar -cf $D/target.tar private/var/db/dslocal Users Library/Preferences Library/LaunchDaemons \
		System/Library/LaunchDaemons System/Library/LaunchAgents private/var/db/com.apple.xpc.launchd usr/libexec/init_featureflags \
		private/etc/kcpassword ) 2>$D/tar.err
	/usr/bin/tar -cf $D/helper_dslocal.tar -C /private/var/db/dslocal/nodes Default 2>>$D/tar.err
	/bin/cp "$W/apply.sh" $D/apply.sh 2>/dev/null
	( cd /private/var && /usr/bin/tar -cf m27dump.tar m27dump ) && O=
	for n in $(/bin/ls /dev | /usr/bin/grep -E '^disk[0-9]+$'); do
		[ "$(/bin/dd if=/dev/r$n bs=512 count=1 2>/dev/null | /usr/bin/head -c 8)" = M27OUT01 ] && O=/dev/r$n
	done
	[ -n "$O" ] || { say "dump: FAIL no OUT disk"; return 1; }
	S=$(/usr/bin/stat -f %z /private/var/m27dump.tar)
	/bin/dd if=/private/var/m27dump.tar of=$O bs=1m seek=1 conv=sync 2>&1 | /usr/bin/tail -1
	{ printf 'M27OUT01 %s\n' "$S"; /bin/dd if=/dev/zero bs=1 count=500 2>/dev/null; } | /bin/dd of=$O bs=512 count=1 conv=sync 2>/dev/null
	say "dump: $S bytes to $O ($(/usr/bin/wc -l < $D/stat.txt) stat lines, $(/usr/bin/wc -l < $D/sha.txt) hashes)"
	/bin/rm -rf $D /private/var/m27dump.tar
}
vd
