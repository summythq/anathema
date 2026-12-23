#!/bin/sh
# host test of anathema-wifi with a stand-in sysctl
set -e
here=$(cd "$(dirname "$0")" && pwd)
t=$(mktemp -d); trap 'rm -rf "$t"' EXIT
printf '#!/bin/sh\nfor a in "$@"; do echo "[$a]"; done >> "%s/calls"\n' "$t" > "$t/sysctl"; chmod +x "$t/sysctl"
run() { ANWIFI_CONF=$t/d/wifi.conf ANWIFI_SYSCTL=$t/sysctl ANWIFI_TRIES=2 sh "$here/anathema-wifi" "$@"; }
run; [ ! -e "$t/calls" ]                                   # nothing saved: nothing done
printf 'My Network\np a$$ \\w=x \n' | run save > "$t/out"
[ "$(stat -c %a "$t/d/wifi.conf")" = 600 ]
grep -qF '[net.anxwifi.psk=p a$$ \w=x ]' "$t/calls" || { cat "$t/calls"; exit 1; }
grep -qF '[net.anxwifi.ssid=My Network]' "$t/calls"
! grep -qF 'p a$$' "$t/out"                                # the password is not echoed or logged
printf 'Open\n\n' | run save >/dev/null; : > "$t/calls"; run >/dev/null
grep -qF '[net.anxwifi.ssid=Open]' "$t/calls"; ! grep -q psk "$t/calls"
run forget; [ ! -e "$t/d/wifi.conf" ]
echo "anathema-wifi: ok"
