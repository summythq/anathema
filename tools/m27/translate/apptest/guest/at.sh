#!/bin/sh
# In-guest half of the app test (root, through adb, in a --test-vm machine whose user is logged in).
# One phase per call; the host drives the timing (screenshots and keys go through QEMU, not through the guest).
#
#   at.sh install SRC.app DIR             copy into DIR (/Applications; big apps on the scratch volume) with ditto,
#                                          root:wheel, no quarantine. APP below is the installed path
#   at.sh launch APP EXE RES              note the crash reports there are, `open` it in the user's session with
#                                          stdout/stderr to RES/app.out|err; prints the launch time
#   at.sh probe APP EXE RES TAG           pids of the executable (state, cpu time, rss) + the windows they own
#   at.sh grant BUNDLEID                  TEST ONLY: allow Accessibility, Input Monitoring, PostEvent, Screen Recording
#                                          (and Automation of System Events/Finder) for the bundle id
#   at.sh tccrows BUNDLEID                the TCC rows for the bundle id
#   at.sh machos APP                      every file with Mach-O magic: path, first bytes, sha256 (the x86 proof)
#   at.sh locked | prep                    is the screen locked; no display sleep, screen saver or lock
#   at.sh reopen APP                      open it again (a windowless app usually shows a window then)
#   at.sh quit APP EXE BUNDLEID RES       ask the app to quit, then SIGKILL what is left; new crash reports to RES
#   at.sh logs EXE SINCE RES [BUNDLEID]   unified log errors and faults of that process since SINCE, and how its
#                                          launchd job ended
#   at.sh clean APP BUNDLEID NAME         the app, its preferences, containers, caches, saved state and TCC rows
set -u
U=$(/usr/bin/stat -f %u /dev/console)
UN=$(/usr/bin/id -un "$U")
HOMEU=$(/usr/bin/dscl . -read /Users/"$UN" NFSHomeDirectory | /usr/bin/awk '{print $2}')
HERE=$(cd "$(/usr/bin/dirname "$0")" && pwd -P)
DR="$HOMEU/Library/Logs/DiagnosticReports /Library/Logs/DiagnosticReports"
# -H: the user's HOME. Without it sudo keeps root's (/var/root), and `open` hands that environment on to the app
asuser() { /bin/launchctl asuser "$U" /usr/bin/sudo -H -u "$UN" "$@"; }
pids() { # APP EXE: pids of the bundle's main executable (also started by a launcher script as `./EXE`, as Gearboy's
	# run.sh does after a cd into Contents/MacOS)
	/bin/ps -axo pid=,comm= | /usr/bin/awk -v t="$1/Contents/MacOS/$2" -v r="./$2" '
		(index($0, t) && substr($0, length($0) - length(t) + 1) == t) || $2 == r {print $1}'
}
# the user's TCC database: on 27 the per-user tccd keeps it in a data container
# (/private/var/containers/Data/ProtectedSystem/<uuid>/Data/Library/Application Support/com.apple.TCC/TCC.db), not in
# ~/Library; it exists once that tccd has started
userdb() {
	/usr/bin/find /private/var/containers/Data/ProtectedSystem -maxdepth 7 -path '*/Library/Application Support/com.apple.TCC/TCC.db' -user "$UN" 2>/dev/null | /usr/bin/head -1
}
reports() { /bin/ls $DR 2>/dev/null | /usr/bin/grep '\.ips$' | /usr/bin/sort; }

cmd=$1; shift
case $cmd in
install)
	src=$1; app=$2/$(/usr/bin/basename "$src"); /bin/mkdir -p "$2"
	/bin/rm -rf "$app" && /usr/bin/ditto "$src" "$app" && /usr/sbin/chown -R root:wheel "$app" &&
		/usr/bin/xattr -cr "$app" && echo "installed $app ($(/usr/bin/du -sk "$app" | /usr/bin/cut -f1) KB)" ;;
