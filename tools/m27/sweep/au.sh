# guest, root: which system call fails with EINVAL when Archive Utility unpacks
pkill -x "Archive Utility"; rm -rf /tmp/ztest2; mkdir /tmp/ztest2; cd /tmp/ztest2; echo hi > a.txt; zip -q z.zip a.txt; rm a.txt; chown -R ada /tmp/ztest2
( fs_usage -w -t 45 "Archive Utility" > /tmp/fsu.txt 2>&1 & )
sleep 3; launchctl asuser 501 sudo -u ada open /tmp/ztest2/z.zip; sleep 47
grep -E "\[ *22\]" /tmp/fsu.txt | awk '{$1=""; print}' | cut -c1-240 | head -12; wc -l /tmp/fsu.txt; ls /tmp/ztest2; pkill -x "Archive Utility"
