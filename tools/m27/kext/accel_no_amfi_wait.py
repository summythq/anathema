#!/usr/bin/env python3
"""Make IOAcceleratorFamily2's IOAccelShared2::copyEntitlements return NULL at once (opt-in, for a local override copy).

usage: accel_no_amfi_wait.py PATH   (the kext bundle or its executable; patched in place, run it on an ext_ovr copy)

copyEntitlements waits up to 10 s (waitForMatchingService) for an IOService named AppleMobileFileIntegrity and then
asks it for the process's entitlements. A collection that links AMFI codeless has no such service, so every call
sleeps the full 10 s and then returns NULL (read from the 25G342 family; other builds are untested). Returning NULL
right away gives the same result without the wait. Do not use it where an AppleMobileFileIntegrity service exists:
there the real entitlements would be lost.

The function is found by its exported symbol, not by an offset, and patched only if it still starts with the frame
setup (push rbp; mov rbp, rsp). A second run finds the patch and changes nothing.
"""
import os, plistlib, struct, sys

SYMBOL = b'__ZN14IOAccelShared216copyEntitlementsEv'
PROLOGUE = bytes.fromhex('554889e5')
STUB = bytes.fromhex('31c0c3')  # xor eax, eax; ret
MH_MAGIC_64, CPU_X86_64, LC_SYMTAB, LC_SEGMENT_64 = 0xFEEDFACF, 0x01000007, 0x2, 0x19
N_TYPE, N_SECT = 0x0E, 0x0E


def symbol_offset(d, name):
    """file offset of a defined symbol in a thin x86_64 Mach-O"""
    magic, cpu, _, _, ncmds, _ = struct.unpack_from('<IiiIII', d, 0)
    if magic != MH_MAGIC_64 or cpu != CPU_X86_64:
        raise ValueError('not a thin x86_64 Mach-O')
    o, segs, symtab = 32, [], None
    for _ in range(ncmds):
        cmd, size = struct.unpack_from('<II', d, o)
        if cmd == LC_SEGMENT_64:
            segs.append(struct.unpack_from('<QQQQ', d, o + 24))  # vmaddr, vmsize, fileoff, filesize
        elif cmd == LC_SYMTAB:
            symtab = struct.unpack_from('<IIII', d, o + 8)  # symoff, nsyms, stroff, strsize
        o += size
    if not symtab:
        raise ValueError('no symbol table')
    symoff, nsyms, stroff, strsize = symtab
    for i in range(nsyms):
        strx, ntype, _, _, value = struct.unpack_from('<IBBHQ', d, symoff + 16 * i)
        if ntype & N_TYPE != N_SECT or strx >= strsize:
            continue
        s = stroff + strx
        if d[s:d.index(b'\0', s)] != name:
            continue
        for vmaddr, _, fileoff, filesize in segs:
            if vmaddr <= value < vmaddr + filesize:
                return fileoff + value - vmaddr
        raise ValueError('symbol %s lies outside the file' % name.decode())
    raise ValueError('symbol %s not found' % name.decode())


def patch(d):
    """returns (new bytes, 'patched' | 'already patched')"""
    off = symbol_offset(d, SYMBOL)
    if d[off:off + len(STUB)] == STUB:
        return d, 'already patched'
    if d[off:off + len(PROLOGUE)] != PROLOGUE:
        raise ValueError('copyEntitlements does not start with push rbp; mov rbp, rsp (%s) - another build?'
                         % d[off:off + 8].hex())
    return d[:off] + STUB + d[off + len(STUB):], 'patched'


def executable(path):
    if not os.path.isdir(path):
        return path
    with open(os.path.join(path, 'Contents/Info.plist'), 'rb') as f:
        return os.path.join(path, 'Contents/MacOS', plistlib.load(f)['CFBundleExecutable'])


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    exe = executable(sys.argv[1])
    with open(exe, 'rb') as f:
        d = f.read()
    try:
        new, what = patch(d)
    except ValueError as e:
        sys.exit('%s: %s' % (exe, e))
    if new != d:
        with open(exe, 'wb') as f:
            f.write(new)
    print('%s: copyEntitlements %s' % (exe, what))


if __name__ == '__main__':
    main()
