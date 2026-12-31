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
import hashlib, mmap, os, re, shutil, struct, subprocess, sys, uuid

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)  # python3 -I leaves it out
import cisoft
import sysfolders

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

OPENCL = '/System/Library/Frameworks/OpenCL.framework/Versions/A/OpenCL'
CD = '/System/Library/Frameworks/CoreDisplay.framework/Versions/A/CoreDisplay'
QC = '/System/Library/Frameworks/QuartzCore.framework/Versions/A/QuartzCore'
SL = '/System/Library/PrivateFrameworks/SkyLight.framework/Versions/A/SkyLight'
TCC = '/System/Library/PrivateFrameworks/TCC.framework/Versions/A/TCC'
XPC = '/usr/lib/system/libxpc.dylib'
CG = '/System/Library/Frameworks/CoreGraphics.framework/Versions/A/CoreGraphics'
DISPATCH = '/usr/lib/system/libdispatch.dylib'
OBJC = '/usr/lib/libobjc.A.dylib'
SPD = '/System/Library/PrivateFrameworks/SpotlightDaemon.framework/Versions/A/SpotlightDaemon'
DISPLAY_STATE = '__ZL32get_current_display_system_statev'
SW_CAPTURE = '__ZN12CompositorSW20CreateCaptureSurfaceE6CGRectjj13WSPixelFormatfbP12CGColorSpacejy'
EXF = '/System/Library/Frameworks/ExtensionFoundation.framework/Versions/A/ExtensionFoundation'
PKIT = '/System/Library/PrivateFrameworks/PlugInKit.framework/Versions/A/PlugInKit'
RB = '/System/Library/PrivateFrameworks/RenderBox.framework/Versions/A/RenderBox'
ASI = '/System/Library/PrivateFrameworks/AppleSystemInfo.framework/Versions/A/AppleSystemInfo'
ROI = '__ZN2CA3OGL18prepare_layers_roiERNS0_8RendererEPNS0_5LayerERKNS0_6GstateEPS4_'