launch)
	app=$1 exe=$2 res=$3
	/bin/mkdir -p "$res"; reports > "$res/reports.before"
	: > "$res/app.out"; : > "$res/app.err"; /bin/chmod 666 "$res/app.out" "$res/app.err"
	/bin/ps -axo comm= | /usr/bin/sort -u > "$res/procs.before"
	/bin/date '+%Y-%m-%d %H:%M:%S' > "$res/launch.time"
	# crash details: the runtime's symbolized backtrace, exception and abort message on the console; Rust panics
	# with a backtrace; every Objective-C exception thrown is named on stderr (logging only, no change in behaviour)
	asuser /usr/bin/open --env M27AOT_CRASH_DETAIL=1 --env RUST_BACKTRACE=1 --env OBJC_PRINT_EXCEPTIONS=YES --stdout "$res/app.out" --stderr "$res/app.err" "$app" > "$res/open.txt" 2>&1
	echo "open rc=$? $(/bin/cat "$res/open.txt" | /usr/bin/head -c 600)"; /bin/cat "$res/launch.time" ;;
probe)
	app=$1 exe=$2 res=$3 tag=$4; p=$(pids "$app" "$exe" | /usr/bin/tr '\n' ' ')
	{
		echo "tag $tag"; echo "pids $p"
		for i in $p; do /bin/ps -o pid=,stat=,time=,rss=,%cpu= -p "$i"; done | /usr/bin/sed 's/^/ps /'
		# apps that were not running at launch (a one-shot helper's effect, e.g. Terminal for cd to)
		/bin/ps -axo comm= | /usr/bin/sort -u | /usr/bin/comm -13 "$res/procs.before" - | /usr/bin/grep '\.app/Contents/MacOS/' | /usr/bin/sed 's/^/new /'
		# the app's windows (on screen or not), and permission/alert prompts of the system's agents on screen
		asuser /usr/bin/osascript -l JavaScript "$HERE/wins.js" 2>/dev/null | /usr/bin/awk -F'\t' -v p=" $p " '
			index(p, " " $1 " ") {print "win " $0; next}
			$6 == 1 && $2 ~ /^(UserNotificationCenter|universalAccessAuthWarn|CoreServicesUIAgent|SecurityAgent|tccd|coreautha)$/ {print "prompt " $0}'
	} > "$res/probe-$tag.txt" 2>&1
	/bin/cat "$res/probe-$tag.txt" ;;
grant)
	# TEST MACHINE ONLY (a deliberate relaxation, never on tester images): the privacy permissions apps commonly ask
	# for, granted to the bundle id up front so the app is tested doing its job. Rows as the 27 schema wants them:
	# client_type 0 (bundle id), auth_value 2 (allowed), auth_reason 4 (system set), csreq NULL.
	bid=$1; SDB="/Library/Application Support/com.apple.TCC/TCC.db"; UDB=$(userdb)
	for sv in kTCCServiceAccessibility kTCCServiceListenEvent kTCCServicePostEvent kTCCServiceScreenCapture; do
		/usr/bin/sqlite3 "$SDB" "insert or replace into access (service,client,client_type,auth_value,auth_reason,auth_version,flags) values ('$sv','$bid',0,2,4,1,0)" && echo "granted $sv"
	done
	if [ -n "$UDB" ] && [ -f "$UDB" ]; then
		for o in com.apple.systemevents com.apple.finder; do
			/usr/bin/sqlite3 "$UDB" "insert or replace into access (service,client,client_type,auth_value,auth_reason,auth_version,indirect_object_identifier_type,indirect_object_identifier,flags) values ('kTCCServiceAppleEvents','$bid',0,2,4,1,0,'$o',0)" && echo "granted kTCCServiceAppleEvents $o"
		done
	fi
	/usr/bin/killall tccd 2>/dev/null; /bin/sleep 1 ;;
tccrows)
	# what tccd holds for the app after the run (rows it added itself mean the app asked for that service)
	bid=$1
	for db in "/Library/Application Support/com.apple.TCC/TCC.db" "$(userdb)"; do
		[ -n "$db" ] && [ -f "$db" ] && /usr/bin/sqlite3 -separator ' ' "$db" "select 'tcc', service, auth_value, auth_reason, indirect_object_identifier, last_modified from access where client='$bid'"
	done ;;
machos)
	# every regular file of the installed bundle whose first bytes are Mach-O or fat magic: path, first 128 bytes
	# (hex, for the architectures), sha256. Links are not followed: what they point at is listed where it lives.
	/usr/bin/find "$1" -type f | while IFS= read -r f; do
		h=$(/usr/bin/head -c 128 "$f" | /usr/bin/od -An -tx1 | /usr/bin/tr -d ' \n')
		case $h in cffaedfe*|cefaedfe*|cafebabe*|cafebabf*|feedfacf*|feedface*)
			printf '%s\t%s\t%s\n' "${f#$1/}" "$h" "$(/usr/bin/openssl dgst -sha256 -r "$f" | /usr/bin/cut -d' ' -f1)" ;;
		esac
	done ;;
