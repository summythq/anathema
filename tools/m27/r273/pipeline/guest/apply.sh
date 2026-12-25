#!/bin/sh
# m27 pipeline: every KEEP modification of the hand-built 27.3 target (tools/m27/r273/INSTALLER_INVENTORY.md
# section 2), folded into one ordered pass. Runs as root in the install helper guest after the root, the stand-in
# overlays and this payload are unpacked. usage: apply.sh MOUNTPOINT   (payload = this script's directory)
#
# Order follows the order the fix passes were applied to the working target (inst.sh, fix273 = the 27.2.1 replay,
# fix273b ... fix273wv). Not carried over on purpose: probes and diagnostics (m27.wtest, m27diag, winprobe_pl/winlist,
# fix62's WindowServer stderr redirect, Enable-Private-Data logging), the *.tahoe/*.noent/... backup copies,
# fix273e/k/x/xb (superseded or reverted), the private/var/m27fix cache signatures (the caches arrive pre-signed).
MP=$1; W=$(cd "$(dirname "$0")" && pwd)
U=$(/bin/cat $W/creds/user); UH=$MP/Users/$U
N="$MP/private/var/db/dslocal/nodes/Default"
LD=$MP/System/Library/LaunchDaemons; LA=$MP/System/Library/LaunchAgents
CS=$MP/System/Library/CoreServices
say() { echo "$*"; }
# Autologin is for TEST builds only: shipped builds stop at the login window. On when 50-payload.sh left creds/autologin
# (M27_AUTOLOGIN=1 there) or M27_AUTOLOGIN=1 is in the environment of a hand run.
AUTOLOGIN=0
{ [ "${M27_AUTOLOGIN:-0}" = 1 ] || [ -e "$W/creds/autologin" ]; } && AUTOLOGIN=1
inst() { # src dst mode owner: install a file over the existing one
	/bin/mkdir -p "$(/usr/bin/dirname "$2")" && /bin/cp "$1" "$2.m27new" && /bin/chmod $3 "$2.m27new" && \
		/usr/sbin/chown $4 "$2.m27new" && /bin/mv -f "$2.m27new" "$2" && say "installed ${2#$MP/}"
}
off() { [ -f "$1" ] && /bin/mv "$1" "$1.off" && say "off ${1#$MP/}"; }

say "== dyld caches (11 patches, 4 KiB signatures, made on the host)"
/usr/bin/find $W/cache -type f | while read -r f; do
	d="$MP/${f#$W/cache/}"; /bin/mkdir -p "$(/usr/bin/dirname "$d")"
	/bin/chmod 755 "$f" && /usr/sbin/chown root:wheel "$f" && /bin/mv -f "$f" "$d" && say "installed ${d#$MP/} ($(/usr/bin/stat -f %z "$d") B)"
done

say "== inst.sh: no Bluetooth controller in QEMU (bluetoothd hangs the session)"
off $LD/com.apple.bluetoothd.plist
# With nobody behind its name, ContextStoreAgent and sharingd look it up thousands of times a second, for good. The stub
# (../../btstub) holds it and answers "nothing here". In /System, so that the name is there before WindowServer first asks.
inst $W/anathema-btstub $MP/usr/local/sbin/anathema-btstub 755 0:0
inst $W/com.anathema.btstub.plist $LD/com.anathema.btstub.plist 644 0:0