# (image, function, offset in it, old hex, new hex, what) -- INSTALLER_INVENTORY.md section 3 / tools/m27/cache273.md
# old covers the patched instruction, for short patches also a neighbour, so a changed function can't match by chance.
# unwind273 and opencl273 are not in this list: they are data, located by cie_site() and opencl_site(). fix273rf neither:
# sysfolders.py puts our own code behind Security.framework and leads Security's import of statfs to it. Nor fix273ci:
# cisoft.py puts our own code behind CoreImage.framework.
PATCHES = [
    (CD, '__ZN11CoreDisplay16UseIOPresentmentEv', 0x0, '803d16', '31c0c3', 'fix40 CoreDisplay UseIOPresentment() -> false'),
    (CD, '_CoreDisplay_CreateDisplayForCGXDisplayDevice', 0xb1d, '80b84c01000001740a', '80b84c010000019090', 'fix42 MetalDevice assert'),
    (SL, DISPLAY_STATE, 0x4dc, 'e8c030faff41807c243401', '0f1f44000041807c243401', 'fix43 SkyLight display-state header decode'),
    (SL, DISPLAY_STATE, 0xd1b, '83bdf0fcffff05', '83bdf0fcffff7f', 'fix45 mode gate'),
    (SL, DISPLAY_STATE, 0x1293, '83bdd0fdffff04', '83bdd0fdffff7f', 'fix45 record gate'),
    (QC, ROI, 0x103, '0f847b0f0000', '660f1f440000', 'fix63 ogl prepare_layers_roi assert'),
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
    # x86_64 only: a program often ended after CoreGraphics had refused a PDF (see payload.rs). One call -> one long nop
    (CG, '_CGPDFDocumentCreateWithProvider', 0xf4e, '4c89f7e8b61d9700', '0f1f840000000000',
     'fix273pdf CoreGraphics: a refused PDF no longer ends the program'),
    # An OpenGL surface without any area (0x0, 480x0) ended its program at the first frame (Telegram, seconds after its
    # start): a window without pixels has no backing store that could be put into an update, so there was nothing to
    # draw into and no update to end. A width or height below 1 is 1 here, so there is always one pixel:
    #   w = max(w, 1); h = max(h, 1), kept in its slot, where the length of the bits is worked out from it;
    #   on to the running update if there is one (the zero flag on entry), else begin one with (int)w, (int)h
    # Sizes of 1 and more give the numbers they gave before. The rest of the 82 bytes is int3. test_empty_gl.py runs them.
    (SL, '_SLSGetWindowBackingStoreInformation', 0x111,
     'sha256!:2fb06c8821cdf07d93a643e4b0016b37ec6f18476d2e2696b29296e2e31b9e65',
     '48b8000000000000f03f66480f6ed0f20f104580f20f5fc2f20f104d90f20f5fcaf20f114d90754cf2480f2cf0f2480f2cd1eb1ecccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc',
     'fix273gl SkyLight: an empty window lends OpenGL one pixel to draw into'),
    # x86_64 CoreSpotlight has no -[CSSearchQueryContext compiledRankingFactsConfiguration] (arm64 does): skip the one send
    (SPD, '-[SPCoreSpotlightTask _makeSIQueryWithQueryString:queryContext:]', 0x147f, '41ffd748898370010000',
     '31c09048898370010000', 'fix273sq SpotlightDaemon unimplemented compiledRankingFactsConfiguration send -> nil'),
    # written when nothing was sandboxed (fix273m skipped libsecinit's app sandbox), so no extension had a container and
    # both hosts raised "plugin has invalid sandbox or container: error 22". App-sandboxed extensions have one now
    # (AnathemaSandbox), so this only matters for an extension without the app sandbox. SECURITY: this accepts a missing container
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
    # Without Metal RenderBox fills and clips with a "distance" path (the highlight lines of app icons) through a mask that
    # it makes in the path's own units: about 1024 pixels for every icon, however small, then Core Graphics shrinks it.
    # The 59 bytes that make the mask's transform (the path's own, or none) are replaced by the scale of the context:
    #   t = CGContextGetCTM(context); s = max(sqrt(t.a^2 + t.b^2), 1/4); transform = s times the unit matrix (only its scale is used)
    # 1/4 keeps small icons as they were (no pixel differs by more than 12 of 255). The number 1/16 = (1/4)^2 lies in the
    # code as the operand of a mov. The call is relative and belongs to 26C62's cache. test_icon_mask.py runs the bytes.
    (RB, '__ZNK2RB8Coverage4Path15make_image_maskERNS_9CGContextE', 0x11c,
     'sha256:5436c29c99cb5228b272595f7f2bfe99a04c32a9c64aa731e66cfc43c26b393b',
     '498b37488dbdb0faffffe8cd371200660f5a000f59c0f20f7cc0b90000803df30f5f05f4fffffff30f51c00f5ac00f1100660fc6c0010f11401090',
     'fix273im RenderBox makes the line masks of icons at the size they are drawn'),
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

    def stays_writable(self, va):
        """Is this address in a mapping that programs may write to, also after dyld has set the pointers?"""
        for _base, _size, _off, _rel, m in self.maps:
            table, n = struct.unpack_from('<II', m, 0x138)  # mappingWithSlideOffset/Count
            for i in range(n):
                base, size, _o, _so, _ss, flags, _max, prot = struct.unpack_from('<QQQQQQII', m, table + 56 * i)
                if base <= va < base + size:
                    return prot & 2 != 0 and not flags & 4  # 4: const data
        sys.exit(f'address {va:#x} is not in the cache')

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


# OpenCL's path to its CPU engine, whole, with the NUL before and after it
ENGINE = b'\0/System/Library/Frameworks/OpenCL.framework/Libraries/libcldcpuengine.dylib\0'


def opencl_site(cache):
    """opencl273: OpenCL finds no CPU engine, so it offers no CPU device, as on an arm64 Mac.

    Without Metal, Core Image draws with that device: Apple's CVMServer compiles each filter into a library. It writes
    section __compact_unwind of segment __LD into __TEXT and marks the file as made for SDK 27.3; dyld refuses that from
    SDK 27.0 on. Before that the library's signature is refused, because nothing here registers it. So Preview's
    pictures stayed blank on a PC without Metal. Without the device Core Image draws with OpenGL's software renderer
    (in WindowServer with its own, see cisoft.py). With Metal it asks for neither. One letter of the path is changed;
    OpenCL handles an engine it can't load itself.
    Found by its text in OpenCL's strings, not by an address: another text or a second copy stops the build."""
    what = "opencl273 OpenCL finds no CPU engine -> Core Image's software renderer without Metal"
    va, size = cache.section(OPENCL, b'__cstring')
    text = cache.read(va, size)
    new = ENGINE.replace(b'libcld', b'libxld')
    hits = [m.start() for m in re.finditer(b'(?=%s|%s)' % (re.escape(ENGINE), re.escape(new)), text)]
    if len(hits) != 1:
        sys.exit(f'{OPENCL}: its path to the CPU engine is there {len(hits)} times, not once ({what})')
    return va + hits[0], ENGINE.hex(), new.hex(), what


def wanted(have, old, where, what):
    """Whether the patch goes over the bytes have (hex). An old that is a hash (of all the bytes new replaces) belongs to a
    patch macOS runs without: over other code it is left out. With sha256! the patch must fit, and other code stops the build."""
    if old.startswith('sha256!:'):
        if hashlib.sha256(bytes.fromhex(have)).hexdigest() != old[8:]:
            sys.exit(f'{where}: other code than expected ({what}); not the code this patch was made for')
        return True
    if old.startswith('sha256:'):
        same = hashlib.sha256(bytes.fromhex(have)).hexdigest() == old[7:]
        if not same:
            print(f"warning: {where}: other code than expected, Apple's stays as it is (left out: {what})", file=sys.stderr)
        return same
    if not have.startswith(old):
        sys.exit(f'{where}: expected {old}, found {have[:len(old)]} ({what}); not the code this patch was made for')
    return True


def main():
    out = sys.argv[1]
    root = sys.argv[2] if len(sys.argv) > 2 else '/System/Volumes/Preboot/Cryptexes/Rosetta'
    cache = Cache(root)
    found = str(uuid.UUID(bytes=cache.maps[0][4][0x58:0x68]))
    if found != CACHE_UUID:
        sys.exit(f'{root}: dyld cache {found}, not {CACHE_UUID}: this is not the 26C62 cache')
    sites = [(cache.symbol(image, func) + off, old, new, what) for image, func, off, old, new, what in PATCHES]
    todo = {}
    for va, old, new, what in sites + [cie_site(cache), opencl_site(cache)] + sysfolders.sites(cache) + cisoft.sites(cache):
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
                if not wanted(have, old, f'{rel}+{off}', what):
                    continue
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
