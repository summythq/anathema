#!/usr/bin/env python3
"""Compare the code around kernel addresses in two macOS 27 x86_64 builds, instruction by instruction.

usage: kwin.py OLD_KERNEL NEW_KERNEL OLD_ADDR NEW_ADDR [OLD_ADDR NEW_ADDR ...] [--window N]
       kwin.py OLD_KERNEL NEW_KERNEL --patches OLD_patches.rs NEW_patches.rs [--window N]

Addresses are kernel VAs (0xffffff80003e80ee) or loader PAs. With --patches the `va:` entries of two copies of
patches.rs are paired in order (the same table before and after a port). For every pair it disassembles N
instructions (default 40) before and after the address in both kernels, starts the sweep at the symbol before the
address so the instruction boundaries are right, and compares the two listings with rip-relative operands, branch
and call targets and absolute kernel addresses blanked out. "same" means a byte patch written for the old address
means the same thing at the new one: same registers, same struct offsets, same control flow around it. A difference
is printed with its distance from the site: one next to the site needs a look, one 30 instructions away is usually
unrelated. Source line numbers that panic/assert calls load into registers also differ between builds (movl $0x21a,
(%rsp)); ignore those.

The window stops at the start of the function holding the address (the sweep starts at its symbol), so a patch at a
function's first byte only gets the code after it.

Needs clang and otool (Xcode command line tools). Used for the 27.2.1 (26B131) -> 27.3 (26C5056a) loader port: 48
of the 52 patch sites are the same within 40 instructions. The other four: two assert line numbers 34 and 40
instructions away, the padding after a function, and the mach header (not code).
"""
import difflib, os, re, subprocess, sys, tempfile
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from kmap import Kernel, KBASE


def disasm(code):
    """[(offset, text)] for linear-sweep x86-64 disassembly of code"""
    with tempfile.TemporaryDirectory() as d:
        s, o = os.path.join(d, "c.s"), os.path.join(d, "c.o")
        with open(s, "w") as f:
            f.write(".text\n")
            for i in range(0, len(code), 16):
                f.write(".byte " + ",".join(str(x) for x in code[i:i + 16]) + "\n")
        subprocess.check_call(["clang", "-c", "-target", "x86_64-apple-macos12", s, "-o", o])
        out = subprocess.check_output(["otool", "-tV", o]).decode().split("\n")
    res = []
    for line in out:
        m = re.match(r"([0-9a-f]{16})\t(.*)$", line)
        if m:
            res.append((int(m.group(1), 16), m.group(2)))
    return res


def canon(t):
    t = re.sub(r"-?0x[0-9a-f]+\(%rip\)", "[rip]", t)
    t = re.sub(r"0xffffff80[0-9a-f]{8}", "ADDR", t)
    t = re.sub(r"\s+## .*$", "", t)
    t = re.sub(r"^(callq?|jmpq?|j[a-z]+)\s+\S.*", lambda m: m.group(1).rstrip("q") + " T", t)
    return t


def window(k, va, n):
    """canonical texts of the n instructions before and after va, and the index of the one holding va"""
    names, off = k.sym(va)
    code = k.read(va - off, off + 0x300)
    if code is None:
        return None, 0
    ins = disasm(code)
    idx = max(i for i, (a, _) in enumerate(ins) if a <= off)
    lo, hi = max(0, idx - n), min(len(ins), idx + n + 1)
    return [canon(t) for _, t in ins[lo:hi]], idx - lo


def vas(path):
    return [int(x.replace("_", ""), 16) for x in re.findall(r"va:\s*(0x[0-9a-f_]+)", open(path).read(), re.I)]


def main():
    args = sys.argv[1:]
    n = 40
    if "--window" in args:
        i = args.index("--window")
        n = int(args[i + 1])
        del args[i:i + 2]
    if "--patches" in args:
        i = args.index("--patches")
        po, pn = vas(args[i + 1]), vas(args[i + 2])
        assert len(po) == len(pn), "the two tables have %d and %d entries" % (len(po), len(pn))
        pairs = list(zip(po, pn))
        del args[i:i + 3]
        kernels = args[:2]
    else:
        kernels = args[:2]
        nums = [int(a, 0) for a in args[2:]]
        if len(kernels) != 2 or not nums or len(nums) % 2:
            sys.exit(__doc__)
        pairs = list(zip(nums[0::2], nums[1::2]))
    old, new = Kernel(kernels[0]), Kernel(kernels[1])
    same = 0
    for i, (a, b) in enumerate(pairs):
        a, b = (x if x >= KBASE else KBASE + x for x in (a, b))
        (wo, io), (wn, _) = window(old, a, n), window(new, b, n)
        if wo is None or wn is None:
            print("%2d %#x -> %#x: not in a file-backed segment, skipped" % (i, a, b))
            continue
        ops = [o for o in difflib.SequenceMatcher(None, wo, wn, autojunk=False).get_opcodes() if o[0] != "equal"]
        if not ops:
            same += 1
            continue
        near = min(min(abs(x - io) for x in range(i1, max(i2, i1 + 1))) for _, i1, i2, _, _ in ops)
        print("%2d %#x -> %#x: %d differing hunks, nearest %d instructions from the site" % (i, a, b, len(ops), near))
        for _, i1, i2, j1, j2 in ops[:2]:
            print("     old: " + "; ".join(wo[i1:i2][:3])[:110])
            print("     new: " + "; ".join(wn[j1:j2][:3])[:110])
    print("%d of %d sites are the same within %d instructions" % (same, len(pairs), n))


if __name__ == "__main__":
    main()
