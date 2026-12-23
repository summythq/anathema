#!/usr/bin/env python3
"""The test VM: a qcow2 overlay on an installed beta1 disk, never the disk itself. Runs on the KVM host.

    vm.py start | login | setup | stop | status
    vm.py shot NAME | click X Y [right] | dbl X Y | move X Y | drag X1 Y1 X2 Y2 | combo meta_l+spc | type TEXT | pw | sh CMD
"""
import json, os, shutil, socket, subprocess, sys, time
from pathlib import Path

W = Path(os.environ["SWEEP_DIR"])
T = Path(os.environ["SWEEP_INSTALL"])  # target.raw + password
PORT, HTTP = 47530, 47531
USER = os.getenv("SWEEP_USER", "ada")
SHOTS = W / "shots"


class Qmp:
    def __init__(self):
        self.s = socket.socket(socket.AF_UNIX)
        self.s.settimeout(120)
        self.s.connect(str(W / "qmp.sock"))
        self.f = self.s.makefile("rw")
        self.f.readline()
        self.cmd("qmp_capabilities")

    def cmd(self, name, **args):
        self.f.write(json.dumps({"execute": name, "arguments": args}) + "\n")
        self.f.flush()
        while True:
            r = json.loads(self.f.readline())
            if "return" in r or "error" in r:
                return r


_q = None


def q():
    global _q
    _q = _q or Qmp()
    return _q


def ev(*events):
    q().cmd("input-send-event", events=list(events))


def key(k, down):
    ev({"type": "key", "data": {"down": down, "key": {"type": "qcode", "data": k}}})


def combo(spec):
    ks = spec.split("+")
    for k in ks:
        key(k, True); time.sleep(0.1)
    for k in reversed(ks):
        key(k, False); time.sleep(0.1)


PLAIN = {" ": "spc", "-": "minus", "=": "equal", ".": "dot", ",": "comma", "/": "slash", ";": "semicolon",
         "'": "apostrophe", "[": "bracket_left", "]": "bracket_right", "\\": "backslash", "`": "grave_accent", "\n": "ret", "\t": "tab"}
SHIFTED = {"_": "minus", "+": "equal", "!": "1", "@": "2", "#": "3", "$": "4", "%": "5", "^": "6", "&": "7", "*": "8",
           "(": "9", ")": "0", ":": "semicolon", '"': "apostrophe", "|": "backslash", "~": "grave_accent", "<": "comma", ">": "dot", "?": "slash"}


def type_(text):
    for c in text:
        if c in SHIFTED or c.isupper():
            combo("shift+" + SHIFTED.get(c, c.lower()))
        else:
            key(PLAIN.get(c, c), True); time.sleep(0.05); key(PLAIN.get(c, c), False); time.sleep(0.05)


def size():
    q().cmd("screendump", filename=str(W / "size.ppm"), format="ppm")
    time.sleep(0.2)
    with open(W / "size.ppm", "rb") as f:
        f.readline()
        return tuple(map(int, f.readline().split()))


_size = None


def move(x, y):
    global _size
    _size = _size or size()
    ev(*[{"type": "abs", "data": {"axis": a, "value": int(v / m * 32767)}} for a, v, m in (("x", x, _size[0]), ("y", y, _size[1]))])
    time.sleep(0.2)


def btn(down, button="left"):
    ev({"type": "btn", "data": {"down": down, "button": button}})
    time.sleep(0.1)


def click(x, y, button="left"):
    move(x, y); btn(True, button); btn(False, button)


def dbl(x, y):
    click(x, y); btn(True); btn(False)


def drag(x1, y1, x2, y2):
    move(x1, y1); btn(True); time.sleep(0.6)
    for i in range(1, 11):
        move(x1 + (x2 - x1) * i / 10, y1 + (y2 - y1) * i / 10)
    time.sleep(0.8); btn(False)


