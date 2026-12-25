#!/usr/bin/env python3
"""Build the target's x86_64 dyld shared caches from the host's Rosetta cryptex: patch, then re-sign with 4 KiB pages.

usage: gen_cache.py OUTDIR [ROSETTA_ROOT]
ROSETTA_ROOT may also be an earlier build of this payload cache (a host that has moved past 26C62 has no original
cache left): patches already present are skipped, missing ones applied, and every file is re-signed again.
50-payload.sh passes $CACHE_SRC here when it is set.

Writes OUTDIR/<rel> for every cache file in CACHES (rel = path on the target), ready to drop on the target as is.
A patch names a function in the cache, not a file offset: the cache's own symbol tables give the address, and the bytes
there must be the expected original ones (or the replacement). Any difference stops the build: that function changed
and the patch has to be looked at again (../PORT-26C62.md).

Re-signing (the x86_64 kernel rejects the Rosetta caches' 16 KiB pages): tools/m27/resign_cache.py computes a 4 KiB
code directory over the patched file; the new superblob is written at codeSignatureOffset (overwriting, the file grows
if it is bigger, exactly like the fix passes' `dd conv=notrunc`) and its size at header offset 0x30.
"""
import mmap, os, shutil, struct, subprocess, sys, uuid

HERE = os.path.dirname(os.path.abspath(__file__))
RESIGN = os.path.normpath(os.path.join(HERE, '..', '..', 'resign_cache.py'))

# the x86_64 cache of builds.conf's M27_BUILD (26C62). The symbol lookup would also patch a newer host's cache without
# complaint, and the target must not get another build's cache, so a new target updates this too.
CACHE_UUID = '2faf0e8b-2109-3e8d-a587-e0885e369d8f'

MAIN = 'System/Library/dyld/dyld_shared_cache_x86_64'
SPLIT = [MAIN] + [f'{MAIN}.0{i}' for i in range(1, 7)]  # one cache in seven files
CACHES = SPLIT + [
    'System/DriverKit/System/Library/dyld/dyld_shared_cache_x86_64',
    'System/DriverKit/System/Library/dyld/dyld_shared_cache_x86_64.symbols',
]

CD = '/System/Library/Frameworks/CoreDisplay.framework/Versions/A/CoreDisplay'
QC = '/System/Library/Frameworks/QuartzCore.framework/Versions/A/QuartzCore'
SL = '/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/SkyLight'
TCC = '/System/Library/PrivateFrameworks/TCC.framework/Versions/A/TCC'
SECINIT = '/usr/lib/system/libsystem_secinit.dylib'
SANDBOX = '/usr/lib/system/libsystem_sandbox.dylib'
XPC = '/usr/lib/system/libxpc.dylib'
DISPATCH = '/usr/lib/system/libdispatch.dylib'
OBJC = '/usr/lib/libobjc.A.dylib'
SPD = '/System/Library/PrivateFrameworks/SpotlightDaemon.framework/Versions/A/SpotlightDaemon'
DISPLAY_STATE = '__ZL32get_current_display_system_statev'
SW_CAPTURE = '__ZN12CompositorSW20CreateCaptureSurfaceE6CGRectjj13WSPixelFormatfbP12CGColorSpacejy'
EXF = '/System/Library/Frameworks/ExtensionFoundation.framework/Versions/A/ExtensionFoundation'
PKIT = '/System/Library/PrivateFrameworks/PlugInKit.framework/Versions/A/PlugInKit'
ASI = '/System/Library/PrivateFrameworks/AppleSystemInfo.framework/Versions/A/AppleSystemInfo'
ROI = '__ZN2CA3OGL18prepare_layers_roiERNS0_8RendererEPNS0_5LayerERKNS0_6GstateEPS4_'

