#!/usr/bin/env python3
"""Fetch a macOS full installer's SharedSupport.dmg from Apple's own software update servers, after showing
Apple's software license agreement and getting the user's explicit acceptance.

usage: fetch_apple.py BUILD --dest DIR [--lang en] [--license-only] [--accept-license]

  BUILD   25G342 (macOS Tahoe 26.7.3, public catalog) or M27_BUILD in builds.conf (macOS 27.3, public catalog)

Steps (all from swscan.apple.com / swcdn.apple.com, no login):
  1. the software update catalog -> the product whose distribution file names BUILD -> its InstallAssistant.pkg URL
  2. only the pkg's small `Payload` member (the installer app, ~13-18 MB) -> the app's License.html for --lang
  3. the license is shown (in $PAGER, or printed) and the user must type AGREE; anything else stops here and
     nothing else is downloaded
  4. only then SharedSupport.dmg (the pkg's byte range, 18+ GB, resumable) -> DIR/SharedSupport.dmg

DIR/license/ keeps the license text and an acceptance record (build, sha256 of the text, UTC time).
--accept-license skips the prompt for unattended runs: pass it only if the user already read and accepted this
exact license (its sha256 is printed and recorded). Runs anywhere with python3 and curl (no Mac needed).
"""
import argparse, datetime, gzip, hashlib, html, io, lzma, os, plistlib, re, struct, subprocess, sys, tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import builds  # noqa: E402
import xar_member  # noqa: E402

CAT = 'https://swscan.apple.com/content/catalogs/others/index-{}-15-14-13-12-10.16-10.15-10.14-10.13-10.12-10.11-' \
      '10.10-10.9-mountainlion-lion-snowleopard-leopard.merged-1.sucatalog.gz'
CATALOGS = {'public': CAT.format('27-26'), 'beta': CAT.format('27beta-27-26')}
KNOWN = {'25G342': ['public'], builds.M27_BUILD: ['public']}


def curl(url, *extra):
    r = subprocess.run(['curl', '-sfL', '--retry', '5', *extra, url], capture_output=True)
    if r.returncode:
        sys.exit(f'download failed ({r.returncode}): {url}')
    return r.stdout


def find_product(build):
    for name in KNOWN.get(build, ['public', 'beta']):
        print(f'catalog: {name}', file=sys.stderr)
        raw = curl(CATALOGS[name])
        cat = plistlib.loads(gzip.decompress(raw) if raw[:2] == b'\x1f\x8b' else raw)
        for pid, p in cat.get('Products', {}).items():
            pkgs = [x['URL'] for x in p.get('Packages', []) if x.get('URL', '').endswith('/InstallAssistant.pkg')]
            dist = p.get('Distributions', {}).get('English') or next(iter(p.get('Distributions', {}).values()), None)
            if not pkgs or not dist:
                continue
            d = curl(dist).decode('utf-8', 'replace')
            m = re.search(r'<key>BUILD</key>\s*<string>([^<]+)</string>', d)
            if m and m.group(1) == build:
                t = re.search(r'<title>([^<]+)</title>', d)
                v = re.search(r'<key>VERSION</key>\s*<string>([^<]+)</string>', d)
                return pid, pkgs[0], (t.group(1) if t else '?'), (v.group(1) if v else '?')
    sys.exit(f'build {build} not found in Apple\'s catalogs')


def pbzx(data):
    if data[:4] != b'pbzx':
        sys.exit('Payload: not pbzx')
    f, out = io.BytesIO(data[12:]), bytearray()
    while True:
        h = f.read(16)
        if len(h) < 16:
            return bytes(out)
        _flags, size = struct.unpack('>QQ', h)
        c = f.read(size)
        out += lzma.decompress(c) if c[:6] == b'\xfd7zXZ\x00' else c


def cpio_files(data):
    """odc ('070707') cpio, as pkg Payloads use."""
    i = 0
    while i + 76 <= len(data):
        if data[i:i + 6] != b'070707':
            sys.exit(f'Payload: bad cpio header at {i}')
        namesize, filesize = int(data[i + 59:i + 65], 8), int(data[i + 65:i + 76], 8)
        name = data[i + 76:i + 76 + namesize - 1].decode('utf-8', 'replace')
        body = i + 76 + namesize
        if name == 'TRAILER!!!':
            return
        yield name, data[body:body + filesize]
        i = body + filesize