def shot(name):
    SHOTS.mkdir(parents=True, exist_ok=True)
    p = SHOTS / f"{name}.png"
    q().cmd("screendump", filename=str(p), format="png")
    time.sleep(0.4)
    return p.name


def password():
    return (T / "password").read_text().strip()


def sh(cmd, timeout=90, user=None):
    """Run in the guest as root, or as `user` inside that user's login session."""
    if user:
        cmd = f"cd /; launchctl asuser $(id -u {user}) sudo -u {user} -H /bin/sh -c {quote(cmd)}"
    a = ["ssh", "-i", str(W / "key"), "-p", str(PORT), "-o", "StrictHostKeyChecking=no", "-o", f"UserKnownHostsFile={W}/known_hosts",
         "-o", "ConnectTimeout=20", "-o", "LogLevel=ERROR", "-o", "BatchMode=yes", "-o", "ServerAliveInterval=15", "root@127.0.0.1", cmd]
    try:
        r = subprocess.run(a, capture_output=True, timeout=timeout)
        return (r.stdout + r.stderr).decode("utf-8", "replace")
    except subprocess.TimeoutExpired:
        return "SSH-TIMEOUT"


def quote(s):
    return "'" + s.replace("'", "'\\''") + "'"


def running():
    return subprocess.run(["pgrep", "-af", "qemu-system"], capture_output=True, text=True).stdout.strip()


def start():
    W.mkdir(parents=True, exist_ok=True)
    if running():
        sys.exit("a VM is already running, not starting:\n" + "\n".join(l[:200] for l in running().splitlines()))
    ov = W / "overlay.qcow2"
    if not ov.exists():
        subprocess.run(["qemu-img", "create", "-q", "-f", "qcow2", "-b", str(T / "target.raw"), "-F", "raw", str(ov)], check=True)
        shutil.copyfile("/usr/share/OVMF/OVMF_VARS_4M.fd", W / "vars.fd")
    if not (W / "key").exists():
        subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "sweep", "-f", str(W / "key")], check=True)
    cmd = ["qemu-system-x86_64", "-name", "anathema-macos-sweep", "-machine", "q35,accel=kvm,sata=off", "-cpu", "Haswell-noTSX,stepping=3",
           "-m", "8192", "-smp", "4", "-vga", "std", "-display", "none",
           "-drive", "if=pflash,format=raw,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd", "-drive", f"if=pflash,format=raw,file={W}/vars.fd",
           "-qmp", f"unix:{W}/qmp.sock,server,nowait", "-serial", f"file:{W}/serial.log",
           "-device", "qemu-xhci,id=xhci", "-device", "usb-kbd,bus=xhci.0", "-device", "usb-tablet,bus=xhci.0",
           "-drive", f"if=none,id=target,format=qcow2,file={ov},discard=unmap,cache=unsafe", "-device", "nvme,serial=ANATHEMAE2E01,drive=target,bootindex=0",
           "-audiodev", "none,id=snd0", "-device", "ich9-intel-hda", "-device", "hda-duplex,audiodev=snd0",
           "-netdev", f"user,id=n0,hostfwd=tcp:127.0.0.1:{PORT}-:22", "-device", "e1000e,netdev=n0"]
    p = subprocess.Popen(cmd, start_new_session=True, stdout=open(W / "qemu.log", "w"), stderr=subprocess.STDOUT)
    (W / "qemu.pid").write_text(str(p.pid))
    time.sleep(3)
    print("started" if p.poll() is None else (W / "qemu.log").read_text())


