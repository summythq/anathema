#!/usr/bin/env python3
"""Record a QEMU VM to lossless video and drive it from a script.

Frames come from QEMU's VNC server (unix socket, raw encoding), input goes through QMP.
Standard library plus ffmpeg only.

  vmrec.py --vnc vnc.sock --qmp qmp.sock --script run.demo --out outdir

Start QEMU with -S: recording begins before the guest runs, then the script's `cont` powers it on.
Output in outdir: raw-NN.mkv (lossless, one per guest resolution), cuts.txt (the script's `mark` lines with video timestamps), run.log.
Then `vmrec.py --render outdir` makes demo.mp4 (1080p H.264). It is a separate step so the
slow encode does not run while the shared VM slot is held.

Script commands, one per line (# comments):
  cont                         resume a VM started with -S
  mark TEXT                    add TEXT to the cut list
  wait SECS
  stable SECS [TIMEOUT]        until the screen is unchanged for SECS
  change [TIMEOUT]             until the screen changes
  bright [TIMEOUT]             until there is a picture, not a black text console
  match REF X Y [TIMEOUT]      until the region at X,Y looks like REF.ppm (see `snap`)
  snap NAME [X Y W H]          save the screen or a region as NAME.ppm
  move X Y                     glide the pointer
  click X Y | dclick X Y       glide, then click
  key COMBO                    QEMU key names, e.g. ret, tab, meta_l-q
  type TEXT
  end                          stop recording (needed with --follow)
  typefile PATH                type the first line of PATH (passwords; never logged)
"""
import argparse
import glob
import json
import os
import shlex
import socket
import struct
import subprocess
import sys
import threading
import time

SHIFTED = dict(zip('~!@#$%^&*()_+{}|:"<>?', "`1234567890-=[]\\;',./"))
NAMES = {" ": "spc", "`": "grave_accent", "-": "minus", "=": "equal", "[": "bracket_left",
         "]": "bracket_right", "\\": "backslash", ";": "semicolon", "'": "apostrophe",
         ",": "comma", ".": "dot", "/": "slash", "\t": "tab", "\n": "ret"}


def keys_for(ch):
    """QEMU qcodes that type one character on a US layout."""
    if "a" <= ch <= "z" or "0" <= ch <= "9":
        return [ch]
    if "A" <= ch <= "Z":
        return ["shift", ch.lower()]
    if ch in SHIFTED:
        return ["shift"] + keys_for(SHIFTED[ch])
    if ch in NAMES:
        return [NAMES[ch]]
    raise ValueError("cannot type that character")


def connect(path, timeout=60):
    end = time.time() + timeout
    while True:
        s = socket.socket(socket.AF_UNIX)
        try:
            s.connect(path)
            return s
        except OSError:
            s.close()
            if time.time() > end:
                raise
            time.sleep(0.2)


