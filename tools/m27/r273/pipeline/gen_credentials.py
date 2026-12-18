#!/usr/bin/env python3
"""Generate the target user's login credentials (replaces the fixed test user/password).

usage: gen_credentials.py OUTDIR [--user NAME] [--password PW]

Writes into OUTDIR:
  user          the short name (default: anathema)
  password      the password (random 16 chars unless --password is given), mode 600
  shd.b64       base64 of the ShadowHashData bplist (SALTED-SHA512-PBKDF2, the format loginwindow/opendirectoryd use)
  kcpassword    /etc/kcpassword for autologin (password XOR Apple's fixed key, padded to a multiple of 12); only a TEST
                build (M27_AUTOLOGIN=1) copies it into the payload, shipped builds never carry it
"""
import argparse, base64, hashlib, os, plistlib, secrets, string, sys

KC_KEY = bytes([0x7D, 0x89, 0x52, 0x23, 0xD2, 0xBC, 0xDD, 0xEA, 0xA3, 0xB9, 0x1F])
ITERATIONS = 45454  # what macOS itself picked for the test user


def kcpassword(pw: bytes) -> bytes:
    data = bytearray(pw)
    # pad with a terminating zero and then to the next multiple of 12, as macOS does
    data.append(0)
    while len(data) % 12:
        data.append(0)
    return bytes(b ^ KC_KEY[i % len(KC_KEY)] for i, b in enumerate(data))


def shadow_hash(pw: bytes) -> bytes:
    salt = secrets.token_bytes(32)
    dk = hashlib.pbkdf2_hmac('sha512', pw, salt, ITERATIONS, dklen=128)
    return plistlib.dumps({'SALTED-SHA512-PBKDF2': {'entropy': dk, 'iterations': ITERATIONS, 'salt': salt}},
                          fmt=plistlib.FMT_BINARY)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('outdir')
    ap.add_argument('--user', default='anathema')
    ap.add_argument('--password')
    a = ap.parse_args()
    if not a.user.isascii() or not a.user.replace('_', '').isalnum() or not a.user[0].isalpha() or len(a.user) > 31:
        sys.exit('user name must be ascii letters/digits/_ and start with a letter')
    pw = a.password
    if pw is None:
        alphabet = string.ascii_letters + string.digits
        pw = ''.join(secrets.choice(alphabet) for _ in range(16))
    os.makedirs(a.outdir, exist_ok=True)
    w = lambda n, d, m=0o600: (open(os.path.join(a.outdir, n), 'wb').write(d), os.chmod(os.path.join(a.outdir, n), m))
    w('user', a.user.encode() + b'\n', 0o644)
    w('password', pw.encode() + b'\n')
    w('shd.b64', base64.b64encode(shadow_hash(pw.encode())) + b'\n')
    w('kcpassword', kcpassword(pw.encode()))
    print(f'credentials for {a.user} written to {a.outdir} (password in {a.outdir}/password)')


if __name__ == '__main__':
    main()
