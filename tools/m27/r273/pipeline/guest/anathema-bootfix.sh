#!/bin/sh
# anathema-bootfix: run by com.anathema.bootfix (root) at boot and when loginwindow's preferences change.
PATH=/usr/bin:/bin:/usr/sbin:/sbin
say() { echo "anathema-bootfix: $*" > /dev/console; }

# 1. Test builds with autologin only: never come up locked. loginwindow notes a locked screen in this key and locks
#    the auto-login session of every later boot ("loginUserIsAutoLoginUser ... screenWasLocked"). A machine without an
#    auto-login user (every shipped build) is left alone: its lock screen and login window stay as Apple has them.
P=/Library/Preferences/com.apple.loginwindow
defaults read $P autoLoginUser >/dev/null 2>&1 &&
[ "$(defaults read $P autoLoginUserScreenLocked 2>/dev/null)" = 1 ] && {
	defaults write $P autoLoginUserScreenLocked -bool false; say "cleared autoLoginUserScreenLocked"; }

# the rest once per boot
[ -e /var/run/anathema-bootfix.done ] && exit 0

# 2. No display, disk or system sleep by itself: the idle lock starts from them. Asked for (pmset sleepnow, the menu)
#    system sleep works where the drivers do. The kernel refuses it until it is told that the system has booted, which
#    loginwindow does; a headless machine has none.
pmset -a displaysleep 0 disksleep 0 sleep 0 >/dev/null 2>&1
launchctl print system/com.apple.loginwindow >/dev/null 2>&1 || pmset boot >/dev/null 2>&1

# 3. dyld looks for the x86_64 shared cache where a real 27 keeps it and prints "open() failed due to 2" at every
#    program start before it falls back to /System/Library/dyld.
L=/System/Cryptexes/Rosetta/System/Library
[ -e $L/dyld ] || { mkdir -p $L && ln -s /System/Library/dyld $L/dyld && say "linked $L/dyld"; }

# 4. The Data volume, if the boot task did not mount it (see anathema-datavol).
n=0; until diskutil list >/dev/null 2>&1 || [ $n -ge 60 ]; do n=$((n+1)); sleep 1; done
/usr/local/sbin/anathema-datavol
: > /var/run/anathema-bootfix.done