class Screen:
    """A minimal RFB 3.8 client that keeps the guest framebuffer as BGRX bytes."""

    def __init__(self, path):
        self.sock = connect(path)
        self.f = self.sock.makefile("rb")
        self.lock = threading.Lock()
        self.alive = True
        self.changed = time.time()
        self.serial = 0
        self.f.read(12)
        self.sock.sendall(b"RFB 003.008\n")
        types = self.read(self.read(1)[0])
        if 1 not in types:
            raise RuntimeError("VNC server wants authentication")
        self.sock.sendall(b"\x01")
        if struct.unpack(">I", self.read(4))[0]:
            raise RuntimeError("VNC handshake failed")
        self.sock.sendall(b"\x01")
        w, h = struct.unpack(">HH", self.read(4))
        self.read(16)
        self.read(struct.unpack(">I", self.read(4))[0])
        self.resize(w, h)
        # 32bpp little-endian true colour, B G R X in memory
        self.sock.sendall(struct.pack(">B3xBBBBHHHBBB3x", 0, 32, 24, 0, 1, 255, 255, 255, 16, 8, 0))
        # raw and DesktopSize
        self.sock.sendall(struct.pack(">BxHii", 2, 2, 0, -223))
        self.request(False)
        threading.Thread(target=self.run, daemon=True).start()

    def read(self, n):
        data = self.f.read(n)
        if len(data) != n:
            raise EOFError
        return data

    def resize(self, w, h):
        self.w, self.h = w, h
        self.fb = bytearray(w * h * 4)
        self.changed = time.time()

    def request(self, incremental=True):
        self.sock.sendall(struct.pack(">BBHHHH", 3, incremental, 0, 0, self.w, self.h))

    def run(self):
        try:
            while True:
                kind = self.read(1)[0]
                if kind == 0:
                    self.update()
                elif kind == 1:  # colour map
                    _, _, n = struct.unpack(">BHH", self.read(5))
                    self.read(6 * n)
                elif kind == 3:  # clipboard
                    self.read(3)
                    self.read(struct.unpack(">I", self.read(4))[0])
                elif kind != 2:  # 2 is the bell
                    raise RuntimeError("unknown VNC message %d" % kind)
        except (EOFError, OSError):
            pass
        finally:
            self.alive = False

    def update(self):
        _, count = struct.unpack(">BH", self.read(3))
        resized = False
        for _ in range(count):
            x, y, w, h, enc = struct.unpack(">HHHHi", self.read(12))
            if enc == -223:
                with self.lock:
                    self.resize(w, h)
                resized = True
                continue
            data = memoryview(self.read(w * h * 4))
            with self.lock:
                for row in range(h):
                    at = ((y + row) * self.w + x) * 4
                    line = data[row * w * 4:(row + 1) * w * 4]
                    if self.fb[at:at + w * 4] != line:
                        self.fb[at:at + w * 4] = line
                        self.changed = time.time()
                        self.serial += 1
        self.request(not resized)

    def region(self, x, y, w, h):
        with self.lock:
            return b"".join(bytes(self.fb[((y + r) * self.w + x) * 4:((y + r) * self.w + x + w) * 4])
                            for r in range(h))


def save_ppm(path, bgrx, w, h):
    rgb = bytearray(w * h * 3)
    rgb[0::3], rgb[1::3], rgb[2::3] = bgrx[2::4], bgrx[1::4], bgrx[0::4]
    with open(path, "wb") as f:
        f.write(b"P6\n%d %d\n255\n" % (w, h) + rgb)


def load_ppm(path):
    with open(path, "rb") as f:
        magic, size, depth, rgb = f.read().split(b"\n", 3)
    if magic != b"P6" or depth != b"255":
        raise ValueError("not a PPM written by snap: " + path)
    w, h = map(int, size.split())
    return w, h, rgb


class Recorder:
    """Writes the framebuffer to ffmpeg at a constant rate; a new segment per resolution."""

    def __init__(self, screen, out, fps):
        self.screen, self.out, self.fps = screen, out, fps
        self.frames = 0
        self.segments = []
        self.size = None
        self.proc = None
        self.stop = False

    def open(self, w, h):
        self.close()
        path = os.path.join(self.out, "raw-%02d.mkv" % len(self.segments))
        self.segments.append(path)
        self.size = (w, h)
        self.proc = subprocess.Popen(
            ["ffmpeg", "-hide_banner", "-loglevel", "error", "-y", "-f", "rawvideo",
             "-pix_fmt", "bgr0", "-s", "%dx%d" % (w, h), "-r", str(self.fps), "-i", "-",
             "-c:v", "libx264rgb", "-preset", "ultrafast", "-qp", "0", path],
            stdin=subprocess.PIPE)

    def close(self):
        if self.proc:
            self.proc.stdin.close()
            if self.proc.wait():
                raise RuntimeError("ffmpeg failed while capturing")
            self.proc = None

    def run(self):
        start = time.time()
        while not self.stop and self.screen.alive:
            with self.screen.lock:
                size, frame = (self.screen.w, self.screen.h), bytes(self.screen.fb)
            if size != self.size:
                self.open(*size)
            # catch up with the wall clock so video time matches real time
            due = int((time.time() - start) * self.fps) + 1
            while self.frames < due:
                self.proc.stdin.write(frame)
                self.frames += 1
            time.sleep(max(0, start + self.frames / self.fps - time.time()))
        self.close()

    def now(self):
        return self.frames / self.fps


