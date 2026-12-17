#!/usr/bin/env python3
"""Assemble the Windows core bundle (anathema-beta1-windows-x86_64.tar.gz) for the native Windows installer.

The installer runs anathema-core.exe directly, no WSL. The bundle holds:
  anathema-beta1/anathema-core.exe          cargo build --locked --release -p anathema-core --target x86_64-pc-windows-msvc
  anathema-beta1/assets/m27aot.exe          the same for tools/m27/aot
  anathema-beta1/assets/clang/              clang.exe, its own headers and LLVM's license, from LLVM's official
                                            release archive (pinned below by version and SHA-256)
  anathema-beta1/assets/rt, *.kext, BOOTX64.EFI, M27Installer.app, Anathema.app
                                            taken unchanged from the Linux bundle of the same commit: they are
                                            Mach-O and UEFI files, the same on every host
Only clang.exe is taken from LLVM: m27aot's generated C needs the compiler and its own headers, nothing else
(objects are merged in memory, there is no linker step).

The tarball is reproducible (sorted names, fixed times and owners, gzip without a time stamp), so two runs on the
same inputs give the same SHA-256, which the bridge pins.

usage: windows-bundle.py --linux-bundle anathema-beta1-linux-x86_64.tar.gz --core anathema-core.exe
                         --m27aot m27aot.exe --out DIR [--llvm-archive PATH]
Needs zstd on PATH (LLVM's archive is zstd with a 1 GiB window).
"""
import argparse
import gzip
import hashlib
import io
import os
import subprocess
import sys
import tarfile
import urllib.request

LLVM_VERSION = "23.1.5"
LLVM_NAME = f"clang+llvm-{LLVM_VERSION}-x86_64-pc-windows-msvc"
LLVM_URL = f"https://github.com/llvm/llvm-project/releases/download/llvmorg-{LLVM_VERSION}/{LLVM_NAME}.tar.zst"
LLVM_SHA256 = "b2be33385ddc86e83511417a060de927ae8b09d1f3017cc3cdce5c73cd5029d7"
CLANG_MAJOR = LLVM_VERSION.split(".")[0]