# (image, function, offset in it, old hex, new hex, what) -- INSTALLER_INVENTORY.md section 3 / tools/m27/cache273.md
# old covers the patched instruction, for short patches also a neighbour, so a changed function can't match by chance.
# unwind273 is not in this list: it is data, located by cie_site().
PATCHES = [
    (CD, '__ZN11CoreDisplay16UseIOPresentmentEv', 0x0, '803d16', '31c0c3', 'fix40 CoreDisplay UseIOPresentment() -> false'),
    (CD, '_CoreDisplay_CreateDisplayForCGXDisplayDevice', 0xb1d, '80b84c01000001740a', '80b84c010000019090', 'fix42 MetalDevice assert'),
    (SL, DISPLAY_STATE, 0x4dc, 'e8c030faff41807c243401', '0f1f44000041807c243401', 'fix43 SkyLight display-state header decode'),
    (SL, DISPLAY_STATE, 0xd1b, '83bdf0fcffff05', '83bdf0fcffff7f', 'fix45 mode gate'),
    (SL, DISPLAY_STATE, 0x1293, '83bdd0fdffff04', '83bdd0fdffff7f', 'fix45 record gate'),
    (QC, ROI, 0x103, '0f847b0f0000', '660f1f440000', 'fix63 ogl prepare_layers_roi assert'),
    (SECINIT, '__libsecinit_initializer', 0x87, '84c0741c', '84c0eb1c', 'fix273m libsecinit skip AppSandbox'),
    (SANDBOX, '_sandbox_init_with_parameters', 0x0, '554889e5', '31c0c390', 'fix273m sandbox_init_with_parameters -> 0'),
    (SANDBOX, '_sandbox_apply_bytecode', 0x0, '554889e5', '31c0c390', 'fix273m sandbox_apply_bytecode -> 0'),
    (TCC, '_TCCAccessLaunchDisclosurePromptIfNeeded', 0x0, '554889e5', 'c34889e5', 'fix273o TCCAccessLaunchDisclosurePromptIfNeeded -> ret'),
    (XPC, '__xpc_objc_main', 0xe0, '85c07510', '85c0eb10', 'fix273y libxpc _xpc_objc_main sandbox_check trap skipped'),
    (SL, '__XSecureCursorPositionTakeAssertion', 0x5e, '84c0742e', '84c0eb2e', 'fix273cs SkyLight XSecureCursorPositionTakeAssertion always refused (a UserNotificationCenter alert took it and then every app activation was denied)'),
    # Without a graphics driver the window server copies the screen by processor. A capture that asks for extended range
    # (Digital Color Meter always does) gets WSPixelFormat 7, half float, which that code cannot draw into:
    # WSCompositeDestinationCreateWithIOSurface aborted the window server and the person was back at the login window.
    # Here the software surface is made 4 (BGRA8) instead. The same 30 bytes set the same arguments as before, with one
    # store shorter, to make room. The second patch gives the IOSurface the format the surface remembers.
    (SL, SW_CAPTURE, 0x4e, '31c04889442428c7442420000000004889df4489f64589fe4489ea4489f9',
     '31c04889442428894424204889df4489f64489ea4489f980f9077502b104',
     'fix273hf SkyLight software screen capture has no half float: ask for BGRA8'),
    (SL, SW_CAPTURE, 0xd0, '4489f2', '8b5350', 'fix273hf SkyLight software capture IOSurface takes the format the surface holds'),
    # x86_64 CoreSpotlight has no -[CSSearchQueryContext compiledRankingFactsConfiguration] (arm64 does): skip the one send
    (SPD, '-[SPCoreSpotlightTask _makeSIQueryWithQueryString:queryContext:]', 0x147f, '41ffd748898370010000',
     '31c09048898370010000', 'fix273sq SpotlightDaemon unimplemented compiledRankingFactsConfiguration send -> nil'),
    # nothing is sandboxed here (fix273m), so an extension has no container and both hosts raise "plugin has invalid
    # sandbox or container: error 22": every app extension died at launch. SECURITY: this accepts a missing container
    # only when the extension's own executable (proc_pidpath) is under /System, and not under /System/V(olumes).
    # /System is root-writable on Anathema: the point is that only root can add an extension that skips the check.
    # Every other extension is refused as before. Replaces the refusal's log-and-zero block with:
    #   flag = proc_pidpath(...) != 0 && !strncmp(path, "/System/", 8) && path[8] != 'V'
    # A failed proc_pidpath refuses (the buffer is not read). cdq + mov dh,4 is edx = 0x400, in the room there is.
    # The call targets are relative and belong to 26C62's cache (main() checks its UUID and the old bytes).
    (EXF, '-[EXPKService checkEnvironment:]', 0x5e,
     'bf04000000e8a5fe10004889c7e80dfe10004989c64889c7be10000000e84bfe100084c00f85670100004c89f7ff15125f0b3031dbeb13',
     'e880a969f399b604974c89f6e81ebc69f391e31748b82f53797374656d2f4939060f94c341807e0856750231dbeb1b9090909090909090',
     'fix273pk ExtensionFoundation /System extension without a sandbox container accepted'),
    (PKIT, '_pkIsServiceAccount', 0xbd9a,
     'bf04000000e87ce5fdff4889c7e8c27a01004989c64889c7be10000000e8f47a010084c00f856b0100004c89f7ff15231af4274531e4eb14',
     'e8916452eb99b604974c8db5d0fbffff4c89f6e8287752eb91e31848b82f53797374656d2f493906410f94c441807e085675034531e4eb14',
     'fix273pk PlugInKit /System extension without a sandbox container accepted'),
    # AppleSystemInfo names an x86 processor from a table of the chips Apple sold, any other reads "Unknown". The whole
    # function is replaced by cpuname.c (cpuname.bin, its two calls pointed at 26C62's cache), 547 bytes in the 549 it had.
    # test_cpuname.py runs those bytes and checks that they are the ones below.
    (ASI, '_CopyCPUKind', 0x0, '554889e54157415641554154534883ec184189fd488b059d',
     '5541574156534881ecb80000004c8d7c244849c7073f00000048b86d6163686465702e488dbc249000000048890748b86370752e6272616e4889470848b8645f737472696e674889471048c747180000000031db4c8d7424504c89f64c89fa31c94531c0e8c91c000085c00f95c1498b074883f8400f93c208ca0f8552010000c6440450004889e0410fb60e83f92874424863d385c90f849300000083f9400f848a00000080f977400f94c685db400f95c74020f74080ff017550807c02ff207559410fb6760183fe2f746383fe69745eeb48410fb6560183ca2083fa74740583fa72753641807e0229740741807e032975284c89f141807e010074094c8d710180392975ed4989ceeb1880f920750b85db7417807c02ff2074084863d3ffc3880c1449ffc6e95dffffff31dbebf4ffc34889d04883e801720effcb807c14ff204889c274eeeb0231db4989e6ba204350554c89f789dee8870000008d6bfc85c00f44eb48ba6f636573736f72004c89f789eee86b00000085c0743683c5f64889e748ba2d436f726500000089eee85000000085c0741b4863cd6aff5d4889c84883e801720c807c0cff204889c175f089c585ed7e1a89e8c60404004889e631ffba00010008e88f1a00004889c3eb0231db4889d84881c4b80000005b415e415f5dc34889d14889d048c1e83848c1e2084885c074ed89f26a015e4885c9742031c085d27e19440fbe4417ff48ffca4989c949c1f93848c1e1084539c174dcc389f0c3',
     'fix273cn AppleSystemInfo processor name from the processor'),
    # QuartzCore's software renderer: a flattened layer is drawn into an IOSurface that create_surface_from_iosurface wraps.
    # MetalContext's version registers the surface with its context (track_surface), SWContext's does not, so the next call,
    # push_surface, always aborts: "found != slist->end ()". WindowServer composites in software when a display goes to sleep
    # (CoreDisplay takes a picture of the desktop first) and before there is a Metal device. The lock screen has such layers:
    # it took WindowServer and every open program with it as soon as it went dark. Same calls plus track_surface: swsurface.s.
    (QC, '__ZN2CA3OGL9SWContext29create_surface_from_iosurfaceEiiiP11__IOSurface', 0x0, '554889e54157415641554154535083fe01757b4c89c34189',
     '554889e541574156415541545357ffce757c4189d74189ce4c89c34c89c731d2e8e5ce200085c075654889dfe831ce20004989c44889dfe83ece20004989c54889dfe857ce20006a00504889dfe88ece20004189c14c89e64c89ea4489f94589f0e874feffff4885c07425488998c00000004889df4889c3e8a1bd2000488b7dd04889dee8b144f4ff4889d8eb0231c0488d65d85b415c415d415e415f5dc3',
     'fix273fl QuartzCore software renderer tracks the surface of a flattened layer'),
]


