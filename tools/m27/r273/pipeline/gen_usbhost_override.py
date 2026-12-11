#!/usr/bin/env python3
"""Make the IOUSBHostFamily override USB audio needs (M27_AUDIO=1).

usage: gen_usbhost_override.py OUT.kext SRC_IOUSBHostFamily.kext

The kext collection uses the Tahoe (25G342) IOUSBHostFamily. macOS 27 userspace (IOUSBHost.framework,
-[IOUSBHostObject dataWithCapacity:options:error:]) calls external method 10 (_createIOBuffer) on the
AppleUSBHostFramework{Interface,Device}Client with two scalar inputs (capacity, options); the Tahoe dispatch
tables declare one, so IOUserClient::externalMethod refuses the call with kIOReturnBadArgument (0xe00002c2) and
usbaudiod can never start a stream. The 27.3 kext declares two. Tahoe's handler only reads input[0], so this
sets checkScalarInputCount of entry 10 to 2 in both tables. Pure Python (no Apple tools), so it runs on Linux.
"""
import os, shutil, struct, sys

TABLES = (b'__ZN36AppleUSBHostFrameworkInterfaceClient8sMethodsE', b'__ZN33AppleUSBHostFrameworkDeviceClient8sMethodsE')
HANDLER = b'__ZN27AppleUSBHostFrameworkClient15_createIOBufferEPS_PvP25IOExternalMethodArguments'
SEL, ENTRY = 10, 24  # IOExternalMethodDispatch: func ptr, scalarIn, structIn, scalarOut, structOut (u32 each)


def x86_slice(d):
    if struct.unpack_from('>I', d)[0] == 0xcafebabe:
        n = struct.unpack_from('>I', d, 4)[0]
        for i in range(n):
            cpu, _sub, off, size, _al = struct.unpack_from('>iiIII', d, 8 + 20 * i)
            if cpu == 0x01000007:
                return off
        sys.exit('no x86_64 slice')
    if struct.unpack_from('<I', d)[0] == 0xfeedfacf and struct.unpack_from('<i', d, 4)[0] == 0x01000007:
        return 0
    sys.exit('not an x86_64 Mach-O')


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    out, src = sys.argv[1], sys.argv[2]
    if os.path.exists(out):
        shutil.rmtree(out)
    shutil.copytree(src, out)
    exe = os.path.join(out, 'Contents', 'MacOS', 'IOUSBHostFamily')
    d = bytearray(open(exe, 'rb').read())
    base = x86_slice(d)
    ncmds = struct.unpack_from('<I', d, base + 16)[0]
    p, segs, syms = base + 32, [], {}
    for _ in range(ncmds):
        cmd, size = struct.unpack_from('<II', d, p)
        if cmd == 0x19:  # LC_SEGMENT_64
            vm, vs, fo = struct.unpack_from('<QQQ', d, p + 24)
            segs.append((vm, vs, fo))
        elif cmd == 0x2:  # LC_SYMTAB
            symoff, nsyms, stroff, _ = struct.unpack_from('<IIII', d, p + 8)
            for i in range(nsyms):
                strx, typ, _sect, _desc, val = struct.unpack_from('<IBBHQ', d, base + symoff + 16 * i)
                if typ & 0x0e == 0x0e:  # N_SECT
                    s = base + stroff + strx
                    syms[bytes(d[s:d.index(0, s)])] = val
        p += size

    def off(va):
        for vm, vs, fo in segs:
            if vm <= va < vm + vs:
                return base + fo + va - vm
        sys.exit('address %#x not in any segment' % va)

    fn = syms.get(HANDLER) or sys.exit('createIOBuffer handler not found')
    for t in TABLES:
        va = syms.get(t) or sys.exit('table %s not found' % t.decode())
        e = off(va + SEL * ENTRY)
        ptr, sin = struct.unpack_from('<QI', d, e)
        if ptr != fn:
            sys.exit('%s entry %d is %#x, expected _createIOBuffer %#x' % (t.decode(), SEL, ptr, fn))
        if sin == 2:
            print('%s: already 2' % t.decode())
            continue
        if sin != 1:
            sys.exit('%s entry %d scalarIn is %d, expected 1' % (t.decode(), SEL, sin))
        struct.pack_into('<I', d, e + 8, 2)
        print('%s: entry %d scalarIn 1 -> 2' % (t.decode(), SEL))
    open(exe, 'wb').write(d)


main()