locked)
	# is the user's screen locked (screen saver / display sleep lock)? An app behind the lock screen gets no input
	asuser /usr/bin/osascript -l JavaScript -e 'ObjC.import("CoreGraphics"); var d = ObjC.castRefToObject($.CGSessionCopyCurrentDictionary()); var v = d.objectForKey("CGSSessionScreenIsLocked"); v.isNil() ? "unlocked" : (ObjC.unwrap(v) ? "locked" : "unlocked")' 2>&1 ;;
prep)
	# a test machine left alone must not lock or sleep: no display sleep, no screen saver, no password after it
	/usr/bin/pmset -a displaysleep 0 sleep 0 disksleep 0 > /dev/null 2>&1
	asuser /usr/bin/defaults -currentHost write com.apple.screensaver idleTime -int 0
	asuser /usr/bin/defaults write com.apple.screensaver askForPassword -int 0
	# TEST MACHINE ONLY: the window lister (osascript, wins.js) may read window titles, which need Screen Recording;
	# a title such as "System Permission Needed" then tells a stopped app (works once tccd can attribute, #230)
	/usr/bin/sqlite3 "/Library/Application Support/com.apple.TCC/TCC.db" "insert or replace into access (service,client,client_type,auth_value,auth_reason,auth_version,flags) values ('kTCCServiceScreenCapture','/usr/bin/osascript',1,2,4,1,0)" 2>/dev/null
	# no "quit unexpectedly" dialog over the next app's screenshots (the .ips reports are still written)
	asuser /usr/bin/defaults write com.apple.CrashReporter DialogType none
	echo "prep done" ;;
activate)
	# an app that does not answer Apple events would hold osascript for minutes: give it 4 s
	asuser /usr/bin/osascript -e "tell application id \"$1\" to activate" > /dev/null 2>&1 &
	k=$!; n=0; while [ $n -lt 4 ] && /bin/kill -0 $k 2>/dev/null; do /bin/sleep 1; n=$((n + 1)); done
	/bin/kill $k 2>/dev/null && echo "activate: no answer in 4 s" || echo "activate done" ;;
reopen)
	# a second open: an app without a window usually shows its main or settings window (applicationShouldHandleReopen)
	asuser /usr/bin/open "$1" 2>&1; echo "reopen rc=$?" ;;
quit)
	app=$1 exe=$2 bid=$3 res=$4
	[ -n "$(pids "$app" "$exe")" ] && asuser /usr/bin/osascript -e "tell application id \"$bid\" to quit" > /dev/null 2>&1 &
	n=0; while [ $n -lt 10 ] && [ -n "$(pids "$app" "$exe")" ]; do /bin/sleep 1; n=$((n + 1)); done
	left=$(pids "$app" "$exe"); [ -n "$left" ] && /bin/kill -9 $left
	echo "quit after ${n}s, killed: ${left:-none}" | /usr/bin/tee "$res/quit.txt"
	# helpers the app started from its bundle go too
	/bin/ps -axo pid=,comm= | /usr/bin/awk -v t="$app/" 'index($0, t) {print $1}' | /usr/bin/xargs /bin/kill -9 2>/dev/null
	/bin/sleep 3; reports > "$res/reports.after"
	# the app's own reports (any process from its bundle) are copied; system processes' new reports only listed
	procs=$(/usr/bin/find "$app/Contents" -path '*/MacOS/*' -type f -perm -u+x 2>/dev/null | /usr/bin/sed 's|.*/||' | /usr/bin/sort -u)
	/usr/bin/comm -13 "$res/reports.before" "$res/reports.after" | while read -r r; do
		p=$(echo "$r" | /usr/bin/sed -E 's/-[0-9]{4}-[0-9]{2}-[0-9]{2}-[0-9.]+\.ips$//')
		if echo "$procs" | /usr/bin/grep -qxF "$p"; then
			for d in $DR; do [ -f "$d/$r" ] && /bin/cp "$d/$r" "$res/"; done; echo "report $r"
		else echo "other $r"; fi
	done | /usr/bin/tee "$res/reports.new" ;;