say "== fix273b: system users and groups from the helper's dslocal (the host can't read the template's)"
# Before the login user is made: the admin group only exists after this. The helper's own accounts (uid >= 500) are
# not copied, and admin's membership is reset to root (the user is added by fix37).
S=/private/var/db/dslocal/nodes/Default
for d in $(/bin/ls "$S"); do
	[ -d "$S/$d" ] || continue
	/bin/mkdir -p "$N/$d"; n=0
	for f in "$S/$d"/*.plist; do
		[ -f "$f" ] || continue
		b=$(/usr/bin/basename "$f")
		[ -f "$N/$d/$b" ] && continue
		if [ "$d" = users ]; then
			uid=$(/usr/bin/plutil -extract uid.0 raw "$f" 2>/dev/null || echo 0)
			[ "$uid" -ge 500 ] 2>/dev/null && { say "dslocal: skipped the helper's user $b (uid $uid)"; continue; }
		fi
		/bin/cp -p "$f" "$N/$d/$b" && n=$((n + 1))
	done
	say "dslocal $d: +$n"
done
G=$N/groups/admin.plist
if [ -f "$G" ]; then
	/usr/bin/plutil -replace users -array "$G"; /usr/bin/plutil -insert users.0 -string root "$G"
	/usr/bin/plutil -replace groupmembers -array "$G"
fi
/usr/sbin/chown -R root:wheel "$N" && /bin/chmod -R go-rwx "$N"

say "autologin: $([ $AUTOLOGIN = 1 ] && echo on || echo off)"
say "== inst.sh: the login user ($U, uid 501, admin)"
DS="/usr/bin/dscl -f $N localonly"; DU=/Local/Target/Users/$U
$DS -create $DU 2>&1
$DS -create $DU UniqueID 501
$DS -create $DU PrimaryGroupID 20
$DS -create $DU UserShell /bin/zsh
$DS -create $DU RealName "$U"
$DS -create $DU NFSHomeDirectory /Users/$U
$DS -append /Local/Target/Groups/admin GroupMembership $U 2>&1
/bin/mkdir -p $UH && /usr/sbin/chown 501:20 $UH
if [ $AUTOLOGIN = 1 ]; then
	/usr/bin/defaults write $MP/Library/Preferences/com.apple.loginwindow autoLoginUser $U
else
	# nothing logs the user in: no stale value or kcpassword survives either
	for k in autoLoginUser autoLoginUserScreenLocked; do
		/usr/bin/defaults delete $MP/Library/Preferences/com.apple.loginwindow $k 2>/dev/null && say "removed a stale $k"
	done
	[ -e $MP/private/etc/kcpassword ] && /bin/rm -f $MP/private/etc/kcpassword && say "removed a stale kcpassword"
fi

fix37() { # password (generated, SALTED-SHA512-PBKDF2 ShadowHashData) + admin group membership
	P="$N/users/$U.plist"; G="$N/groups/admin.plist"
	/usr/bin/plutil -replace ShadowHashData -array "$P"
	/usr/bin/plutil -insert ShadowHashData.0 -data "$(/bin/cat $W/creds/shd.b64)" "$P"
	/usr/bin/plutil -replace authentication_authority -array "$P"
	/usr/bin/plutil -insert authentication_authority.0 -string ";ShadowHash;HASHLIST:<SALTED-SHA512-PBKDF2>" "$P"
	/usr/bin/plutil -replace passwd -array "$P"
	/usr/bin/plutil -insert passwd.0 -string "********" "$P"
	UUID=$(/usr/bin/plutil -extract generateduid.0 raw "$P" 2>/dev/null)
	if ! /usr/bin/plutil -p "$G" | /usr/bin/grep -q "\"$U\""; then
		/usr/bin/plutil -insert users.0 -string $U "$G" 2>&1 || { /usr/bin/plutil -replace users -array "$G"; /usr/bin/plutil -insert users.0 -string $U "$G"; }
		[ -n "$UUID" ] && /usr/bin/plutil -insert groupmembers.0 -string "$UUID" "$G" 2>&1
	fi
	/usr/sbin/chown root:wheel "$P" "$G"; /bin/chmod 600 "$P"
	say "fix37: $U password set, uuid $UUID, admin $(/usr/bin/plutil -extract users raw "$G" 2>/dev/null | /usr/bin/tr '\n' ' ')"
}

say "== fix2: daemon crashes are logged, not kernel panics"
n=0; for p in $LD/*.plist; do /usr/bin/grep -q _PanicOnCrash "$p" && /usr/bin/plutil -remove _PanicOnCrash "$p" && n=$((n + 1)); done
say "removed _PanicOnCrash from $n plists"

say "== fix5/fix68: daemons that crash in QEMU (the crash reporters stay on, as in m27_apply.rs)"
for j in com.apple.AirPlayXPCHelper com.apple.analyticsd com.apple.audioanalyticsd \
	com.apple.ecosystemanalyticsd com.apple.icloud.searchpartyd \
	com.apple.security.cryptexd com.apple.watchdogd com.apple.wifianalyticsd; do off $LD/$j.plist; done

# both end when they don't find its driver, and launchd started them again every 30 and 10 seconds for good
say "== no EndpointSecurity kext: endpointsecurityd and xprotectd only fail to start"
for j in com.apple.endpointsecurity.endpointsecurityd com.apple.security.xprotectd; do off $LD/$j.plist; done

# m27_apply.rs system_fixes: what makes the desktop work without hand fixes
H=$MP/System/Library/Audio/Plug-Ins/HAL/MacAudio.driver
[ -d "$H" ] && { say "== MacAudio.driver aside (coreaudiod dies with it)"; /bin/rm -rf "$H.disabled-by-anathema"; /bin/mv "$H" "$H.disabled-by-anathema"; }
if [ $AUTOLOGIN = 1 ]; then
	say "== no lock screen at auto-login"
	/usr/bin/defaults write $MP/Library/Preferences/com.apple.loginwindow autoLoginUserScreenLocked -bool false
fi
say "== boot-time fixes (anathema-bootfix)"
inst $W/anathema-bootfix.sh $MP/usr/local/sbin/anathema-bootfix 755 0:0
inst $W/anathema-datavol.sh $MP/usr/local/sbin/anathema-datavol 755 0:0
inst $W/com.anathema.bootfix.plist $MP/Library/LaunchDaemons/com.anathema.bootfix.plist 644 0:0

say "== no SMC: PerfPowerServices spins"
# with no SMC (seen in QEMU; PCs have none either) it loops in PowerlogLiteOperators/libSMC and holds a whole CPU at the desktop;
# KeepAlive would relaunch it, so take it out. Costs the power and energy history in Settings.
off $LD/com.apple.PerfPowerServices.plist
say "== no Apple silicon hardware: its daemons"
# 27 runs only on Apple silicon Macs; on a PC these crash, crash-loop or exit (see m27_apply.rs AS_HW_DAEMONS)
for j in centaurid corerepaird iomfb_bics_daemon iomfb_fdr_loader appleh13camerad peakpowermanagerd; do off $LD/com.apple.$j.plist; done

say "== fix7: mediaremoted/mediaremoteagent (the exception path crashes the kernel)"
for d in $LD $LA; do for f in $d/com.apple.mediaremoted*.plist $d/com.apple.mediaremoteagent*.plist; do off "$f"; done; done

say "== fix37"
fix37

say "== fix39: CoreDisplay IOPresentment off (can't map the IONDRV framebuffer)"
P=$MP/Library/Preferences/com.apple.CoreDisplay
/usr/bin/defaults write $P useIOP -bool NO; /usr/bin/defaults write $P useIOP_onIG -bool NO
/bin/chmod 644 $P.plist; /usr/sbin/chown root:wheel $P.plist

say "== no screen saver at the login window (nothing to lock there; in a session it is the only idle lock and stays on)"
P=$MP/Library/Preferences/com.apple.screensaver
/usr/bin/defaults write $P loginWindowIdleTime -int 0
/bin/chmod 644 $P.plist; /usr/sbin/chown root:wheel $P.plist

say "== fix56: no .AppleSetupDone, no /System/Installation (WindowServer lets windows order in before login)"
/bin/rmdir $MP/System/Installation 2>/dev/null && say "removed System/Installation"
[ -e $MP/var/db/.AppleSetupDone ] && /bin/rm -f $MP/var/db/.AppleSetupDone && say "removed .AppleSetupDone"

# without it the software renderer crashes in prepare_layers_roi; the other switches only forced full redraws (#314)
say "== fix65: WindowServer QuartzCore switch"
P=$LD/com.apple.WindowServer.plist
/usr/libexec/PlistBuddy -c "Delete :EnvironmentVariables" $P 2>/dev/null
/usr/libexec/PlistBuddy -c "Add :EnvironmentVariables dict" $P
/usr/libexec/PlistBuddy -c "Add :EnvironmentVariables:CA_DISABLE_OCCLUSION_CULLING string 1" $P

say "== fix67: Installer Progress off"
off $LD/com.apple.InstallerProgress.plist


if [ $AUTOLOGIN = 1 ]; then
	say "== fix89: autologin (test build)"
	/usr/bin/defaults write $MP/Library/Preferences/com.apple.loginwindow autoLoginUser $U
	inst $W/creds/kcpassword $MP/private/etc/kcpassword 600 root:wheel
fi

say "== fix93/fix273f/fix273g: UserAccountUpdater plugins that never return (3 of 37 off)"
/bin/mkdir -p $CS/UAUPlugins.off
for b in ScreenTimeUAU CalendarMigrationUserAccountUpdaterPlugin MiniLauncherPlugin; do
	[ -d $CS/UAUPlugins/$b.bundle ] && /bin/mv $CS/UAUPlugins/$b.bundle $CS/UAUPlugins.off/ && say "off $b"
done

say "== fix104: BTAudioHALPlugin (coreaudiod spins on it)"
/bin/mkdir -p $MP/usr/local/disabled
for p in $(/usr/bin/find $MP/System/Library/Audio $MP/Library/Audio -maxdepth 4 -name "BTAudioHALPlugin*" 2>/dev/null); do
	/bin/mv "$p" $MP/usr/local/disabled/ && say "moved ${p#$MP/}"
done

say "== fix105/fix273g: MiniBuddyLaunch = false (loginwindow would run Setup instead of the desktop)"
/bin/mkdir -p $UH/Library/Preferences
for p in $UH/Library/Preferences/com.apple.loginwindow $MP/Library/Preferences/com.apple.loginwindow; do
	/usr/bin/defaults write $p MiniBuddyLaunch -bool false
done
/usr/sbin/chown 501:20 $UH/Library/Preferences/com.apple.loginwindow.plist
/bin/chmod 600 $UH/Library/Preferences/com.apple.loginwindow.plist $MP/Library/Preferences/com.apple.loginwindow.plist


say "== fix273h..wv: m27aot builds of the 27.3 arm64e-only binaries"
/bin/mkdir -p $MP/usr/local/aot
M=$CS/MenuBarAgent.app
if [ ! -d $M ]; then /bin/mkdir -p $M && /bin/cp -R $W/aot/MenuBarAgent.app/ $M/ && /usr/sbin/chown -R root:wheel $M && say "added MenuBarAgent.app"; fi
while IFS='	' read -r R F; do inst "$W/aot/$F" "$MP/$R" 755 root:wheel; done < $W/aot/list.tsv

say "== fix273c: init_featureflags (the Tahoe stand-in aborted and launchd panicked): run the 27.3 build, exit 0"
F=$MP/usr/libexec/init_featureflags
# a second run must not move the wrapper itself to .real (it would call itself forever at boot)
/usr/bin/grep -q init_featureflags.real $F 2>/dev/null || /bin/mv -f $F $F.real
/bin/cat > $F <<'X'
#!/bin/sh
/usr/libexec/init_featureflags.real "$@"
echo "m27: init_featureflags exited $? (ignored)" > /dev/console
# a boot task is done before the first daemon starts: mount the Data volume here, so that mds finds it
/usr/bin/timeout -k 5 30 /usr/local/sbin/anathema-datavol early
exit 0
X
/usr/sbin/chown root:wheel $F && /bin/chmod 755 $F

say "== fix273wn: wallpaper = Golden Gate still (DefaultAerial.jpg) through the image extension (no GPU for aerials)"
S="$UH/Library/Application Support/com.apple.wallpaper/Store"
/bin/mkdir -p "$S" && /bin/cp $W/Index.plist "$S/Index.plist" && /bin/chmod 644 "$S/Index.plist"
# macOS copies this folder into every new home: without it a later account gets the moving wallpaper, which stays white
S="$MP/Library/User Template/Non_localized/Library/Application Support/com.apple.wallpaper/Store"
/bin/mkdir -p "$S" && /bin/cp $W/Index.plist "$S/Index.plist" && /bin/chmod 644 "$S/Index.plist" && /usr/sbin/chown -R root:wheel "${S%/Store}"

say "== fix273t: the home belongs to the user; container roots exist (containermanagerd EACCES otherwise)"
# the folders macOS copies from its user template into a new home: the login makes Desktop, Documents and Downloads itself, but
# not the others, and without Pictures Photos has no place for its library ("cannot find the System Photo Library"). The modes
# are a new home's on macOS (crates/anathema-rootapply/src/home.rs has the list): they keep the other accounts out
for d in Desktop Documents Downloads Library Movies Music Pictures Public "Public/Drop Box" \
	Library/Compositions Library/Favorites "Library/Input Methods"; do
	/bin/mkdir -p "$UH/$d"; : > "$UH/$d/.localized"; /bin/chmod 700 "$UH/$d"
done
for d in Containers "Group Containers" "Daemon Containers" "Application Support" Caches Preferences; do
	/bin/mkdir -p "$UH/Library/$d"; /bin/chmod 700 "$UH/Library/$d"
done
/usr/sbin/chown -R 501:20 $UH
/bin/chmod 750 $UH; /bin/chmod 755 "$UH/Public" "$UH/Library/Application Support"; /bin/chmod 733 "$UH/Public/Drop Box"

say "== no Apple software updates (arm64e payloads would overwrite the recompiled system; anathema ships its own)"
SU=$MP/Library/Preferences/com.apple.SoftwareUpdate
for k in AutomaticCheckEnabled AutomaticDownload AutomaticallyInstallMacOSUpdates CriticalUpdateInstall ConfigDataInstall; do
	/usr/bin/defaults write "$SU" $k -bool false
done
/usr/bin/defaults write "$SU" CatalogURL "http://127.0.0.1:9/m27-updates-disabled"
/usr/bin/defaults write "$MP/Library/Preferences/com.apple.commerce" AutoUpdate -bool false
/bin/chmod 644 "$SU.plist" "$MP/Library/Preferences/com.apple.commerce.plist"
DP=$MP/private/var/db/com.apple.xpc.launchd/disabled.plist
/bin/mkdir -p "$(/usr/bin/dirname "$DP")"
# modelmanagerd (Apple Intelligence model manager) is a Tahoe stand-in whose main calls 12 ModelManagerServices Swift
# APIs 27.3 changed (rip 0 crash loop, fix273dd)
for j in com.apple.softwareupdated com.apple.mobile.softwareupdated com.apple.softwareupdate_firstrun_tasks \
	com.apple.modelmanagerd; do
	/usr/bin/defaults write "${DP%.plist}" $j -bool true
done
/usr/sbin/chown 0:0 "$DP"; /bin/chmod 644 "$DP"
# With nobody behind softwareupdated's name, Safari and System Settings ask about 10 times a second how far the scan is, and
# log every try. The stub (../../sustub) answers in its place; it can't start an update.
inst $W/anathema-sustub $MP/usr/local/sbin/anathema-sustub 755 0:0
inst $W/com.anathema.sustub.plist $LD/com.anathema.sustub.plist 644 0:0
say "updates blocked"

say "== networking: NECP management drop off"
# With net.necp.drop_management_level at its default (3) every socket send is refused with EHOSTUNREACH
# (tcp drop reason NECP), loopback included, even with no NECP policies loaded. Level 0 lets traffic through.
# Measured on the M27_NET build (vmxnet3): before, no route to host for 127.0.0.1 and the gateway; after,
# ping, tcp and http work. Harmless without an Ethernet driver.
NP=$MP/Library/LaunchDaemons/com.anathema.necp.plist
if [ -f "$W/anathema-bootlog" ]; then
	inst "$W/anathema-bootlog" "$MP/usr/local/bin/anathema-bootlog" 755 root:wheel || exit 1
	inst "$W/com.anathema.bootlog.plist" "$MP/Library/LaunchDaemons/com.anathema.bootlog.plist" 644 root:wheel || exit 1
fi
/bin/mkdir -p "$MP/Library/LaunchDaemons"
/bin/cat > "$NP" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>com.anathema.necp</string>
	<key>ProgramArguments</key>
	<array>
		<string>/usr/sbin/sysctl</string>
		<string>-w</string>
		<string>net.necp.drop_management_level=0</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<false/>
</dict>
</plist>
EOF
/usr/sbin/chown 0:0 "$NP"; /bin/chmod 644 "$NP"
say "installed ${NP#$MP/}"

say "== networking: network services for new Ethernet ports"
# a NIC that shows up after the first boot (a USB Ethernet dongle) gets an interface but no network
# service, so configd leaves it down. networksetup -detectnewhardware adds the service and DHCP follows.
# it does nothing when every port already has one, so run it at boot and when configd names an interface it has not seen
# before (a dongle, Wi-Fi that comes up late): it then writes NetworkInterfaces.plist. A cable needs nothing, its port
# has a service already.
# measured: QEMU usb-net (CDC-ECM) came up as en1 with no service, this fixed it (DHCP, ping, HTTPS).
DP=$MP/Library/LaunchDaemons/com.anathema.netdetect.plist
/bin/cat > "$DP" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>com.anathema.netdetect</string>
	<key>ProgramArguments</key>
	<array>
		<string>/usr/sbin/networksetup</string>
		<string>-detectnewhardware</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>WatchPaths</key>
	<array>
		<string>/Library/Preferences/SystemConfiguration/NetworkInterfaces.plist</string>
	</array>
</dict>
</plist>
EOF
/usr/sbin/chown 0:0 "$DP"; /bin/chmod 644 "$DP"
say "installed ${DP#$MP/}"

FF=$MP/Library/Preferences/FeatureFlags/Domain
/bin/mkdir -p "$FF"
# earlier versions turned MenuBarAgent off here (fix273mb); m27aot now runs it, so a disk prepared by them gets it back
/bin/rm -f "$FF/MenuBar.plist"

say "== fix273sb: SkyBridge off (FuseBoard/enable_skybridge)"
# 27.3 turns enable_skybridge on. Then WindowServer calls FUSBBeginTrackingProcess on its main thread for every new
# client connection, and that waits on a synchronous runningboardd lookup. When runningboardd is slow (seen for up to
# 6.8 s on real hardware), the whole WindowServer stalls: no pointer, the Apple menu hangs. Off, _WSInitialize logs
# 'SkyBridge is not enabled.' and never registers the FuseBoard handlers. SkyLight's _WSInitialize is the flag's only
# user in the 27.3 cache.
/bin/cat > "$FF/FuseBoard.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>enable_skybridge</key>
	<dict>
		<key>Enabled</key>
		<false/>
	</dict>
</dict>
</plist>
EOF
/usr/sbin/chown 0:0 "$FF/FuseBoard.plist"; /bin/chmod 644 "$FF/FuseBoard.plist"
/usr/bin/plutil -lint "$FF/FuseBoard.plist"
say "installed ${FF#$MP/}/FuseBoard.plist"

say "== hybridsearchd off (GenerativeLearningPlatform)"
# Apple's x86_64 HybridSearchRuntime (in the x86 cache, not translated) stops the program with "Not supported on
# non-Apple silicon device" (HybridIndex.swift) at the first indexing request, and spotlightknowledged.updater sends one
# at every run of its background tasks: 13 crash reports in half an hour. Its launchd job names its own off switch:
# it is off when these three features are, and then the lookup fails at once.
/bin/cat > "$FF/GenerativeLearningPlatform.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>MailIndexing</key>
	<dict>
		<key>Enabled</key>
		<false/>
	</dict>
	<key>ObservationIndexing</key>
	<dict>
		<key>Enabled</key>
		<false/>
	</dict>
	<key>PlatformDaemons</key>
	<dict>
		<key>Enabled</key>
		<false/>
	</dict>
</dict>
</plist>
EOF
/usr/sbin/chown 0:0 "$FF/GenerativeLearningPlatform.plist"; /bin/chmod 644 "$FF/GenerativeLearningPlatform.plist"
/usr/bin/plutil -lint "$FF/GenerativeLearningPlatform.plist"
say "installed ${FF#$MP/}/GenerativeLearningPlatform.plist"

say "== fix273ksa: Keyboard Setup Assistant can't start"
# It opens for any keyboard macOS can't identify (QEMU's, and many PC keyboards). At login it took the front, never
# took the activation, and left the session with no active app: no menu bar and a beachball until something else
# came to the front. Moved aside, keyboards keep the default ANSI type. Tested on the 27.3 probe VM: cold boot shows
# the menu bar at login.
KSA=$MP/System/Library/CoreServices/KeyboardSetupAssistant.app
[ -d "$KSA" ] && /bin/mv "$KSA" "$KSA.disabled-by-anathema"   # same name as usb/fix-usb/pay/apply.sh
say "KeyboardSetupAssistant: $(/bin/ls -d "$MP"/System/Library/CoreServices/KeyboardSetupAssistant.app* 2>/dev/null)"

say "== fix273sa: siriactionsd off for every account"
# siriactionsd (Shortcuts) checks that its sandbox took effect and exits 1 when it didn't, which is always here
# (sandbox_init is a no-op). launchd keeps respawning it, and ControlCenter's main thread blocks in a synchronous
# VoiceShortcutClient call (menuBarWorkflows) while building its main menu, so it never places the clock or the
# Control Center item. Without the job the lookup fails at once and ControlCenter carries on. Shortcuts can't run
# anyway. The job file is moved instead of disabled in disabled.501.plist, which covers the first account only:
# ControlCenter asks at each account's first login, so every further account had no clock.
off $LA/com.apple.siriactionsd.plist
# fix273dd: Tahoe stand-ins that call Swift/ObjC API 27.3 removed (weak imports bound to NULL, removed selectors) and
# crash-loop from login on. None can work here anyway: they need an Apple Account, push or iCloud (Messages, FaceTime,
# Find My), or only follow up on software updates, which are blocked. Off for every account, like siriactionsd, clients
# get a failed lookup instead.
# sirittsd (Siri voices; none are installed, and say doesn't use it) misses 17 Swift imports and 14 XPC handlers.
# AirPlayUIAgent too: its only missing import (FigVirtualDisplayServerCGVDStart) has no same-signature 27.3 twin we
# could vouch for, and the AirPlay receiver is off.
# mobilerepaird checks Apple parts (battery, display, lid sensor through AppleAuthCP) and needs CoreRepairCore and
# CoreRepairKit, which no x86 cache has: their imports are weak and bound to NULL, and it called one (pc 0) at every login.
for j in com.apple.identityservicesd com.apple.imagent com.apple.findmy.findmylocateagent \
	com.apple.icloud.searchpartyuseragent com.apple.SoftwareUpdateNotificationManager com.apple.AirPlayUIAgent \
	com.apple.sirittsd com.apple.mobilerepaird; do
	off $LA/$j.plist
done

say "== ospredictiond: only the services it opens"
# Its job claims com.apple.OSIntelligence.charging and .battery, but the macOS program never opens them (main starts two
# other services). launchd holds messages to them for good: dasd waited there for a charging prediction from its start,
# every background task submission waited for dasd, and routined, stuck behind one, didn't end at a shutdown. Without the
# names the lookup fails at once and dasd goes on without a prediction.
OSP=$LD/com.apple.ospredictiond.plist
[ -f $OSP ] && for k in charging battery; do
	/usr/bin/plutil -remove "MachServices.com\\.apple\\.OSIntelligence\\.$k" $OSP && say "removed com.apple.OSIntelligence.$k"
done

say "== CMFSyncAgent off: Control Center waits for it"
# Control Center's main thread waits for calaccessd, that one for communicationtrustd, that one for CMFSyncAgent, and
# CMFSyncAgent for dasd, which used to wait without a limit (see ospredictiond above). So the clock was missing or stood
# still. Off for every account, communicationtrustd's lookup fails at once and the rest carries on.
off $LA/com.apple.cmfsyncagent.plist

say "== dasd: no question to ospredictiond"
# At its first start dasd asks com.apple.OSIntelligence.charging how long the Mac stays plugged in, without a time limit.
# Apple's Sandbox refuses dasd that lookup, so on a Mac the answer is an error at once; dasd stores 0 and never asks again
# (seen on 26C62). Our sandbox stand-in lets the lookup through, ospredictiond never opens the service on a PC without a
# battery, and dasd's scheduler hangs. cloudd registers its tasks there before it listens, so every CloudKit call hangs with it: apps that
# sync through iCloud never hear "no account" (an empty city list in Weather). Store the 0 dasd would have stored itself.
# nsurlsessiond asks dasd before every background download, so none of those started either: Dictionary said
# "Downloading..." for good, and voices, Siri's data, the App Store and iCloud waited the same way.
DAS=$MP/private/var/root/Library/Preferences/com.apple.duetactivityscheduler
[ -d "$(/usr/bin/dirname "$DAS")" ] || /bin/mkdir -p -m 700 "$(/usr/bin/dirname "$DAS")"
/usr/bin/defaults write "$DAS" pluggedInPredictionInterval -float 0
/usr/sbin/chown 0:0 "$DAS.plist"; /bin/chmod 600 "$DAS.plist"

say "== fix273du: no 'disk not readable' alert"
# A PC's Linux or Windows disks make DiskArbitrationAgent post "The disk you attached was not readable by this
# computer" at every login (the stick turns the agent off for uid 501, installs turn it back on). Its Initialize...
# button opens Disk Utility on that disk, and the alert takes SkyLight's secure cursor assertion (fix273cs).
# DADisableUnreadableNotification turns off only this alert: eject and repair notices stay.
DA=$MP/Library/Preferences/SystemConfiguration/com.apple.DiskArbitration.diskarbitrationd.plist
/bin/mkdir -p "$(/usr/bin/dirname "$DA")"
/usr/bin/defaults write "${DA%.plist}" DADisableUnreadableNotification -bool true
/usr/sbin/chown 0:0 "$DA"; /bin/chmod 644 "$DA"
say "diskarbitrationd: $(/usr/bin/plutil -p "$DA" | /usr/bin/tr -d '\n')"

say "== Anathema.app in the Dock of new accounts"
# A new account's Dock comes from Dock.app's default.plist: Anathema.app goes first there, right after Finder. Accounts
# that have a Dock keep it. Breaks the resource seal of Dock.app. Only when the app is on the disk: an entry without it
# shows as a question mark. The copy is written back over the file, which keeps its owner and mode.
DD=$CS/Dock.app/Contents/Resources/default.plist
if [ ! -d "$MP/Applications/Anathema.app" ]; then
	say "no Anathema.app: the Dock stays as it is"
elif ! /usr/bin/plutil -extract persistent-apps xml1 -o - "$DD" 2>/dev/null | /usr/bin/grep -qx '<array/\{0,1\}>'; then
	say "no Dock default.plist with a persistent-apps list: the Dock stays as it is"
elif /usr/bin/plutil -extract persistent-apps xml1 -o - "$DD" | /usr/bin/grep -qF '<string>/Applications/Anathema.app</string>'; then
	say "Anathema.app is in the Dock already"
elif /bin/cp "$DD" "$DD.m27new" && /usr/bin/plutil -insert persistent-apps.0 -json \
	'{"tile-data":{"file-data":{"_CFURLString":"/Applications/Anathema.app","_CFURLStringType":0}}}' "$DD.m27new" &&
	/bin/cat "$DD.m27new" > "$DD"; then
	say "pinned Anathema.app"
else
	say "could not edit the Dock default.plist: the Dock stays as it is"
fi
/bin/rm -f "$DD.m27new"

say "== checks"
for f in sbin/launchd usr/lib/dyld System/Library/dyld/dyld_shared_cache_x86_64 \
	System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/Resources/WindowServer \
	System/Library/CoreServices/loginwindow.app/Contents/MacOS/loginwindow; do /bin/ls -lan "$MP/$f" 2>&1; done
# gen_cache.py's fix273y site: the patched caches are the ones that landed. The offset is build specific, as there.
B=$(echo $(/usr/bin/od -A n -t x1 -j 133768190 -N 2 $MP/System/Library/dyld/dyld_shared_cache_x86_64))
[ "$B" = "eb 10" ] || { say "FAIL: dyld cache bytes at 133768190 are '$B', not fix273y's 'eb 10'"; exit 1; }
/usr/bin/plutil -p $MP/Library/Preferences/com.apple.loginwindow.plist 2>&1 | /usr/bin/grep -v -i password
/usr/bin/sed -n '/ProductBuildVersion/,+1p;/ProductVersion/,+1p' $MP/System/Library/CoreServices/SystemVersion.plist
/bin/sync
say "apply done"
