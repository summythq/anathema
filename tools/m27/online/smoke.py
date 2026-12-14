"""Boot the USB read-only. No target disks, no credentials and no license acceptance."""
import argparse
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import time


def interact(proc, serial, online):
    pending = b""

    def expect(token, seconds=180):
        nonlocal pending
        end = time.monotonic() + seconds
        while token not in pending:
            serial.settimeout(max(0.1, end - time.monotonic()))
            chunk = serial.recv(4096)
            if not chunk:
                raise RuntimeError(f"guest stopped before {token!r}")
            sys.stdout.buffer.write(chunk)
            sys.stdout.buffer.flush()
            pending += chunk
        pending = pending.split(token, 1)[1]

    def send(data):
        serial.sendall(data)

    expect(b"online installer")
    send(b"s")
    expect(b"Choose > ")
    send(b"1\r")
    expect(b"UEFI")
    expect(b"Choose > ")
    send(b"4\r")
    expect(b"No empty")
    expect(b"Choose > ")
    if online:
        send(b"3\r")
        expect(b"Apple HTTPS reachable", 45)
        expect(b"Choose > ")
        send(b"5\r")
        expect(b"27.3 package found.", 150)
        expect(b"Choose > ")
    send(b"0\r")
    if proc.wait(timeout=60):
        raise RuntimeError("guest did not power off cleanly")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path)
    parser.add_argument("code", type=Path, help="OVMF code")
    parser.add_argument("vars", type=Path, help="matching OVMF variables template")
    parser.add_argument("--online", action="store_true", help="test HTTPS to www.apple.com")
    a = parser.parse_args()
    if sys.platform.startswith("linux") and subprocess.run(["pgrep", "-f", "^qemu-system"]).returncode != 1:
        raise SystemExit("QEMU slot unavailable")
    with tempfile.TemporaryDirectory() as tmp, socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen(1)
        listener.settimeout(20)
        nvram = shutil.copyfile(a.vars, Path(tmp) / "vars.fd")
        args = [os.getenv("QEMU", "qemu-system-x86_64"), "-machine", "q35,accel=tcg", "-cpu", "max",
                "-m", "2048", "-smp", "2", "-display", "none", "-monitor", "none",
                "-serial", f"tcp:127.0.0.1:{listener.getsockname()[1]}",
                "-drive", f"if=pflash,format=raw,readonly=on,file={a.code}",
                "-drive", f"if=pflash,format=raw,file={nvram}",
                "-device", "qemu-xhci", "-drive", f"if=none,id=stick,readonly=on,format=raw,file={a.image}",
                "-device", "usb-storage,drive=stick,bootindex=1",
                "-nic", "user,model=e1000" + ("" if a.online else ",restrict=on"), "-no-reboot"]
        with subprocess.Popen(args) as proc:
            try:
                with listener.accept()[0] as serial:
                    interact(proc, serial, a.online)
            finally:
                if proc.poll() is None:
                    proc.kill()
        print("USB smoke test passed")


if __name__ == "__main__":
    main()
