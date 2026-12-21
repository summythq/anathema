#!/usr/bin/env python3
"""Runs the flasher end to end with no hardware and no terminal, on any OS: a small signed test release, the drive is a
plain file. First the three commands the apps use (fetch, disks, write) one by one, then the TUI's auto mode (the same
flow in one process). Each must leave a file whose SHA-256 is that of the image inside the release.
Needs a DEBUG build of anathema-flash (the test hooks are not in release builds).

usage: auto-e2e.py path/to/anathema-flash
"""
import hashlib, json, os, subprocess, sys, tempfile

exe = os.path.abspath(sys.argv[1])
work = tempfile.mkdtemp(prefix="flash-e2e-")
info = json.loads(subprocess.check_output([exe, "test-release", "--out", work + "/rel", "--version", "0.0.1", "--mb", "8"]))


def env(drive):
    return dict(os.environ, ANATHEMA_FLASH_TEST_KEY=info["test_key"], ANATHEMA_FLASH_FAKE_DISK=drive,
                ANATHEMA_FLASH_BASE=work + "/rel", ANATHEMA_FLASH_VERSION="0.0.1")


def events(args, drive):
    out = subprocess.run([exe, *args], env=env(drive), capture_output=True, text=True)
    evs = [json.loads(l) for l in out.stdout.splitlines() if l.startswith("{")]
    assert out.returncode == 0, f"{args[0]} failed: {out.stdout[-400:]} {out.stderr[-400:]}"
    return evs


def check(drive, what):
    got = hashlib.sha256(open(drive, "rb").read()).hexdigest()
    assert got == info["raw_sha256"], f"{what}: the file is not the image"
    assert os.path.getsize(drive) == info["raw_bytes"], f"{what}: wrong size"
    print(f"ok: {what}: {info['raw_bytes']} bytes written and identical")


# the commands the three apps run
drive = work + "/apps.img"
fetched = [e for e in events(["fetch", "--json", "--cache", work + "/cache"], drive) if e["event"] == "fetched"][0]
disks = [e for e in events(["disks", "--json"], drive) if e["event"] == "disk" and e.get("ok")]
assert [d["id"] for d in disks] == ["testfile"], disks
d = disks[0]
evs = events(["write", "--json", "--image", fetched["path"], "--sha256", fetched["sha256"], "--disk", d["id"],
              "--model", d["model"], "--size", str(d["size"]), "--identity", d["identity"], "--confirm", d["confirm"]], drive)
assert evs[-1]["event"] == "done" and any(e["event"] == "next" for e in evs)
check(drive, "fetch, disks, write")

# a wrong name typed must not write anything
drive2 = work + "/refused.img"
out = subprocess.run([exe, "write", "--json", "--image", fetched["path"], "--sha256", fetched["sha256"], "--disk", d["id"],
                      "--model", d["model"], "--size", str(d["size"]), "--identity", d["identity"], "--confirm", "wrong"], env=env(drive2), capture_output=True, text=True)
assert out.returncode == 1 and "not-confirmed" in out.stdout and not os.path.exists(drive2), "a wrong confirmation wrote"
print("ok: a wrong confirmation is refused and nothing is written")

# the TUI's auto mode
drive3 = work + "/tui.img"
e3 = dict(env(drive3), ANATHEMA_FLASH_AUTORUN="1")
r = subprocess.run([exe, "tui", "--version", "0.0.1", "--base", work + "/rel", "--cache", work + "/cache3"], env=e3, capture_output=True, text=True)
assert r.returncode == 0, f"tui auto mode failed: {r.stdout[-400:]} {r.stderr[-400:]}"
check(drive3, "tui auto mode")