TOP = "anathema-beta1"
# from the Linux bundle: everything under assets/ except the Linux m27aot
SKIP_FROM_LINUX = {f"{TOP}/assets/m27aot", f"{TOP}/anathema-core", f"{TOP}/BUILD-INFO.txt"}


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def llvm_members(archive):
    """clang.exe, lib/clang/N/include/** and LICENSE.TXT from LLVM's archive, as (name in bundle, bytes, mode)."""
    want_inc = f"{LLVM_NAME}/lib/clang/{CLANG_MAJOR}/include/"
    zstd = subprocess.Popen(["zstd", "-dc", "--long=31", archive], stdout=subprocess.PIPE)
    out = []
    with tarfile.open(fileobj=zstd.stdout, mode="r|") as t:
        for m in t:
            if not m.isfile():
                continue
            if m.name == f"{LLVM_NAME}/bin/clang.exe":
                dest, mode = "clang/bin/clang.exe", 0o755
            elif m.name.startswith(want_inc):
                dest, mode = f"clang/lib/clang/{CLANG_MAJOR}/include/" + m.name[len(want_inc):], 0o644
            elif m.name == f"{LLVM_NAME}/LICENSE.TXT":
                dest, mode = "clang/LICENSE.TXT", 0o644
            else:
                continue
            out.append((f"{TOP}/assets/{dest}", t.extractfile(m).read(), mode))
    if zstd.wait() != 0:
        sys.exit("zstd failed on the LLVM archive")
    names = {n for n, _, _ in out}
    for need in ("clang/bin/clang.exe", f"clang/lib/clang/{CLANG_MAJOR}/include/stdint.h", f"clang/lib/clang/{CLANG_MAJOR}/include/stddef.h"):
        if f"{TOP}/assets/{need}" not in names:
            sys.exit(f"the LLVM archive has no {need}")
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--linux-bundle", required=True)
    ap.add_argument("--core", required=True)
    ap.add_argument("--m27aot", required=True)
    ap.add_argument("--out", required=True)
    ap.add_argument("--llvm-archive", help="a local copy of the pinned LLVM archive (otherwise it is downloaded)")
    ap.add_argument("--info", help="extra text for BUILD-INFO.txt (commit, toolchains)")
    a = ap.parse_args()

    os.makedirs(a.out, exist_ok=True)
    llvm = a.llvm_archive or os.path.join(a.out, f"{LLVM_NAME}.tar.zst")
    if not os.path.exists(llvm):
        print(f"downloading {LLVM_URL}")
        urllib.request.urlretrieve(LLVM_URL, llvm + ".part")
        os.replace(llvm + ".part", llvm)
    got = sha256(llvm)
    if got != LLVM_SHA256:
        sys.exit(f"{llvm}: SHA-256 {got}, expected {LLVM_SHA256}")

    for exe in (a.core, a.m27aot):
        with open(exe, "rb") as f:
            if f.read(2) != b"MZ":
                sys.exit(f"{exe} is not a Windows executable")

    files = {}  # name -> (bytes, mode)
    with tarfile.open(a.linux_bundle, "r:gz") as t:
        for m in t:
            if m.isfile() and m.name.startswith(f"{TOP}/assets/") and m.name not in SKIP_FROM_LINUX:
                files[m.name] = (t.extractfile(m).read(), m.mode & 0o777)
        linux_info = t.extractfile(f"{TOP}/BUILD-INFO.txt").read().decode()
    for need in ("rt/rt.manifest", "rt/aot.h", "BOOTX64.EFI", "M27Installer.app/Contents/MacOS/M27Installer",
                 "Anathema.app/Contents/Info.plist", "Anathema.app/Contents/MacOS/Anathema",
                 "Anathema.app/Contents/MacOS/anathema-update-helper"):
        if f"{TOP}/assets/{need}" not in files:
            sys.exit(f"the Linux bundle has no assets/{need}")
    files[f"{TOP}/anathema-core.exe"] = (open(a.core, "rb").read(), 0o755)
    files[f"{TOP}/assets/m27aot.exe"] = (open(a.m27aot, "rb").read(), 0o755)
    for name, data, mode in llvm_members(llvm):
        files[name] = (data, mode)

    info = [
        "Anathema beta1 core bundle for Windows: anathema-beta1-windows-x86_64.tar.gz",
        "",
        "anathema-core.exe, assets/m27aot.exe: x86_64-pc-windows-msvc release builds",
        f"  anathema-core.exe sha256 {hashlib.sha256(files[f'{TOP}/anathema-core.exe'][0]).hexdigest()}",
        f"  m27aot.exe        sha256 {hashlib.sha256(files[f'{TOP}/assets/m27aot.exe'][0]).hexdigest()}",
        f"assets/clang: clang.exe, lib/clang/{CLANG_MAJOR}/include and LICENSE.TXT from LLVM {LLVM_VERSION}'s official",
        f"  release {LLVM_URL}",
        f"  (archive sha256 {LLVM_SHA256}), unchanged. Apache-2.0 WITH LLVM-exception.",
        f"  clang.exe sha256 {hashlib.sha256(files[f'{TOP}/assets/clang/bin/clang.exe'][0]).hexdigest()}",
        f"assets/rt, kexts, BOOTX64.EFI, M27Installer.app, Anathema.app: unchanged from {os.path.basename(a.linux_bundle)} (sha256 {sha256(a.linux_bundle)})",
        "",
    ]
    if a.info:
        info += [a.info, ""]
    info += ["The Linux bundle's BUILD-INFO.txt, for the shared assets:", "", linux_info]
    files[f"{TOP}/BUILD-INFO.txt"] = ("\n".join(info).encode(), 0o644)
    # the notices that go with binary copies (the same text `anathema-core licenses` prints)
    repo = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..")
    texts = []
    for rel in ("THIRD_PARTY.md", "tools/m27/kext/AnathemaACPIPlatform/acpica/LICENSE.BSD-3-Clause"):
        with open(os.path.join(repo, rel), "rb") as f:
            texts.append(f.read().replace(b"\r\n", b"\n"))
    notices = b"\n## ACPICA licence (AnathemaACPIPlatform.kext)\n\n".join(texts)
    # the Rust crates' notices (tools/notices/crates.py)
    crates = os.path.join(repo, "THIRD_PARTY_CRATES.txt")
    if os.path.exists(crates):
        with open(crates, "rb") as f:
            notices += b"\n" + f.read().replace(b"\r\n", b"\n")
    files[f"{TOP}/LICENSES/THIRD_PARTY.txt"] = (notices, 0o644)

    dest = os.path.join(a.out, "anathema-beta1-windows-x86_64.tar.gz")
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w", format=tarfile.PAX_FORMAT) as t:
        dirs = set()
        for name in sorted(files):
            parts = name.split("/")
            for i in range(1, len(parts)):
                d = "/".join(parts[:i])
                if d not in dirs:
                    dirs.add(d)
                    ti = tarfile.TarInfo(d)
                    ti.type, ti.mode, ti.mtime = tarfile.DIRTYPE, 0o755, 0
                    t.addfile(ti)
            data, mode = files[name]
            ti = tarfile.TarInfo(name)
            ti.size, ti.mode, ti.mtime = len(data), mode, 0
            t.addfile(ti, io.BytesIO(data))
    with open(dest + ".part", "wb") as f:
        with gzip.GzipFile(filename="", mode="wb", fileobj=f, mtime=0, compresslevel=9) as g:
            g.write(raw.getvalue())
    os.replace(dest + ".part", dest)
    digest = sha256(dest)
    with open(dest + ".sha256", "w") as f:
        f.write(f"{digest}  {os.path.basename(dest)}\n")
    print(f"{dest}\n{os.path.getsize(dest)} bytes\nsha256 {digest}")


if __name__ == "__main__":
    main()
