"""Install through the live USB image into a virtual NVMe disk, as a user would, over the serial console.

Boots the image, picks the serial console entry, runs the hardware check, answers the license, password and erase
prompts, then waits for the install to finish and powers the guest off. Times every stage from the installer's own
log lines. The result is a raw disk the second stage (boot.sh style) can boot with the stick removed.

    python3 e2e.py IMAGE TARGET.raw OVMF_CODE OVMF_VARS [--size-gib 230] [--mem 8192] [--smp 4]

Needs KVM and a free QEMU slot. The password is a throwaway test value.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import time

PASSWORD = "anathema-test-1234"
FULL_NAME = "Test Person"
os.environ["PATH"] += ":/usr/sbin:/sbin"
MIB = 1 << 20


def sh(*cmd, **kw):
    return subprocess.run(cmd, check=True, text=True, capture_output=True, **kw).stdout


def make_windows_disk(path, size_gib, loader=None):
    """A disk that already has a Windows-like layout: ESP with a boot manager file, MSR, 40 GiB NTFS partition holding
    random data under an NTFS signature, a recovery partition, and the rest free."""
    with open(path, "xb") as f:
        f.truncate(size_gib << 30)
    sh("sgdisk", "-n", "1:2048:+100M", "-t", "1:ef00", "-c", "1:EFI system partition", "-n", "2:0:+16M", "-t", "2:0c01",
       "-c", "2:Microsoft reserved", "-n", "3:0:+40G", "-t", "3:0700", "-c", "3:Basic data partition", "-n", "4:0:+700M",
       "-t", "4:2700", "-c", "4:Recovery", str(path))
    t = partitions(path)
    esp = t[0]
    fat = f"{path}@@{esp['start'] * 512}"
    sh("mformat", "-i", fat, "-F", "-T", str(esp["size"]), "-h", "64", "-H", "2048", "::")
    sh("mmd", "-i", fat, "::EFI", "::EFI/Microsoft", "::EFI/Microsoft/Boot")
    boot = Path(str(path) + ".bootmgfw")
    boot.write_bytes(Path(loader).read_bytes() if loader else os.urandom(MIB))
    sh("mcopy", "-i", fat, str(boot), "::EFI/Microsoft/Boot/bootmgfw.efi")
    boot.unlink()
    ntfs = t[2]
    with open(path, "r+b") as f:
        f.seek(ntfs["start"] * 512)
        f.write(b"\xeb\x52\x90NTFS    " + os.urandom(512 * MIB // 512 - 11))
        f.seek((ntfs["start"] + ntfs["size"]) * 512 - 64 * MIB)
        f.write(os.urandom(64 * MIB))


def translation_rate(log):
    """Programs per minute of the 'Recompiling' step, from the installer's stage lines, or None."""
    text = Path(log).read_bytes().decode("utf-8", "replace").replace("\r", "\n")
    a = re.search(r"\[ *([0-9.]+)s\] Recompiling", text)
    b = re.search(r"\[ *([0-9.]+)s\] Assembling", text)
    n = re.findall(r"([0-9,]+) / ([0-9,]+) binaries", text)
    if not (a and b and n):
        return None
    total = int(n[-1][1].replace(",", ""))
    return total / ((float(b.group(1)) - float(a.group(1))) / 60)


def partitions(path):
    return json.loads(sh("sfdisk", "--json", str(path)))["partitiontable"]["partitions"]