def looks(path):
    d = path.read_bytes()
    _, dims, _, px = d.split(b"\n", 3)
    w, h = map(int, dims.split())
    step = max(1, w * h // 20000)
    n = bright = colour = 0
    for i in range(0, w * h, step):
        r, g, b = px[3 * i:3 * i + 3]
        bright += r + g + b; colour += max(r, g, b) - min(r, g, b); n += 1
    return bright / (3 * n), colour / n


def login(limit=1500):
    """Wait for the login window (mid grey, little colour), type the password, wait for colour."""
    t0 = time.monotonic(); steady = 0
    while time.monotonic() - t0 < limit:
        time.sleep(15)
        q().cmd("screendump", filename=str(W / "f.ppm"), format="ppm"); time.sleep(0.3)
        b, c = looks(W / "f.ppm")
        print(int(time.monotonic() - t0), round(b), round(c), flush=True)
        steady = steady + 1 if 90 < b < 200 and c < 12 else 0
        if steady >= 2:
            shot("sys-loginwindow")
            w, h = size(); click(w * 0.49, h * 0.8975); type_(password()); key("ret", True); key("ret", False)
            print("password typed", flush=True)
            for _ in range(40):
                time.sleep(15)
                q().cmd("screendump", filename=str(W / "f.ppm"), format="ppm"); time.sleep(0.3)
                if looks(W / "f.ppm")[1] > 25:
                    print("DESKTOP after", int(time.monotonic() - t0)); return True
            return False
    return False


def ensure_session():
    """Log in again if the session is gone (a WindowServer crash ends it). True if it had to."""
    if sh("stat -f %Su /dev/console").strip() == USER and sh(f"pgrep -x Dock").strip():
        return False
    time.sleep(30)
    click(640, 718); time.sleep(2); type_(password() + "\n"); time.sleep(90)
    return True


def setup():
    """Turn on ssh in the overlay: serve a script to the guest and run it from Terminal. Needs a desktop."""
    www = W / "www"; www.mkdir(exist_ok=True)
    (www / "s").write_text(f"""mkdir -p /var/root/.ssh; chmod 700 /var/root/.ssh
echo "{(W / 'key.pub').read_text().strip()}" >> /var/root/.ssh/authorized_keys; chmod 600 /var/root/.ssh/authorized_keys
launchctl enable system/com.openssh.sshd; launchctl bootstrap system /System/Library/LaunchDaemons/ssh.plist
echo SETUP-DONE
""")
    srv = subprocess.Popen(["python3", "-m", "http.server", str(HTTP), "--bind", "127.0.0.1", "-d", str(www)],
                           stdout=open(W / "http.log", "w"), stderr=subprocess.STDOUT)
    type_(f"curl -so /tmp/s http://10.0.2.2:{HTTP}/s && sudo sh /tmp/s\n")
    time.sleep(20)
    type_(password() + "\n")
    time.sleep(30)
    shot("setup-terminal")
    srv.terminate()
    print(sh("echo ssh ok; sw_vers"))


def mine():
    return subprocess.run(["pgrep", "-f", "name anathema-macos-swee[p]"], capture_output=True).returncode == 0


def stop():
    print(sh("shutdown -h now", 60))
    for _ in range(60):
        time.sleep(5)
        if not mine():
            print("VM off"); return
    q().cmd("quit"); print("VM quit by QMP")


if __name__ == "__main__":
    c, a = sys.argv[1], sys.argv[2:]
    if c == "start": start()
    elif c == "login": login()
    elif c == "setup": setup()
    elif c == "relogin": print(ensure_session())
    elif c == "stop": stop()
    elif c == "status": print(running()[:300] or "no VM")
    elif c == "shot": print(shot(a[0]))
    elif c == "click": click(float(a[0]), float(a[1]), "right" if len(a) > 2 else "left")
    elif c == "dbl": dbl(float(a[0]), float(a[1]))
    elif c == "move": move(float(a[0]), float(a[1]))
    elif c == "drag": drag(*map(float, a))
    elif c == "combo": combo(a[0])
    elif c == "type": type_(a[0].replace("\\n", "\n"))
    elif c == "pw": type_(password() + "\n")
    elif c == "sh": print(sh(a[0], 300))
    elif c == "ush": print(sh(a[0], 300, USER))