class Cache:
    """The split x86_64 cache under root: addresses, images, their symbols and sections."""

    def __init__(self, root):
        self.maps = []  # (vmaddr, size, file offset, rel, mmap)
        for rel in SPLIT:
            with open(os.path.join(root, rel), 'rb') as f:
                m = mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ)
            table, n = struct.unpack_from('<II', m, 0x10)  # mappingOffset/Count
            for i in range(n):
                va, size, off = struct.unpack_from('<QQQ', m, table + 32 * i)
                self.maps.append((va, size, off, rel, m))
        m = self.maps[0][4]
        table, n = struct.unpack_from('<II', m, 0x1c0)  # imagesOffset/Count
        self.images = {}
        for i in range(n):
            va, _mtime, _inode, path = struct.unpack_from('<QQQI', m, table + 32 * i)
            self.images[m[path:m.find(b'\0', path)].decode()] = va

    def loc(self, va):
        for base, size, off, rel, m in self.maps:
            if base <= va < base + size:
                return rel, off + va - base, m
        sys.exit(f'address {va:#x} is not in the cache')

    def read(self, va, n):
        _rel, off, m = self.loc(va)
        return m[off:off + n]

    def load_commands(self, image):
        if image not in self.images:
            sys.exit(f'{image} is not in the cache')
        va = self.images[image]
        n, size = struct.unpack('<II', self.read(va + 16, 8))
        lc, p = self.read(va + 32, size), 0
        for _ in range(n):
            cmd, size = struct.unpack_from('<II', lc, p)
            yield cmd, lc[p:p + size]
            p += size

    def symbol(self, image, name):
        for cmd, c in self.load_commands(image):
            if cmd == 0x19 and c[8:24].rstrip(b'\0') == b'__LINKEDIT':
                le_va, _vmsize, le_off = struct.unpack_from('<QQQ', c, 24)
            elif cmd == 2:  # LC_SYMTAB
                symoff, nsyms, stroff, _strsize = struct.unpack_from('<IIII', c, 8)
        _rel, strs, m = self.loc(le_va + stroff - le_off)
        want = name.encode() + b'\0'
        hits = {value for strx, ntype, _sect, _desc, value
                in struct.iter_unpack('<IBBHQ', self.read(le_va + symoff - le_off, 16 * nsyms))
                if ntype & 0xee == 0x0e and m[strs + strx:strs + strx + len(want)] == want}  # defined, not a stab
        if len(hits) != 1:
            sys.exit(f'{image}: {len(hits)} symbols named {name}')
        return hits.pop()

    def section(self, image, name):
        for cmd, c in self.load_commands(image):
            if cmd == 0x19:
                for i in range(struct.unpack_from('<I', c, 64)[0]):
                    s = c[72 + 80 * i:152 + 80 * i]
                    if s[:16].rstrip(b'\0') == name:
                        return struct.unpack_from('<QQ', s, 32)
        sys.exit(f'{image}: no section {name.decode()}')


