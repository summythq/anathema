#!/usr/bin/env python3
"""Minimal gdb-remote client for the QEMU gdbstub (-s, tcp:1234).

Usage: gdbtrace.py OUT BP1 [BP2 ...]
Sets hardware breakpoints (Z1) at the given hex addresses, continues, and when one is hit single-steps up to
MAXSTEPS instructions, logging rip, rsp, cs, cr3-less register state and the 16 bytes at rip for each step.
Stops early when rip leaves canonical space, rip equals the last breakpoint (the "bad target"), or the step
count runs out. Then removes the breakpoints and lets the guest continue.

Used by diagboot3.sh to find what sends a user #GP to dblmap+0xa2dc00 instead of its trampoline.
"""
import socket, sys, time

MAXSTEPS = 4000
REGS = ["rax", "rbx", "rcx", "rdx", "rsi", "rdi", "rbp", "rsp"] + ["r%d" % i for i in range(8, 16)] + ["rip"]


class Stub:
    def __init__(self, host="127.0.0.1", port=1234):
        self.s = socket.create_connection((host, port), timeout=10)
        self.buf = b""

    def _read(self, n=1):
        while len(self.buf) < n:
            d = self.s.recv(65536)
            if not d:
                raise EOFError
            self.buf += d
        r, self.buf = self.buf[:n], self.buf[n:]
        return r

    def send(self, cmd):
        pkt = cmd.encode()
        self.s.sendall(b"$" + pkt + b"#%02x" % (sum(pkt) & 0xFF))
        while True:  # wait for ack
            c = self._read()
            if c == b"+":
                break

    def recv(self, timeout=10):
        self.s.settimeout(timeout)
        while self._read() != b"$":
            pass
        data = b""
        while True:
            c = self._read()
            if c == b"#":
                break
            data += c
        self._read(2)
        self.s.sendall(b"+")
        return data.decode(errors="replace")

    def cmd(self, c, timeout=10):
        self.send(c)
        return self.recv(timeout)


def regs(st):
    g = st.cmd("g")
    out = {}
    for i, n in enumerate(REGS):
        out[n] = int.from_bytes(bytes.fromhex(g[i * 16:(i + 1) * 16]), "little")
    o = 17 * 16
    out["eflags"] = int.from_bytes(bytes.fromhex(g[o:o + 8]), "little")
    out["cs"] = int.from_bytes(bytes.fromhex(g[o + 8:o + 16]), "little")
    return out


def main():
    out = open(sys.argv[1], "a", buffering=1)
    bps = [int(a, 16) for a in sys.argv[2:]]
    st = Stub()
    st.s.sendall(b"+")
    st.cmd("?")
    for a in bps:
        out.write("Z1 %x -> %s\n" % (a, st.cmd("Z1,%x,1" % a)))
    out.write("continue at %s\n" % time.strftime("%T"))
    st.send("c")
    stop = st.recv(timeout=3600)
    out.write("stop %s at %s\n" % (stop, time.strftime("%T")))
    for a in bps:  # a hardware breakpoint at rip would re-trigger on every step
        st.cmd("z1,%x,1" % a)
    for n in range(MAXSTEPS):
        r = regs(st)
        m = st.cmd("m%x,10" % r["rip"])
        out.write("%4d rip=%016x rsp=%016x cs=%x fl=%x rax=%016x rbx=%016x rcx=%016x rdx=%016x code=%s\n" % (
            n, r["rip"], r["rsp"], r["cs"], r["eflags"], r["rax"], r["rbx"], r["rcx"], r["rdx"], m))
        if r["rip"] == bps[-1] and n > 0 or (r["rip"] >> 47) not in (0, 0x1FFFF):
            out.write("end: rip at bad target or non-canonical\n")
            break
        if n == 0 and r["rip"] == bps[-1]:
            out.write("end: first stop already at bad target (CPU delivered #GP straight there)\n")
            out.write("stack: %s\n" % st.cmd("m%x,60" % r["rsp"]))
            break
        st.cmd("s")
    out.write("detach at %s\n" % time.strftime("%T"))
    st.send("D")


if __name__ == "__main__":
    main()
