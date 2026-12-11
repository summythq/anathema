#!/bin/sh
# 27.3 root: init_featureflags (Tahoe stand-in) aborts and launchd panics on it ("init_featureflags[16] exited --
# exit reason namespace 2 subcode 0x6"). Same wrapper as the 27.2.1 root: run it, log the status, exit 0.
MP=$1
F="$MP/usr/libexec/init_featureflags"
if [ ! -f "$F.tahoe" ]; then /bin/mv "$F" "$F.tahoe"; fi
/bin/cat > "$F" <<'W'
#!/bin/sh
/usr/libexec/init_featureflags.tahoe "$@"
echo "m27: init_featureflags exited $? (ignored)" > /dev/console
exit 0
W
/usr/sbin/chown root:wheel "$F" && /bin/chmod 755 "$F"
/bin/ls -la "$F" "$F.tahoe"
echo "fix273c done"
