for a in Freeform Podcasts; do echo "== $a"; ls -la /System/Applications/$a.app/Contents/Frameworks; done
echo == all broken symlinks in app bundles
find /System/Applications /Applications/Safari.app -type l ! -exec test -e {} \; -print 2>/dev/null | head -20
find /System -xdev \( -name "TSFeatureFlags*" -o -name "PodcastsSiriDonation*" \) 2>/dev/null | head
