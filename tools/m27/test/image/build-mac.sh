#!/bin/bash
# Step 2 of make-image.sh, on a Mac with the command line tools: the kexts and m27aot's runtime objects from a clean
# checkout. build-mac.sh OUT     copy OUT to W/from-mac on the Linux host
set -euo pipefail
export PATH=$HOME/.cargo/bin:$PATH M27AOT_X86_FMA=0
src=$(cd "$(dirname "$0")/../../../.." && pwd)
mkdir -p "$1"; out=$(cd "$1" && pwd)
# Apple's public root certificates, which AnathemaAMFI's build pins by hash, taken from this Mac's own keychain
mkdir -p "$out.roots"
python3 - "$out.roots" <<'PY'
import base64, hashlib, re, subprocess, sys
pem = subprocess.run(["security", "find-certificate", "-a", "-p", "/System/Library/Keychains/SystemRootCertificates.keychain"],
                     capture_output=True, text=True, timeout=60, check=True).stdout
want = {"b0b1730ecbc7ff4505142c49f1295e6eda6bcaed7e2c68c5be91b5a11001f024": "AppleIncRootCertificate.cer",
        "c2b9b042dd57830e7d117dac55ac8ae19407d38e41d88f3215bc3a890444a050": "AppleRootCA-G2.cer",
        "63343abfb89a6a03ebb57e9b3f5fa7be7c4f5c756f3017b3a8c488c3653e9179": "AppleRootCA-G3.cer"}
for m in re.findall(r"-----BEGIN CERTIFICATE-----(.*?)-----END CERTIFICATE-----", pem, re.S):
    d = base64.b64decode(m)
    n = want.pop(hashlib.sha256(d).hexdigest(), None)
    if n:
        open(f"{sys.argv[1]}/{n}", "wb").write(d)
if want:
    sys.exit(f"not in the keychain: {', '.join(want.values())}")
PY
export ANX_APPLE_ROOTS=$out.roots
for k in Accel ACPIPlatform AMFI FB HDA RE EM IGC USBMap; do
	n=Anathema$k
	(cd "$src/tools/m27/kext/$n" && nice bash build.sh)
	rm -rf "$out/$n.kext"
	cp -R "$(find "$src/tools/m27/kext/$n" -maxdepth 3 -type d -name $n.kext | head -1)" "$out/"
done
nice bash "$src/tools/m27/rt-manifest.sh" "$out/rt"
echo MAC-DONE