def cie_site(cache):
    """unwind273: libdispatch's one 'zPR' CIE (the _dispatch_client_callout* FDEs) takes its personality through a slot
    that holds its own CFA bytes; point it (pcrel sdata4) straight at ___objc_personality_v0. tools/m27/ehscan.py checks
    every CIE of a cache."""
    what = 'unwind273 libdispatch CIE personality -> ___objc_personality_v0'
    va, size = cache.section(DISPATCH, b'__eh_frame')
    eh = cache.read(va, size)
    i = eh.find(b'zPR\0')
    # code and data alignment, return register, augmentation length; the personality encoding and value follow
    if i < 0 or eh.find(b'zPR\0', i + 1) >= 0 or eh[i + 4:i + 8] != bytes.fromhex('01781006'):
        sys.exit(f'{DISPATCH}: the zPR CIE is not the expected one ({what})')
    at = va + i + 8
    new = b'\x1b' + struct.pack('<i', cache.symbol(OBJC, '___objc_personality_v0') - (at + 1))
    return at, '9b04000000', new.hex(), what


def main():
    out = sys.argv[1]
    root = sys.argv[2] if len(sys.argv) > 2 else '/System/Volumes/Preboot/Cryptexes/Rosetta'
    cache = Cache(root)
    found = str(uuid.UUID(bytes=cache.maps[0][4][0x58:0x68]))
    if found != CACHE_UUID:
        sys.exit(f'{root}: dyld cache {found}, not {CACHE_UUID}: this is not the 26C62 cache')
    sites = [(cache.symbol(image, func) + off, old, new, what) for image, func, off, old, new, what in PATCHES]
    todo = {}
    for va, old, new, what in sites + [cie_site(cache)]:
        rel, off, _m = cache.loc(va)
        todo.setdefault(rel, []).append((off, old, new, what))
    for rel in CACHES:
        src, dst = os.path.join(root, rel), os.path.join(out, rel)
        os.makedirs(os.path.dirname(dst), exist_ok=True)
        shutil.copyfile(src, dst + '.tmp')
        with open(dst + '.tmp', 'r+b') as f:
            for off, old, new, what in todo.get(rel, []):
                f.seek(off)
                # new may be longer than old, which then says how the replaced function begins
                have = f.read(len(new) // 2).hex()
                if have == new:
                    # rebuilding from an earlier payload cache (the host may have moved past 26C62): already there
                    print(f'already {rel}+{off} {what}')
                    continue
                if not have.startswith(old):
                    sys.exit(f'{rel}+{off}: expected {old}, found {have[:len(old)]} ({what}); not the code this patch was made for')
                f.seek(off)
                f.write(bytes.fromhex(new))
                print(f'patched {rel}+{off} {old}->{new} {what}')
        r = subprocess.run([sys.executable, RESIGN, dst + '.tmp', dst + '.tmp'], capture_output=True, text=True, check=True)
        sig = open(dst + '.tmp.sig', 'rb').read()
        with open(dst + '.tmp', 'r+b') as f:
            hdr = f.read(0x38)
            sig_off = struct.unpack_from('<Q', hdr, 0x28)[0]
            f.seek(sig_off)
            f.write(sig)
            f.seek(0x30)
            f.write(struct.pack('<Q', len(sig)))
        os.remove(dst + '.tmp.sig')
        os.chmod(dst + '.tmp', 0o755)
        os.replace(dst + '.tmp', dst)
        print('signed', rel, r.stdout.strip())


if __name__ == '__main__':
    main()