# 5. Bluetooth. The image ships with bluetoothd switched off (its plist renamed to .off: a machine with no controller hangs
#    the session on it). When the stick carries the Bluetooth driver (boot-arg anbt=1 or 2, AnathemaBT) bluetoothd is loaded
#    here, once the USB controller has shown up, so Settings can list it with no command typed. Nothing happens without anbt.
case "$(sysctl -n kern.bootargs 2>/dev/null)" in
*anbt=1*|*anbt=2*)
	B=/System/Library/LaunchDaemons/com.apple.bluetoothd.plist
	if ! launchctl print system/com.apple.bluetoothd >/dev/null 2>&1; then
		[ -e $B ] || B=$B.off
		if [ -e $B ]; then
			# AnathemaBT loads the firmware about 20 s into the boot; wait (at most 2 minutes) for the controller to be there
			n=0; until ioreg -p IOUSB -l 2>/dev/null | grep -q '"idProduct" = 13832\|"idProduct" = 31010' || [ $n -ge 120 ]; do n=$((n+1)); sleep 1; done
			# launchd refuses a path that does not end in .plist (error 108, Invalid path), so the renamed .off file is
			# loaded from a copy with the right name
			# BlueTool's boot script (what bluetoothd's "Booting chipset" asks for) starts with updateFirmwareInSerialFlash: a USB DFU
			# detach meant for Apple's own chip, which this MediaTek one answers with 0xE000404F, and the script ends with result 3.
			# BlueTool skips that step when /etc/bluetool/SkipBluetoothAutomaticFirmwareUpdate exists (its string "No Bluetooth
			# automatic firmware update file"); AnathemaBT has already put the firmware in.
			mkdir -p /etc/bluetool && : > /etc/bluetool/SkipBluetoothAutomaticFirmwareUpdate && say "BlueTool: firmware update skip file in place"
			P=/var/run/com.apple.bluetoothd.plist
			cp $B $P && chmod 644 $P
			if launchctl bootstrap system $P >/dev/null 2>&1 || launchctl load -w $P >/dev/null 2>&1; then
				say "bluetoothd loaded from $B (anbt on the command line)"
			else
				say "bluetoothd did not load from $P"
			fi
			# what bluetoothd found, a little later, for the next log pull
			sleep 20
			{
				echo "== bluetooth state $(date)"
				TP=$(pgrep -x BlueTool | head -1)
				echo "== BlueTool pid $TP (bluetoothd's chipset boot asks it; it exits after 30 s)"
				[ -n "$TP" ] && sample "$TP" 3 -file /var/log/anathema-bluetool-sample.txt >/dev/null 2>&1
				[ -f /var/log/anathema-bluetool-sample.txt ] && grep -v "^ *[0-9]* *0x\|Binary Images\|^ *0x" /var/log/anathema-bluetool-sample.txt | head -90
				log show --last 10m --style compact --info --debug --predicate 'process == "BlueTool"' 2>&1 | tail -150
				echo "== usb device name in the registry"; ioreg -p IOUSB -l -w0 2>&1 | grep -i "Bluetooth USB Host\|Wireless_Device" | head
				ioreg -r -d1 -c IOPlatformExpertDevice 2>&1 | grep -i "board-id\|\"model\""
				ioreg -p IOUSB -l -w0 2>&1 | grep -i -B3 -A14 "13832" | head -50
				ioreg -l -w0 2>&1 | grep -i "IOBluetoothHCIController\|BluetoothHost" | head -10
				log show --last 3m --style compact --predicate 'process == "bluetoothd"' 2>&1 | tail -120
				echo "== bluetoothd, everything about the transport and controller since boot (filtered)"
				log show --last 10m --style compact --info --debug --predicate 'process == "bluetoothd"' 2>&1 | grep -i "usb\|transport\|dongle\|hci\|controller\|firmware\|reset\|timeout\|chip\|fail\|reject\|unsupported\|not found\|board" | grep -v "XPC message\|SecItem\|securityd" | head -150
				BP=$(pgrep -x bluetoothd | head -1)
				echo "== bluetoothd pid $BP: where its threads wait (sample, 3 s)"
				[ -n "$BP" ] && sample "$BP" 3 -file /var/log/anathema-bluetoothd-sample.txt >/dev/null 2>&1
				[ -f /var/log/anathema-bluetoothd-sample.txt ] && grep -n "Thread_\|Thread \|mach_msg\|semaphore\|__psynch\|IOKit\|USB\|Wi[Ff]i\|WiFi\|Coex\|Chipset\|Boot\|HciIfc" /var/log/anathema-bluetoothd-sample.txt | cut -c1-200 | head -120
				echo "== spindump bluetoothd (what each thread is blocked on, with the xpc service names)"
				[ -n "$BP" ] && spindump "$BP" 2 -file /var/log/anathema-bluetoothd-spindump.txt >/dev/null 2>&1
				echo "== launchd view of the bluetooth services"; launchctl print system 2>&1 | grep -i "bluetooth\|coex\|wifi\|80211" | head -30
				echo "== usb ids now in the registry (idProduct 31010 = 0x7922 means the spoof is in)"
				ioreg -p IOUSB -l -w0 2>&1 | grep -i "Wireless_Device\|\"idVendor\"\|\"idProduct\"" | head -20
				echo "== wifi interface present?"; ifconfig -l 2>&1; ioreg -l -w0 2>&1 | grep -ci "IO80211\|AppleBCMWLAN\|AnathemaWiFi"
				echo "== usb interfaces under 13d3:3608"
				ioreg -p IOUSB -l -w0 2>&1 | grep -i -A60 "Wireless_Device" | grep -i "+-o\|bInterface\|IOClass\|IOUserClient\|UserClient\|bConfigurationValue\|bNumEndpoints" | head -40
				echo "== kernel messages naming bluetooth or the usb device"
				log show --last 10m --style compact --predicate 'process == "kernel" AND (eventMessage CONTAINS[c] "bluetooth" OR eventMessage CONTAINS[c] "Wireless_Device" OR eventMessage CONTAINS[c] "AnathemaBT")' 2>&1 | tail -40
			} >> /var/log/anathema-bootfix.log 2>&1
			echo "bluetoothd: from $B via $P, launchctl print: $(launchctl print system/com.apple.bluetoothd 2>&1 | head -1)" >> /var/log/anathema-bootfix.log
		else
			say "anbt set but no bluetoothd plist found"
		fi
	fi;;
esac