logs)
	exe=$1 since=$2 res=$3
	set -- "$@" ""
	/usr/bin/log show --start "$since" --style compact \
		--predicate "process == \"$exe\" AND (messageType == error OR messageType == fault)" 2>&1 |
		/usr/bin/tail -n 400 | /usr/bin/cut -c1-400 > "$res/unified-errors.txt"
	/usr/bin/log show --start "$since" --style compact \
		--predicate "eventMessage CONTAINS[c] \"$exe\" AND (process == \"kernel\" OR process == \"amfid\" OR process == \"syspolicyd\" OR process == \"launchd\" OR process == \"runningboardd\")" 2>&1 |
		/usr/bin/tail -n 200 | /usr/bin/cut -c1-400 > "$res/unified-system.txt"
	# how the app's launchd job ended ("exited due to exit(0), ran for 89ms", "... SIGSEGV ..."); the job's label is
	# application.<bundle id>.<numbers>
	[ -n "${4:-}" ] && /usr/bin/log show --start "$since" --style compact \
		--predicate "process == \"launchd\" AND (eventMessage CONTAINS \"exited due to\" OR eventMessage CONTAINS \"spawned\")" 2>&1 |
		/usr/bin/grep -iF "application.$4." | /usr/bin/tail -n 20 | /usr/bin/cut -c1-400 > "$res/launchd-job.txt"
	# the app's requests to tccd (privacy permissions): tccd logs the sender's pid, the service name stays private
	pl=$( { /bin/cat "$res"/probe-*.txt 2>/dev/null | /usr/bin/sed -n 's/^pids //p'; /usr/bin/sed -n 's/.* \[\([0-9]*\)\]:\].*/\1/p' "$res/launchd-job.txt" 2>/dev/null; } | /usr/bin/tr ' ' '\n' | /usr/bin/grep -E '^[0-9]+$' | /usr/bin/sort -u | /usr/bin/tr '\n' '|' | /usr/bin/sed 's/|$//')
	if [ -n "$pl" ]; then
		/usr/bin/log show --start "$since" --style compact --predicate 'process == "tccd" AND eventMessage CONTAINS "REQUEST:"' 2>&1 |
			/usr/bin/grep -E "sender_pid=($pl)," | /usr/bin/cut -c1-300 > "$res/tcc-requests.txt"
	fi
	echo "logs: $(/usr/bin/wc -l < "$res/unified-errors.txt") app lines, $(/usr/bin/wc -l < "$res/unified-system.txt") system lines, $(/bin/cat "$res/tcc-requests.txt" 2>/dev/null | /usr/bin/wc -l) tcc requests" ;;
clean)
	app=$1 bid=$2 name=$3; L=$HOMEU/Library
	if [ -n "$bid" ]; then
		for db in "/Library/Application Support/com.apple.TCC/TCC.db" "$(userdb)"; do
			[ -n "$db" ] && [ -f "$db" ] && /usr/bin/sqlite3 "$db" "delete from access where client='$bid'"
		done
		/usr/bin/killall tccd 2>/dev/null
	fi
	/bin/rm -rf "$app"
	if [ -n "$bid" ]; then
		asuser /usr/bin/defaults delete "$bid" > /dev/null 2>&1
		/bin/rm -rf "$L/Preferences/$bid.plist" "$L/Containers/$bid" "$L/Caches/$bid" "$L/HTTPStorages/$bid" \
			"$L/WebKit/$bid" "$L/Saved Application State/$bid.savedState" "$L/Application Scripts/$bid" "$L/Logs/$bid"
	fi
	[ -n "$name" ] && /bin/rm -rf "$L/Application Support/$name" "$L/Caches/$name" "$L/Logs/$name"
	/usr/bin/killall -u "$UN" cfprefsd 2>/dev/null
	# apps a test may have brought up (Cmd+, with another app in front opens their settings)
	/usr/bin/killall "System Settings" Terminal TextEdit 2>/dev/null
	# dialogs left from this app (its crash dialog, a prompt): launchd starts UserNotificationCenter again on demand
	/usr/bin/killall UserNotificationCenter 2>/dev/null
	# an app that ran git (or another developer tool stub) brings up the Command Line Tools installer offer
	/usr/bin/killall "Install Command Line Developer Tools" 2>/dev/null
	echo "cleaned $app" ;;
*) echo "usage: at.sh install|launch|probe|quit|logs|clean ..." >&2; exit 2 ;;
esac
