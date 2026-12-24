#!/usr/bin/env python3
"""Drives the TUI in a pseudo terminal through the whole flow against a small signed test release, writing to a plain
file standing in for the drive, and checks the file is the image. Needs a DEBUG build of anathema-flash (the test
hooks are not in release builds). Unix only; the Windows run is tools/flash/tui-e2e.ps1.

usage: tui-e2e.py path/to/anathema-flash
"""
import fcntl, hashlib, json, os, pty, select, struct, subprocess, sys, tempfile, termios, time

exe = os.path.abspath(sys.argv[1])
work = tempfile.mkdtemp(prefix="flash-tui-")
info = json.loads(subprocess.check_output([exe, "test-release", "--out", work + "/rel", "--version", "0.0.1", "--mb", "8"]))
drive = work + "/drive.img"
trace = work + "/trace.txt"
env = dict(os.environ, ANATHEMA_FLASH_TUI_TRACE=trace, ANATHEMA_FLASH_TEST_KEY=info["test_key"], ANATHEMA_FLASH_FAKE_DISK=drive, TERM="xterm-256color")
pid, fd = pty.fork()
if pid != 0:
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 100, 0, 0))
if pid == 0:
    os.execve(exe, [exe, "tui", "--version", "0.0.1", "--base", work + "/rel", "--cache", work + "/cache"], env)

def pump(*screens, timeout=90):
    """Waits until the TUI says it shows one of `screens` (debug trace), draining the terminal meanwhile. Returns it."""
    end = time.time() + timeout
    tail = b""
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.1)
        if r:
            try:
                tail = (tail + os.read(fd, 65536))[-2000:]
            except OSError:
                pass
        seen = open(trace).read().split() if os.path.exists(trace) else []
        for screen in screens:
            if screen in seen:
                return screen
        if "failed" in seen:
            sys.exit(f"TUI e2e: the TUI failed; screens {seen}; tail {tail!r}")
    sys.exit(f"TUI e2e: never reached {screens}")

def send(s):
    os.write(fd, s.encode())
    time.sleep(0.05)

pump("welcome")
send("\r")
pump("pick")
send("\r")
# a build with a macOS manifest asks about the copy first; Enter is no
if pump("macos", "confirm") == "macos":
    send("\r")
    pump("confirm")
for ch in "Test drive (file) FILE":
    send(ch)
send("\r")
pump("done")
send(" ")
status = None
end = time.time() + 20
while time.time() < end and status is None:
    r, _, _ = select.select([fd], [], [], 0.1)
    if r:
        try:
            os.read(fd, 65536)
        except OSError:
            pass
    done_pid, st = os.waitpid(pid, os.WNOHANG)
    if done_pid:
        status = st
assert status is not None, "the TUI did not exit after the last key"
raw = hashlib.sha256(open(drive, "rb").read()).hexdigest()
assert os.waitstatus_to_exitcode(status) == 0, f"exit {status}"
assert raw == info["raw_sha256"], "the file is not the image"
assert os.path.getsize(drive) == info["raw_bytes"]
print("tui e2e ok:", info["raw_bytes"], "bytes written and identical")