class Driver:
    def __init__(self, qmp, screen, recorder, out, script_dir):
        self.screen, self.rec, self.out, self.dir = screen, recorder, out, script_dir
        self.sock = connect(qmp)
        self.f = self.sock.makefile("rw")
        self.f.readline()
        self.qmp("qmp_capabilities")
        self.pos = (screen.w // 2, screen.h // 2)

    def qmp(self, execute, **arguments):
        self.f.write(json.dumps({"execute": execute, "arguments": arguments}) + "\n")
        self.f.flush()
        while True:
            line = self.f.readline()
            if not line:
                raise EOFError("QEMU closed QMP")
            reply = json.loads(line)
            if "error" in reply:
                raise RuntimeError(reply["error"]["desc"])
            if "return" in reply:
                return reply["return"]

    def hmp(self, line):
        return self.qmp("human-monitor-command", **{"command-line": line})

    def point(self, x, y):
        ax = lambda axis, v, size: {"type": "abs", "data": {"axis": axis, "value": int(v * 32767 / (size - 1))}}
        self.qmp("input-send-event", events=[ax("x", x, self.screen.w), ax("y", y, self.screen.h)])

    def move(self, x, y, secs=0.6):
        x0, y0 = self.pos
        steps = int(secs * 30)
        for i in range(1, steps + 1):
            t = i / steps
            t = t * t * (3 - 2 * t)
            self.point(round(x0 + (x - x0) * t), round(y0 + (y - y0) * t))
            time.sleep(secs / steps)
        self.pos = (x, y)

    def click(self, x, y, times=1):
        self.move(x, y)
        time.sleep(0.3)
        for _ in range(times):
            # QMP button events get lost on m27; the monitor's mouse_button arrives
            self.hmp("mouse_button 1")
            time.sleep(0.12)
            self.hmp("mouse_button 0")
            time.sleep(0.12)

    def press(self, keys):
        self.hmp("sendkey %s 80" % "-".join(keys))
        time.sleep(0.11)

    def until(self, ready, timeout, what):
        end = time.time() + timeout
        while not ready():
            if not self.screen.alive:
                raise EOFError("VM went away while waiting for " + what)
            if time.time() > end:
                raise TimeoutError("timed out waiting for " + what)
            time.sleep(0.25)

    def brightness(self):
        with self.screen.lock:
            sample = self.screen.fb[::997]
        return sum(sample) / len(sample)

    def matches(self, ref, x, y):
        w, h, rgb = load_ppm(ref)
        if x + w > self.screen.w or y + h > self.screen.h:
            return False
        got = self.screen.region(x, y, w, h)
        # sample every 7th pixel; allow a little dithering and a blinking caret
        pixels = range(0, w * h, 7)
        bad = sum(1 for i in pixels
                  if any(abs(got[i * 4 + 2 - c] - rgb[i * 3 + c]) > 12 for c in range(3)))
        return bad <= len(pixels) * 0.03

    def step(self, cmd, args, cuts):
        if cmd == "cont":
            self.qmp("cont")
        elif cmd == "mark":
            cuts.write("%s  %s\n" % (time.strftime("%H:%M:%S", time.gmtime(self.rec.now())), " ".join(args)))
            cuts.flush()
        elif cmd == "wait":
            time.sleep(float(args[0]))
        elif cmd == "stable":
            secs, began = float(args[0]), time.time()
            self.until(lambda: time.time() - max(self.screen.changed, began) >= secs,
                       float(args[1]) if len(args) > 1 else 600, "a still screen")
        elif cmd == "change":
            seen = self.screen.serial
            self.until(lambda: self.screen.serial != seen, float(args[0]) if args else 120, "a change")
        elif cmd == "bright":
            # the BGRX padding byte is zero, so a full white screen averages about 190
            self.until(lambda: self.brightness() > 40, float(args[0]) if args else 1800, "a picture")
        elif cmd == "match":
            ref = os.path.join(self.dir, args[0])
            self.until(lambda: self.matches(ref, int(args[1]), int(args[2])),
                       float(args[3]) if len(args) > 3 else 600, args[0])
        elif cmd == "snap":
            x, y, w, h = map(int, args[1:5]) if len(args) > 1 else (0, 0, self.screen.w, self.screen.h)
            save_ppm(os.path.join(self.out, args[0] + ".ppm"), self.screen.region(x, y, w, h), w, h)
        elif cmd == "move":
            self.move(int(args[0]), int(args[1]))
        elif cmd in ("click", "dclick"):
            self.click(int(args[0]), int(args[1]), 2 if cmd == "dclick" else 1)
        elif cmd == "key":
            self.press(args[0].split("-"))
        elif cmd == "type":
            for ch in " ".join(args):
                self.press(keys_for(ch))
        elif cmd == "typefile":
            with open(os.path.expanduser(args[0])) as f:
                secret = f.readline().rstrip("\r\n")
            for ch in secret:
                self.press(keys_for(ch))
        else:
            raise ValueError("unknown command " + cmd)

    def run(self, lines, cuts, log, forgive=False):
        for number, line in enumerate(lines, 1):
            words = shlex.split(line, comments=True)
            if not words:
                continue
            if words[0] == "end":
                return
            log.write("%8.1f  %d: %s\n" % (self.rec.now(), number, line.strip()))
            log.flush()
            try:
                self.step(words[0], words[1:], cuts)
            except (ValueError, IndexError, TimeoutError, OSError) as e:
                # a typo while rehearsing must not end the recording; a dead VM still does
                if not forgive or not self.screen.alive:
                    raise
                log.write("ERROR: %s\n" % e)
            log.write("done %d\n" % number)
            log.flush()


def follow(path):
    """Lines of a script that is still being written, until the caller stops at `end`."""
    with open(path) as f:
        partial = ""
        while True:
            partial += f.readline()
            if partial.endswith("\n"):
                yield partial
                partial = ""
            else:
                time.sleep(0.3)


def render(segments, path):
    """Scale and pad every segment to 1080p and join them."""
    cmd = ["ffmpeg", "-hide_banner", "-loglevel", "error", "-y"]
    graph = []
    for i, seg in enumerate(segments):
        cmd += ["-i", seg]
        graph.append("[%d:v]scale=1920:1080:force_original_aspect_ratio=decrease:flags=lanczos,"
                     "pad=1920:1080:(ow-iw)/2:(oh-ih)/2,setsar=1[v%d]" % (i, i))
    graph.append("".join("[v%d]" % i for i in range(len(segments)))
                 + "concat=n=%d:v=1:a=0,format=yuv420p[v]" % len(segments))
    cmd += ["-filter_complex", ";".join(graph), "-map", "[v]", "-c:v", "libx264",
            "-preset", "medium", "-crf", "17", "-movflags", "+faststart", path]
    subprocess.run(cmd, check=True)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--vnc")
    ap.add_argument("--qmp")
    ap.add_argument("--script")
    ap.add_argument("--out")
    ap.add_argument("--render", metavar="OUTDIR", help="encode OUTDIR/raw-*.mkv into OUTDIR/demo.mp4")
    ap.add_argument("--fps", type=int, default=30)
    ap.add_argument("--follow", action="store_true",
                    help="keep reading lines appended to the script until `end`")
    ap.add_argument("--keep-running", action="store_true", help="leave the VM up afterwards")
    args = ap.parse_args()
    if args.render:
        render(sorted(glob.glob(os.path.join(args.render, "raw-*.mkv"))), os.path.join(args.render, "demo.mp4"))
        print(os.path.join(args.render, "demo.mp4"))
        return 0
    if not (args.vnc and args.qmp and args.script and args.out):
        ap.error("recording needs --vnc, --qmp, --script and --out")
    os.makedirs(args.out, exist_ok=True)
    if args.follow:
        lines = follow(args.script)
    else:
        with open(args.script) as f:
            lines = f.readlines()

    screen = Screen(args.vnc)
    rec = Recorder(screen, args.out, args.fps)
    driver = Driver(args.qmp, screen, rec, args.out, os.path.dirname(os.path.abspath(args.script)))
    writer = threading.Thread(target=rec.run)
    writer.start()
    status = 0
    with open(os.path.join(args.out, "cuts.txt"), "w") as cuts, open(os.path.join(args.out, "run.log"), "w") as log:
        try:
            driver.run(lines, cuts, log, args.follow)
        except (Exception, KeyboardInterrupt) as e:
            status = 1
            log.write("FAILED: %s\n" % e)
            print("FAILED:", e, file=sys.stderr)
            if screen.alive:
                save_ppm(os.path.join(args.out, "failed.ppm"), screen.region(0, 0, screen.w, screen.h),
                         screen.w, screen.h)
    rec.stop = True
    writer.join()
    if not args.keep_running:
        try:
            driver.qmp("quit")
        except (OSError, EOFError, RuntimeError):
            pass
    return status


if __name__ == "__main__":
    sys.exit(main())
