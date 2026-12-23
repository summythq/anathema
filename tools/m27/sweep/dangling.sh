# frameworks inside app bundles whose binary is gone (system frameworks live in the dyld cache and are not counted)
find /System/Applications /System/Library/CoreServices /Applications/Safari.app -path "*.app/*" -type l -path "*.framework/*" ! -exec test -e {} \; -print 2>/dev/null > /tmp/dangling.txt
wc -l < /tmp/dangling.txt
sed -E 's#(/[^/]+\.app)/.*#\1#' /tmp/dangling.txt | sort | uniq -c