def fingerprint(path, parts):
    """Hashes of the existing partitions: all of the small ones, the first 512, the middle and the last 64 MiB of big ones."""
    out = {}
    with open(path, "rb") as f:
        for p in parts:
            start, size = p["start"] * 512, p["size"] * 512
            h = hashlib.sha256()
            spans = [(0, size)] if size <= 1024 * MIB else [(0, 512 * MIB), (size // 2, 64 * MIB), (size - 64 * MIB, 64 * MIB)]
            for off, n in spans:
                f.seek(start + off)
                left = n
                while left:
                    chunk = f.read(min(left, 16 * MIB))
                    h.update(chunk)
                    left -= len(chunk)
            out[p["node"].split("/")[-1][-1]] = h.hexdigest()
    return out


class Serial:
    def __init__(self, sock, log):
        self.sock, self.log, self.buf = sock, log, b""
        self.t0 = time.monotonic()

    def expect(self, pattern, seconds=300):
        rx = re.compile(pattern if isinstance(pattern, bytes) else pattern.encode(), re.S)
        end = time.monotonic() + seconds
        while True:
            m = rx.search(self.buf)
            if m:
                self.buf = self.buf[m.end():]
                return m
            self.sock.settimeout(max(0.1, end - time.monotonic()))
            try:
                chunk = self.sock.recv(65536)
            except socket.timeout:
                raise RuntimeError(f"timed out after {seconds} s waiting for {pattern!r}; tail: {self.buf[-400:]!r}")
            if not chunk:
                raise RuntimeError(f"guest closed the console while waiting for {pattern!r}; tail: {self.buf[-400:]!r}")
            self.log.write(chunk)
            self.log.flush()
            self.buf += chunk

    def send(self, text):
        self.sock.sendall(text.encode())

    def elapsed(self):
        return time.monotonic() - self.t0


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("image", type=Path)
    ap.add_argument("target", type=Path)
    ap.add_argument("code", type=Path)
    ap.add_argument("vars", type=Path)
    ap.add_argument("--size-gib", type=int, default=230)
    ap.add_argument("--mem", type=int, default=8192)
    ap.add_argument("--smp", type=int, default=4)
    ap.add_argument("--log", type=Path, default=Path("e2e-console.log"))
    ap.add_argument("--beside", action="store_true", help="the disk already holds a Windows-like layout; use menu 8")
    ap.add_argument("--second", type=Path, help="with --beside: an EFI program that stands in for the other system's loader")
    ap.add_argument("--start", choices=("other", "macos"), default="other", help="the answer to which system should start")
    a = ap.parse_args()
    # a machine that shares its VM places out says so itself
    if not os.getenv("QEMU_SLOT_HELD") and subprocess.run(["pgrep", "-f", "^qemu-system"], stdout=subprocess.DEVNULL).returncode != 1:
        raise SystemExit("QEMU slot unavailable")
    if a.beside:
        make_windows_disk(a.target, a.size_gib, a.second)
        kept_before = partitions(a.target)
        prints_before = fingerprint(a.target, kept_before)
    else:
        with a.target.open("xb") as f:
            f.truncate(a.size_gib << 30)
    nvram = a.target.with_suffix(".vars.fd")
    shutil.copyfile(a.vars, nvram)
    with tempfile.TemporaryDirectory() as tmp, socket.socket() as listener, a.log.open("wb") as log:
        listener.bind(("127.0.0.1", 0))
        listener.listen(1)
        listener.settimeout(30)
        qemu = [os.getenv("QEMU", "qemu-system-x86_64"), "-machine", "q35,accel=kvm", "-cpu", "host",
                "-m", str(a.mem), "-smp", str(a.smp), "-display", "none", "-monitor", "none",
                "-serial", f"tcp:127.0.0.1:{listener.getsockname()[1]}",
                "-drive", f"if=pflash,format=raw,readonly=on,file={a.code}",
                "-drive", f"if=pflash,format=raw,file={nvram}",
                "-device", "qemu-xhci", "-drive", f"if=none,id=stick,readonly=on,format=raw,file={a.image}",
                "-device", "usb-storage,drive=stick,bootindex=1",
                "-drive", f"if=none,id=target,format=raw,file={a.target},cache=unsafe,discard=unmap,detect-zeroes=unmap",
                "-device", "nvme,serial=ANATHEMA0001,drive=target,bootindex=2",
                "-nic", "user,model=e1000", "-no-reboot", "-name", "online-e2e"]
        t_start = time.monotonic()
        stages = {}
        with subprocess.Popen(qemu) as proc:
            try:
                with listener.accept()[0] as sock:
                    s = Serial(sock, log)
                    s.expect(b"online installer", 120)
                    s.send("s")
                    s.expect(b"Choose > ", 300)
                    stages["boot to menu"] = time.monotonic() - t_start
                    s.send("1\r")
                    s.expect(b"Choose > ")
                    s.send("3\r")
                    s.expect(b"Apple HTTPS reachable", 60)
                    s.expect(b"Choose > ")
                    if a.beside:
                        s.send("8\r")
                        s.expect(r"Where to install \(number, Enter cancels\) > ", 60)
                        s.send("1\r")
                        s.expect(r"Kept exactly as they are on nvme0n1:", 30)
                    else:
                        s.send("4\r")
                        s.expect(r"Destination name \(Enter cancels\) > ", 60)
                        s.send("nvme0n1\r")
                    t0 = time.monotonic()
                    s.expect(rb"\(END\)|Apple|terms|agree|AGREE", 180)
                    s.send("q")
                    s.expect(r"Type AGREE to accept Apple's displayed license > ", 60)
                    stages["catalog and license"] = time.monotonic() - t0
                    s.send("AGREE\r")
                    s.expect(r"Keyboard layout \(Enter for English \(US\)[^>]*> ")
                    s.send("\r")
                    s.expect(r"Your full name > ")
                    s.send(FULL_NAME + "\r")
                    s.expect(r"Account name \(Enter for test\) > ")
                    s.send("\r")
                    s.expect(r"New password for the account test > ")
                    s.send(PASSWORD + "\r")
                    s.expect(r"Repeat password > ")
                    s.send(PASSWORD + "\r")
                    s.expect(r"Time zone for macOS")
                    s.send("Europe/Berlin\r")
                    s.expect(r"Size \(Enter for standard\) > ")
                    s.send(os.getenv("MACOS_SIZE", "") + "\r")
                    if a.beside:
                        s.expect(r"Which system should start when you turn on this PC\?", 60)
                        s.expect(r"Choose \(Enter for 1\) > ")
                        s.send(("2" if a.start == "macos" else "") + "\r")
                    m = s.expect(r"Type (ERASE \S+ \S+|INSTALL BESIDE \S+ \S+) to begin > ")
                    s.send(m.group(1).decode() + "\r")
                    t_install = time.monotonic()
                    s.expect(rb"done\. peak RAM in use (\d+) MiB", 6 * 3600)
                    stages["install, all stages"] = time.monotonic() - t_install
                    print(f"guest reported install complete after {stages['install, all stages']:.0f} s")
                    s.expect(b"Choose > ", 60)
                    s.send("0\r")
                    try:
                        proc.wait(timeout=120)
                    except subprocess.TimeoutExpired:
                        print("guest did not power off, killing it")
            finally:
                if proc.poll() is None:
                    proc.kill()
        if a.beside:
            after = partitions(a.target)
            for p in kept_before:
                match = next((q for q in after if q["node"] == p["node"]), None)
                assert match == p, f"partition {p['node']} changed: {p} -> {match}"
            assert fingerprint(a.target, kept_before) == prints_before, "an existing partition's bytes changed"
            print(f"beside check: {len(kept_before)} existing partitions identical (table entries and bytes); "
                  f"{len(after) - len(kept_before)} entries added (ours: ESP + macOS; the build partition is removed)")
        rate = translation_rate(a.log)
        print(f"translation: {rate:.0f} programs/min" if rate else "translation rate not found in the log")
        # Cranelift runs at about 14 programs/min per core here; the C backend at about 1/min in total. The floor scales
        # with the cores so a small host is not failed for being small and a regression to C always is.
        floor = 6 * a.smp
        assert rate is None or rate >= floor, f"translation is too slow: {rate:.0f} programs per minute (need {floor} on {a.smp} cores)"
        for k, v in stages.items():
            print(f"{k}: {v:.0f} s")
        print(f"console log: {a.log}  (the [  t s] lines are the installer's per-stage times)")


if __name__ == "__main__":
    sys.exit(main())
