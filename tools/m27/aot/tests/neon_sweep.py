#!/usr/bin/env python3
"""Compare every Advanced SIMD and FP instruction m27aot translates with qemu-aarch64.

  neon_sweep.py build DIR     writes DIR/words.txt (every encoding LLVM knows that uses registers 1 to 4, all immediates and
                              element indices), builds DIR/sweep.arm64 for macOS, and DIR/want.txt with qemu's results
  (m27aot DIR/sweep.arm64 -o DIR/sweep.x86 --work w; run it in a macOS 27 guest and bring its output back as DIR/got.txt)
  neon_sweep.py check DIR     compares, by instruction, and says which differences are known

Needs clang, ld.lld, ld64.lld, llvm-objdump, qemu-aarch64 and SDK=path of a macOS SDK. ONLY=regexp picks mnemonics.
m27aot says at translation which of them it cannot translate; those are traps, so leave them out: SKIP=regexp (default: the
BF16, SM3, SM4 and FJCVTZS forms and FRINT32/64 on a scalar, which no Mac with an M1 has, FJCVTZS apart).
For one word: sweep.x86 WORD, and qemu-aarch64 -cpu max DIR/sweep.linux WORD."""
import collections, os, re, struct, subprocess, sys

HERE = os.path.dirname(os.path.abspath(__file__))
SKIP = os.environ.get('SKIP', r'^(bf|sm3|sm4|fjcvtzs|frint(32|64)[xz]\t[sd])')
ONLY = os.environ.get('ONLY', '')
ARCH = '+v8.6a,+fp16fml,+dotprod,+rdm,+complxnum,+aes,+sha2,+sha3,+sm4,+bf16,+i8mm'
# Lanes that are NaN in both may have another sign or payload: these go straight to SSE, whose default NaN is negative.
NAN = set('fabd fadd faddp fdiv fmadd fmax fmaxnm fmaxnmp fmaxp fmin fminnm fminnmp fminp fmla fmls fmsub fmul fnmadd fnmsub fnmul '
          'frecps frsqrts fsqrt fsub'.split())
# FMAXNM and FMINNM take a signalling NaN for a quiet one (the other operand wins); SQADD and friends do not set FPSR.QC.
KNOWN = {'sqadd': 'QC', 'uqadd': 'QC', 'sqsub': 'QC', 'uqsub': 'QC'}


def run(*a, **k):
    return subprocess.run(a, check=True, capture_output=True, **k).stdout


def words(d):
    """(word, text) of the encodings to run."""
    cand = [w for hi in range(1 << 22) for w in [hi << 10 | 2 << 5 | 1]
            if w >> 25 & 7 == 7 or w >> 24 & 0xbf in (0x0c, 0x0d)]
    open(d + '/w.bin', 'wb').write(struct.pack(f'<{len(cand)}I', *cand))
    run('clang', '-target', 'aarch64-linux-gnu', '-c', '-x', 'assembler', '-', '-o', d + '/w.o', input=f'.incbin "{d}/w.bin"'.encode())
    run('llvm-objcopy', '--strip-all', d + '/w.o')  # without the mapping symbol that calls it data
    dis = run('llvm-objdump', '-d', '--no-show-raw-insn', '--mattr=' + ARCH, d + '/w.o').decode()
    text = re.findall(r'^ *[0-9a-f]+: *\t(.*)$', dis, re.M)
    assert len(text) == len(cand)
    out = []
    for w, t in zip(cand, text):
        t = t.strip()
        if '<unknown>' in t or re.search(SKIP, t) or not re.search(ONLY, t.split()[0]):
            continue
        regs = re.findall(r'\b[wxvqdshb](\d+)\b', t.partition('\t')[2])
        if not all(1 <= int(r) <= 4 for r in regs) or re.search(r'\b(sp|[wx]zr)\b', t):
            continue
        if re.search(r'\[x2\], x2', t):  # the base as its own index: the result is an address
            continue
        if t.split()[0] in ('fccmp', 'fccmpe', 'fcsel') and w >> 12 & 15 not in (0, 1, 10, 12):
            continue
        out.append((w, t))
    return out


def asm(ws, u):
    s = ['.text', '.p2align 2'] + [f'f_{w:08x}: .inst 0x{w:08x}\n ret' for w, _ in ws]
    s += ['.section __DATA,__const' if u else '.section .rodata', '.p2align 3', f'.globl {u}sweep_fn', f'{u}sweep_fn:']
    s += [f' .quad f_{w:08x}' for w, _ in ws] + [f'.globl {u}sweep_word', f'{u}sweep_word:'] + [f' .long 0x{w:08x}' for w, _ in ws]
    return '\n'.join(s + [f'.globl {u}sweep_n', f'{u}sweep_n: .long {len(ws)}', ''])


def build(d):
    os.makedirs(d, exist_ok=True)
    ws = words(d)
    open(d + '/words.txt', 'w').writelines(f'{w:08x}\t{t}\n' for w, t in ws)
    src = HERE + '/neon_sweep.c'
    for name, u, flags in [
        ('sweep.linux', '', ['-target', 'aarch64-linux-gnu', '-ffreestanding', '-fno-stack-protector', '-nostdlib', '-static']),
        ('sweep.arm64', '_', ['-target', 'arm64-apple-macos14', '-isysroot', os.environ['SDK']]),
    ]:
        open(d + '/ops.S', 'w').write(asm(ws, u))
        run('clang', *flags, '-fuse-ld=lld', '-O1', src, d + '/ops.S', '-o', f'{d}/{name}')
    open(d + '/want.txt', 'wb').write(run('qemu-aarch64', '-cpu', 'max', d + '/sweep.linux'))
    print(len(ws), 'instructions,', len({t.split()[0] for _, t in ws}), 'mnemonics')


def check(d):
    read = lambda f: dict(l.split() for l in open(f'{d}/{f}') if re.match(r'[0-9a-f]{8} ', l))
    want, got = read('want.txt'), read('got.txt')
    text = dict(l.rstrip('\n').split('\t', 1) for l in open(d + '/words.txt'))
    bad = collections.defaultdict(list)
    for w in want:
        if got.get(w) != want[w]:
            bad[text[w].split()[0]].append(w)
    new = 0
    for m, ws in sorted(bad.items()):
        why = 'known: NaN sign or payload' if m in NAN else 'known: ' + KNOWN[m] if m in KNOWN else 'WRONG'
        new += why == 'WRONG'
        print(f'{m:10} {len(ws):4} differ, {why}: {ws[0]} {text[ws[0]]}')
    print(len(want), 'instructions,', sum(map(len, bad.values())), 'differ,', new, 'mnemonics unexplained')
    return new


if __name__ == '__main__':
    if len(sys.argv) != 3 or sys.argv[1] not in ('build', 'check'):
        sys.exit(__doc__)
    sys.exit(build(sys.argv[2]) if sys.argv[1] == 'build' else check(sys.argv[2]))
