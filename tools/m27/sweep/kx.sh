ls -d /System/Library/Extensions/*DiskImage* /System/Library/Extensions/*Quarantine* 2>/dev/null
for k in /System/Library/Extensions/*DiskImage*.kext; do echo "== $k"; defaults read "$k/Contents/Info" CFBundleIdentifier; defaults read "$k/Contents/Info" OSBundleRequired; ls "$k/Contents/MacOS"; done
echo "== collections"; ls -la /System/Library/KernelCollections/ /Library/KernelCollections/ 2>/dev/null
kmutil inspect -B /System/Library/KernelCollections/BootKernelExtensions.kc 2>/dev/null | grep -ciE "kext|com\."
for c in /System/Library/KernelCollections/*.kc; do echo "$c: DiskImages=$(kmutil inspect -B "$c" 2>/dev/null | grep -ci diskimage) Quarantine=$(kmutil inspect -B "$c" 2>/dev/null | grep -ci quarantine)"; done
echo "== load"; kmutil load -b com.apple.driver.DiskImages 2>&1 | tail -4
kmutil load -p /System/Library/Extensions/AppleDiskImages2.kext 2>&1 | tail -4
log show --last 2m --style compact 2>/dev/null | grep -iE "diskimage|kernelmanagerd.*(error|fail)" | cut -c1-280 | tail -10
grep -aiE "DiskImages" /dev/null