def html_text(h):
    h = re.sub(r'(?is)<(script|style|head).*?</\1>', '', h)
    h = re.sub(r'(?i)<br\s*/?>|</p>|</div>|</h\d>|</li>|</tr>', '\n', h)
    t = html.unescape(re.sub(r'<[^>]+>', '', h))
    t = re.sub(r'[ \t\r\f\v]+', ' ', t)
    return re.sub(r'\n\s*\n\s*\n+', '\n\n', '\n'.join(s.strip() for s in t.split('\n'))).strip() + '\n'


def license_text(pkg, lang):
    off, size, enc = xar_member.locate(pkg, 'Payload')
    print(f'installer app (Payload): {size / 1e6:.1f} MB', file=sys.stderr)
    data = curl(pkg, '-r', f'{off}-{off + size - 1}')
    if len(data) != size:
        sys.exit('Payload: short download')
    files = dict(cpio_files(pbzx(data)))
    want = [f'/Contents/Resources/{lang}.lproj/License.html', f'/Contents/Resources/{lang}.lproj/License.rtf']
    for w in want:
        for n, b in files.items():
            if n.endswith(w) and '.app/' in n and n.count('.app/') == 1:
                return html_text(b.decode('utf-8', 'replace')) if w.endswith('.html') else b.decode('utf-8', 'replace'), n
    langs = sorted({m.group(1) for n in files for m in [re.search(r'/Resources/([^/]+)\.lproj/License\.', n)] if m})
    sys.exit(f'no License for language {lang!r} in the installer (has: {", ".join(langs)})')


def main():
    a = argparse.ArgumentParser()
    a.add_argument('build')
    a.add_argument('--dest', required=True)
    a.add_argument('--lang', default='en')
    a.add_argument('--license-only', action='store_true')
    a.add_argument('--accept-license', action='store_true')
    o = a.parse_args()
    os.makedirs(os.path.join(o.dest, 'license'), exist_ok=True)
    pid, pkg, title, ver = find_product(o.build)
    print(f'{title} {ver} ({o.build}), Apple product {pid}', file=sys.stderr)
    text, member = license_text(pkg, o.lang)
    digest = hashlib.sha256(text.encode()).hexdigest()
    lic = os.path.join(o.dest, 'license', f'{o.build}-License.txt')
    with open(lic, 'w') as f:
        f.write(text)
    if o.license_only:
        print(lic)
        return
    if o.accept_license:
        print(f'license {digest[:16]} accepted with --accept-license', file=sys.stderr)
    else:
        if not sys.stdin.isatty():
            sys.exit(f'Apple\'s license must be accepted interactively (it is in {lic}); run in a terminal, '
                     'or pass --accept-license after reading it')
        pager = os.environ.get('PAGER', 'less')
        try:
            subprocess.run([pager, lic], check=False)
        except FileNotFoundError:
            print(text)
        print(f'\nThat is Apple\'s software license agreement for {title} {ver} ({lic}).')
        print('Downloading this macOS installer requires that you accept it.')
        if input('Type AGREE to accept it and start the download, anything else to stop: ').strip() != 'AGREE':
            sys.exit('not accepted: nothing was downloaded')
    with open(os.path.join(o.dest, 'license', f'{o.build}-accepted.txt'), 'w') as f:
        f.write(f'build {o.build}\nproduct {pid}\nlicense {member}\nsha256 {digest}\n'
                f'accepted {datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds")}\n')
    dmg = os.path.join(o.dest, 'SharedSupport.dmg')
    r = subprocess.run([sys.executable, os.path.join(HERE, 'xar_member.py'), pkg, 'SharedSupport.dmg', '--out', dmg])
    if r.returncode:
        sys.exit('SharedSupport.dmg download failed (rerun to resume)')
    print(dmg)


if __name__ == '__main__':
    main()
