#!/usr/bin/env python3
"""Makes the release files of an installer image: the image, its .zst, the licence archive and SHA256SUMS.

  licence-archive.py --version X.Y.Z --base DIR --src REPO --bundle BUNDLE.tar.gz --br-out DIR --dist DIR --out DIR

--base    the unpacked licence archive of an earlier image: the sources and licence texts of the base system, the
          toolchain and the firmware, which change only with Buildroot
--src     the clean checkout the image was packed from
--bundle  the engine bundle it was packed from
--br-out  Buildroot's output folder
--dist    pack-from-bundle.sh's WORK/dist
--out     a folder that does not exist yet

What is taken from the checkout and the bundle replaces what the base has. It stops if the base does not fit the
image any more: another kernel or busybox configuration, a licence text that is on the stick and not in the archive,
a list of Rust crates that is not the checkout's, or a source that is missing.
"""
import argparse, hashlib, pathlib, re, shutil, subprocess, sys, tarfile, tomllib

a = argparse.ArgumentParser()
for name in ("version", "base", "src", "bundle", "br-out", "dist", "out"):
    a.add_argument("--" + name, required=True)
a = a.parse_args()
base, src, br, dist, out = (pathlib.Path(p).resolve() for p in (a.base, a.src, a.br_out, a.dist, a.out))


def need(ok, what):
    if not ok:
        sys.exit(f"licence-archive.py: {what}")


def sha(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while block := f.read(1 << 20):
            h.update(block)
    return h.hexdigest()


def git(*args):
    return subprocess.run(["git", "-C", str(src), *args], capture_output=True, text=True, check=True).stdout.strip()


need(re.fullmatch(r"\d+\.\d+\.\d+", a.version), "--version is X.Y.Z")
need(not git("status", "--porcelain"), f"{src} has changes")
need(not out.exists(), f"{out} exists")
head, branch = git("rev-parse", "HEAD"), git("rev-parse", "--abbrev-ref", "HEAD")
image = dist / "anathema-installer.img"
need(image.is_file(), f"no {image}")

tree = out / "licences"
shutil.copytree(base, tree, symlinks=True)

# what the base system was configured with, as the base has it: read before our own folder replaces it
settings_of = lambda f: (f / "board/linux.fragment", f / "board/linux-drivers.fragment", f / "board/busybox.fragment", *sorted(f.glob("configs/*")))
folder = tree / "buildroot/anathema-image-folder"
kept_settings = {p.relative_to(folder): p.read_bytes() for p in settings_of(folder)}

# our own image folder, as it is in the checkout
folder = tree / "buildroot/anathema-image-folder"
shutil.rmtree(folder)
shutil.copytree(src / "tools/m27/gui/image", folder, symlinks=True, ignore=shutil.ignore_patterns("__pycache__"))

# the notices that came with the engine, as this bundle ships them
notices = tree / "engine-bundle-notices"
shutil.rmtree(notices)
notices.mkdir()
with tarfile.open(a.bundle) as t:
    for m in t:
        parts = m.name.split("/")[1:]
        if m.isfile() and (parts == ["BUILD-INFO.txt"] or (len(parts) == 2 and parts[0] == "LICENSES")):
            (notices / parts[-1]).write_bytes(t.extractfile(m).read())
need((notices / "BUILD-INFO.txt").is_file(), "the bundle has no BUILD-INFO.txt")

for name in ("LICENSE", "THIRD_PARTY.md", "THIRD_PARTY_CRATES.txt"):
    shutil.copyfile(src / name, tree / "rust" / name)
crates = (src / "THIRD_PARTY_CRATES.txt").read_bytes()
for f in tree.rglob("THIRD_PARTY_CRATES.txt"):
    need(f.read_bytes() == crates, f"{f.relative_to(tree)} is not the checkout's list (make the bundle again with engine-bundle.sh)")

# the MPL crate's own source, in the version that was compiled
for lock in ("tools/m27/gui/Cargo.lock", "tools/m27/gui/stub/Cargo.lock", "tools/m27/gui/chooser/Cargo.lock"):
    for p in tomllib.loads((src / lock).read_text()).get("package", []):
        if p["name"] == "ucs2":
            need((tree / "rust" / f"ucs2-{p['version']}.crate").is_file(), f"rust/ has no source of ucs2 {p['version']} ({lock})")

# the base system's configuration: the built one where the output folder still has it, else what it was made from
built = [(kept, list(br.glob(pattern))) for kept, pattern in (("kernel/config", "build/linux-[0-9]*/.config"), ("kernel/busybox-config", "build/busybox-*/.config"))]
if all(len(found) == 1 for _, found in built):
    lines = lambda p: [l for l in p.read_text().splitlines() if l.startswith("CONFIG_")]
    for kept, found in built:
        need(lines(found[0]) == lines(tree / kept), f"{kept} of the base is not what this image was built with")
else:
    now = {p.relative_to(folder): p.read_bytes() for p in settings_of(folder)}
    need(now == kept_settings, "the kernel, busybox or Buildroot settings differ from the base's, and the output folder has no built configuration to compare")
    print("no built configuration in the output folder: the settings it is made from are the base's")

readme = tree / "README.txt"
text, n = re.subn(r"\b[0-9a-f]{40} \(branch [^)]*\)", f"{head} (branch {branch})", readme.read_text())
need(n == 1, "README.txt does not name one commit")
readme.write_text(text)

# every text the stick carries is in the archive too
listed = (dist / "stick-files.txt").read_text().splitlines()
on_stick = {l.split("/LICENSES/")[1] for l in listed if "/LICENSES/" in l and not l.endswith("/")}
here = {f.name for d in ("stick-licenses", "firmware/licenses") for f in (tree / d).rglob("*") if f.is_file()}
need(on_stick and on_stick <= here, f"on the stick and not in the archive: {sorted(on_stick - here)}")
need({f.name for f in (tree / "stick-licenses").iterdir()} <= on_stick, "a text of stick-licenses/ is not on the stick")

stem = f"anathema-online-installer-{a.version}"
raw = out / f"{stem}-x86_64.img"
shutil.copyfile(image, raw)
zst = out / f"{raw.name}.zst"
subprocess.run(["zstd", "-19", "-T2", "-q", str(raw), "-o", str(zst)], check=True)
check = subprocess.Popen(["zstd", "-dcq", str(zst)], stdout=subprocess.PIPE)
need(hashlib.file_digest(check.stdout, "sha256").hexdigest() == sha(raw) and check.wait() == 0, "the .zst does not unpack to the image")
archive = out / f"{stem}-licenses.tar.zst"
with open(archive, "wb") as f:
    tar = subprocess.Popen(["tar", "--owner=0", "--group=0", "--numeric-owner", "--sort=name", "-cf", "-", "-C", str(tree), "."], stdout=subprocess.PIPE)
    packed = subprocess.run(["zstd", "-19", "-T2", "-q"], stdin=tar.stdout, stdout=f)
need(tar.wait() == 0 and packed.returncode == 0, "packing the archive failed")
(out / "SHA256SUMS").write_text("".join(f"{sha(p)}  {p.name}\n" for p in (raw, zst, archive)))
print((out / "SHA256SUMS").read_text(), end="")
