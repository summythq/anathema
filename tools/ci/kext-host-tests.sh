#!/bin/bash
# Every host test of our kexts, with the address and undefined behaviour sanitizers. No kernel headers, no Apple
# files. A sanitizer finding fails the run.
#   tools/ci/kext-host-tests.sh      (CXX, CC: the compilers, default clang++ and cc)
set -euo pipefail
K=$(cd "$(dirname "$0")/../m27/kext" && pwd)
[ -f "$K/README.md" ] || { echo "The drivers are missing (tools/m27/kext is empty). Run: git submodule update --init" >&2; exit 1; }
T=$(mktemp -d); trap 'rm -rf "$T"' EXIT
CXX=${CXX:-clang++}
SAN="-fsanitize=address,undefined -fno-sanitize-recover=all -g"
export UBSAN_OPTIONS=print_stacktrace=1

# one file, one program: folder, source, more compiler flags
one() {
  echo "== $1/$2"
  (cd "$K/$1" && $CXX -std=gnu++17 -Wall -Wextra -Werror "${@:3}" -pthread $SAN -o "$T/t" "$2")
  "$T/t"
}

# the two copies of the display pipe's contract (AnathemaFB is built from its folder alone)
cmp "$K/AnathemaAccel/AnaScanout.h" "$K/AnathemaFB/AnaScanout.h"

one AnathemaPS2 test.cpp
# the Wi-Fi driver's off switch (boot argument anx_off)
one shared tests/anx_off_test.cpp
one AnathemaFB test.cpp
one AnathemaFB busymarks_test.cpp
one AnathemaFB guest_account_test.cpp
one AnathemaAccel test.cpp
one AnathemaAMDGPIO test.cpp
one AnathemaCPPC test.cpp
one AnathemaHWP test.cpp
one AnathemaFBMem test.cpp
one AnathemaDriveGuard test.cpp
one AnathemaI2CHID test.cpp -Wno-missing-field-initializers
one AnathemaPlatform test.cpp
one AnathemaPlatform test_lpit.cpp
one AnathemaPlatform test_standby.cpp
one AnathemaUSBConsole test.cpp
one AnathemaURE test.cpp
one AnathemaACPIPlatform tests/ranges_test.cpp
one AnathemaACPIPlatform tests/irq_test.cpp
one AnathemaACPIPlatform tests/wake_route_test.cpp -isystem acpica/include
one AnathemaACPIPlatform tests/usb_power_test.cpp
one AnathemaACPIPlatform tests/lynx_gpu_test.cpp

echo "== AnathemaACPIPlatform/ssealign/tests/run.sh"
bash "$K/AnathemaACPIPlatform/ssealign/tests/run.sh" 5000 30
echo "== AnathemaAMFI/tests/run.sh"
ANX_SANITIZE=1 bash "$K/AnathemaAMFI/tests/run.sh"
echo "== AnathemaSandbox/tests/run.sh"
ANX_SANITIZE=1 bash "$K/AnathemaSandbox/tests/run.sh"
echo "== AnathemaHDA/test/run.sh"
# clang: gcc does not take a cast as a case label, which OpenBSD's azalia has
CC=clang bash "$K/AnathemaHDA/test/run.sh" >/dev/null
echo "ok"
echo "== AnathemaWiFi/test/run.sh"
bash "$K/AnathemaWiFi/test/run.sh"
echo "== shared/tests/run.sh"
CC=clang bash "$K/shared/tests/run.sh"
echo "all kext host tests passed"
