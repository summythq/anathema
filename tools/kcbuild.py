#!/usr/bin/env python3
"""link intel kexts into one prelinked block for the anathema loader (no kmutil needed).

usage: kcbuild.py --kernel KERNEL --ext DIR [--ext DIR2 ...] --out kc.bin --base 0xffffff8002000000 ROOT_ID [ROOT_ID ...]
       --override BUNDLE_ID=PATH_TO.kext   (use this bundle instead of the one in --ext)
       --kpi warn|error   (imports outside a kext's KPI sets and libraries: list them, or fail)
"""
import bisect
import argparse, os, re, struct, sys, plistlib, glob, base64

KBASE = 0xffffff8000000000
MH_DYLIB_IN_CACHE = 0x80000000
PAGE = 0x4000


def macho_slice(d):
    if d[:4] == b"\xca\xfe\xba\xbe":
        n = struct.unpack(">I", d[4:8])[0]
        for i in range(n):
            ct, cs, off, sz, al = struct.unpack(">iiIII", d[8 + 20 * i:28 + 20 * i])
            if ct == 0x01000007:
                return bytearray(d[off:off + sz])
        return None
    if d[:4] == b"\xcf\xfa\xed\xfe" and struct.unpack_from("<i", d, 4)[0] == 0x01000007:
        return bytearray(d)
    return None


class Macho:
    def __init__(self, data):
        self.d = data
        magic, ct, cs, ft, nc, sc, fl = struct.unpack_from("<IiiIIII", data, 0)
        self.ncmds, self.flags_off = nc, 24
        self.segs, self.sects = [], []
        self.sym = self.dy = None
        off = 32
        for _ in range(nc):
            c, s = struct.unpack_from("<II", data, off)
            if c == 0x19:
                nm = data[off + 8:off + 24].split(b"\0")[0].decode()
                vm, vs, fo, fs = struct.unpack_from("<QQQQ", data, off + 24)
                ns = struct.unpack_from("<I", data, off + 64)[0]
                self.segs.append(dict(name=nm, vm=vm, vs=vs, fo=fo, fs=fs, lc=off, ns=ns))
                so = off + 72
                for i in range(ns):
                    sn = data[so:so + 16].split(b"\0")[0].decode()
                    addr, size = struct.unpack_from("<QQ", data, so + 32)
                    self.sects.append(dict(seg=nm, name=sn, addr=addr, size=size, lc=so))
                    so += 80
            elif c == 2:
                self.sym = struct.unpack_from("<IIII", data, off + 8)
            elif c == 0xb:
                self.dy = struct.unpack_from("<18I", data, off + 8)
            off += s

    def sym_at(self, i):
        so, ns, sto, sts = self.sym
        n_strx, n_type, n_sect, n_desc, n_value = struct.unpack_from("<IBBHQ", self.d, so + 16 * i)
        e = self.d.index(b"\0", sto + n_strx)
        return self.d[sto + n_strx:e].decode(), n_type, n_desc, n_value

    def exports(self):
        out = {}
        if not self.dy:
            return out
        for i in range(self.dy[2], self.dy[2] + self.dy[3]):
            nm, t, de, v = self.sym_at(i)
            if t & 0x0e == 0x0e:
                out[nm] = v
        return out

    def find_sym(self, name):
        so, ns, sto, sts = self.sym
        for i in range(ns):
            nm, t, de, v = self.sym_at(i)
            if nm == name and (t & 0x0e) == 0x0e:
                return v
        return None


def kernel_symbols(k):
    so, ns, sto, sts = k.sym
    out = {}
    ext = {}
    for i in range(ns):
        nm, t, de, v = k.sym_at(i)
        if (t & 0x0e) == 0x0e:
            if t & 1:
                ext[nm] = v
            else:
                out.setdefault(nm, v)
    out.update(ext)
    return out


# kcbuild resolves against the whole kernel and a dependency's dependencies, so a private kernel symbol links here
# and kmutil refuses it. kpi_check lists those imports; it never changes what a symbol resolves to.
# Mirrors crates/anathema-kc/src/kpi.rs.
WHOLE_KERNEL = "com.apple.kernel"  # the old whole-kernel library: kxld still honours it


def symbol_set(m):
    """names a KPI symbol set file (System.kext/PlugIns/*) exports: its undefined and indirect externals"""
    out = set()
    for i in range(m.sym[1] if m.sym else 0):
        nm, t, de, v = m.sym_at(i)
        if t & 1 and (t & 0x0e) in (0x00, 0x0a):
            out.add(nm)
    return out


def kext_imports(m):
    """undefined externals (the dysymtab undef range), in table order, once each"""
    out = []
    if m.dy:
        for i in range(m.dy[4], m.dy[4] + m.dy[5]):
            nm, t, de, v = m.sym_at(i)
            if (t & 0x0e) == 0 and nm not in out:
                out.append(nm)
    return out


def kpi_check(imports, reach, sets, kexts, ksyms):
    """(symbol, why) for each import no library in `reach` (the kext's libraries and theirs, which kmutil also
    searches: IOAHCIBlockStorage takes _get_bsdtask_info from kpi.unsupported that way) provides. symbols nothing
    defines are left out: UNRESOLVED has them"""
    def provides(lib, sym):
        s = sets.get(lib, kexts.get(lib))
        return s is not None and sym in s
    whole = WHOLE_KERNEL in reach
    out = []
    for sym in imports:
        if any(provides(lib, sym) for lib in reach) or (whole and sym in ksyms):
            continue
        prov = [lib for lib in sorted(sets) if sym in sets[lib]] + [lib for lib in sorted(kexts) if sym in kexts[lib]]
        if prov:
            why = "in %s, not in OSBundleLibraries" % prov[0]
        elif sym in ksyms:
            why = "kernel only, in no KPI set"
        else:
            continue
        out.append((sym, why))
    return out


def find_bundles(roots):
    found = {}
    for root in roots:
        for dp, dn, fn in os.walk(root):
            dn.sort()  # walk in name order: the same collection on APFS, ext4 and NTFS
            if dp.endswith(".kext") and os.path.exists(os.path.join(dp, "Contents", "Info.plist")):
                p = os.path.join(dp, "Contents", "Info.plist")
            elif dp.endswith(".kext") and os.path.exists(os.path.join(dp, "Info.plist")):
                p = os.path.join(dp, "Info.plist")
            else:
                continue
            try:
                info = plistlib.load(open(p, "rb"))
            except Exception:
                continue
            bid = info.get("CFBundleIdentifier")
            if bid and bid not in found:
                found[bid] = dict(path=dp, plist=p, info=info, root=root)
    return found


def esc(s):
    return s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


def xml(v):
    """without indentation, a tenth less: there is only so much room for it"""
    if isinstance(v, bool):
        return "<true/>" if v else "<false/>"
    if isinstance(v, int):
        if v < 0:
            v &= 0xffffffffffffffff
        return '<integer size="64">%d</integer>' % v
    if isinstance(v, float):
        return "<real>%r</real>" % v
    if isinstance(v, str):
        return "<string>%s</string>" % esc(v)
    if isinstance(v, (bytes, bytearray)):
        return "<data>%s</data>" % base64.b64encode(bytes(v)).decode()
    if isinstance(v, list):
        return "<array>\n" + "\n".join(xml(x) for x in v) + "\n</array>"
    if isinstance(v, dict):
        out = ["<dict>"]
        for k, x in v.items():
            out.append("<key>%s</key>" % esc(str(k)))
            out.append(xml(x))
        out.append("</dict>")
        return "\n".join(out)
    if hasattr(v, "isoformat"):
        return "<string>%s</string>" % v.isoformat()
    return "<string>%s</string>" % esc(str(v))


def reserved_slot_class(sym):
    """`Class` for a padding method `Class::_RESERVEDClassN()`, else None."""
    m = re.match(r"__ZN(\d+)", sym)
    if not m:
        return None
    n = int(m.group(1))
    cls, rest = sym[m.end():m.end() + n], sym[m.end() + n:]
    m = re.match(r"(\d+)", rest)
    if not m:
        return None
    method, tail = rest[m.end():m.end() + int(m.group(1))], rest[m.end() + int(m.group(1)):]
    if tail != "Ev" or not re.fullmatch("_RESERVED%s\\d+" % re.escape(cls), method):
        return None
    return cls


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--kernel", required=True)
    ap.add_argument("--ext", action="append", required=True)
    ap.add_argument("--override", action="append", default=[])
    ap.add_argument("--out", required=True)
    ap.add_argument("--base", required=True)
    ap.add_argument("--no-start", action="append", default=[], help="bundle ids whose kmod start/stop are zeroed")
    ap.add_argument("--strip", action="append", default=[], help="BUNDLE_ID:KEY removed from that bundle's plist record")
    ap.add_argument("--drop-personality", action="append", default=[], help="BUNDLE_ID:NAME removed from that bundle's IOKitPersonalities")
    ap.add_argument("--set-true", action="append", default=[], help="BUNDLE_ID:KEY set to true in that bundle's plist record")
    ap.add_argument("--personality-string", action="append", default=[],
                    help="BUNDLE_ID:NAME:KEY=VALUE string property added to one of that bundle's IOKitPersonalities")
    ap.add_argument("--rename", action="append", default=[], help="OLD_ID=NEW_ID rename in the plist record only")
    ap.add_argument("--drop-lib", action="append", default=[], help="LIB_ID: remove it from every record's OSBundleLibraries (the kext it names is left out of the collection)")
    ap.add_argument("--add-lib", action="append", default=[], help="BUNDLE_ID:LIB_ID:VERSION added to that record's OSBundleLibraries")
    ap.add_argument("--undefer", action="append", default=[], help="bundle ids whose personalities lose IOMatchDefer (no driverkit handoff on m27)")
    ap.add_argument("--codeless", action="append", default=[], help="bundle ids kept in the plist without their executable")
    ap.add_argument("--prefer-last", action="append", default=[], help="bundle ids taken from the last --ext dir when present there")
    ap.add_argument("--kpi", choices=("warn", "error"), default="warn", help="imports outside a kext's KPI sets and libraries: list them, or fail")
    ap.add_argument("roots", nargs="+")
    a = ap.parse_args()
    base = int(a.base, 0)

    kernel = Macho(macho_slice(open(a.kernel, "rb").read()))
    ksyms = kernel_symbols(kernel)
    bundles = find_bundles(a.ext)
    if a.prefer_last:
        last = find_bundles([a.ext[-1]])
        for bid in a.prefer_last:
            if bid in last:
                bundles[bid] = last[bid]
    for o in a.override:
        bid, path = o.split("=", 1)
        ip = os.path.join(path, "Contents", "Info.plist")
        bundles[bid] = dict(path=path, plist=ip, info=plistlib.load(open(ip, "rb")), root=os.path.dirname(path))


    def libs_of(bid):
        inf = bundles[bid]["info"]
        libs = inf.get("OSBundleLibraries_x86_64")
        if libs is None:
            libs = inf.get("OSBundleLibraries")
        out = [lib for lib in libs or {} if lib not in a.drop_lib]
        for al in a.add_lib:
            ab, al_id, al_ver = al.split(":", 2)
            if ab == bid and al_id not in out:
                out.append(al_id)
        return out
    # selection: closure over OSBundleLibraries, plus every pseudo kext (OSKernelResource)
    chosen, order = set(), []

    def want(bid):
        if bid in chosen or bid not in bundles:
            return
        chosen.add(bid)
        for lib in libs_of(bid):
            want(lib)
        order.append(bid)

    for r in a.roots:
        want(r)
    for bid, b in list(bundles.items()):
        if b["info"].get("OSKernelResource") is True:
            want(bid)

    # link
    kcdata = bytearray()
    entries = []
    exports_by = {}
    images = {}
    cur = base
    for bid in order:
        b = bundles[bid]
        exe = b["info"].get("CFBundleExecutable")
        ep = None
        if exe and bid in a.codeless:
            exe = None
        if exe and not b["info"].get("OSKernelResource"):
            for cand in (os.path.join(b["path"], "Contents", "MacOS", exe), os.path.join(b["path"], exe)):
                if os.path.exists(cand):
                    ep = cand
        if not ep:
            entries.append(dict(bid=bid, b=b, exe=None))
            continue
        s = macho_slice(open(ep, "rb").read())
        if s is None:
            print("no x86_64 slice:", bid)
            entries.append(dict(bid=bid, b=b, exe=None))
            continue
        m = Macho(s)
        size = max(sg["vm"] + sg["vs"] for sg in m.segs if sg["name"] != "__LINKEDIT")
        size = (size + PAGE - 1) & ~(PAGE - 1)
        e = dict(bid=bid, b=b, exe=ep, m=m, load=cur, size=size, img=bytearray(size))
        for sg in m.segs:
            if sg["name"] == "__LINKEDIT":
                continue
            e["img"][sg["vm"]:sg["vm"] + sg["fs"]] = s[sg["fo"]:sg["fo"] + sg["fs"]]
        exports_by[bid] = {n: v + cur for n, v in m.exports().items()}
        entries.append(e)
        cur += size

    # what Apple's linker would let a dependent import from each library
    kpi_sets = {}
    for bid in order:
        inf = bundles[bid]["info"]
        exe = inf.get("CFBundleExecutable")
        if not exe or not inf.get("OSKernelResource"):
            continue
        sp = None
        for cand in (os.path.join(bundles[bid]["path"], "Contents", "MacOS", exe), os.path.join(bundles[bid]["path"], exe)):
            if os.path.exists(cand):
                sp = cand
        s = macho_slice(open(sp, "rb").read()) if sp else None
        if s is not None:
            kpi_sets[bid] = symbol_set(Macho(s))

    def deps_closure(bid, seen=None):
        seen = seen if seen is not None else []
        for lib in libs_of(bid):
            if lib in bundles and lib not in seen:
                seen.append(lib)
                deps_closure(lib, seen)
        return seen

    # blob layout: [kexts total][pad to page][plist][pad to page?]...[2 spare pages]; the stand-in amfi stub
    # (xor eax,eax; ret) sits at spare page 2 + 0x800. the plist length is not known yet, so the stub is
    # placed by a fixed offset from the kext block end instead: see PLIST_RESERVE below.
    STUB_VA = [0]
    PLIST_RESERVE = 0x80000
    STUB_VA[0] = cur + PLIST_RESERVE + 0x1000 + 0x800
    missing = {}
    counts = dict(ext64=0, branch=0, rebase=0)
    reserved = []  # vtable slots naming a class's `_RESERVED` padding method: (entry, offset, class, symbol)
    for e in entries:
        if not e["exe"]:
            continue
        e["bound"] = {}  # every pointer bound to another image: address in its image -> symbol
        m, img, load = e["m"], e["img"], e["load"]
        size = e["size"]
        search = [e["bid"]] + deps_closure(e["bid"])
        dy = m.dy
        cache = {}

        def resolve(i):
            nm, t, de, v = m.sym_at(i)
            if nm in cache:
                return cache[nm]
            addr = None
            for bid in search:
                ex = exports_by.get(bid)
                if ex and nm in ex:
                    addr = ex[nm]
                    break
            if addr is None:
                addr = ksyms.get(nm)
            if addr is None:
                for ex in exports_by.values():
                    if nm in ex:
                        addr = ex[nm]
                        break
            if addr is None:
                missing.setdefault(nm, set()).add(e["bid"])
                addr = STUB_VA[0]
            cache[nm] = addr
            return addr

        def nm_of(i):
            return m.sym_at(i)[0]

        extoff, nextrel, locoff, nlocrel = dy[14], dy[15], dy[16], dy[17]
        for i in range(nextrel):
            ra, w = struct.unpack_from("<iI", m.d, extoff + 8 * i)
            sn = w & 0xffffff
            ty, ln, pc = (w >> 28) & 0xf, (w >> 25) & 3, (w >> 24) & 1
            S = resolve(sn)
            if ty == 0 and ln == 3 and not pc:
                cls = reserved_slot_class(nm_of(sn))
                if cls and nm_of(sn) in missing:
                    reserved.append((e, ra, cls, nm_of(sn)))
                e["bound"][ra] = nm_of(sn)
                add = struct.unpack_from("<Q", img, ra)[0]
                struct.pack_into("<Q", img, ra, (S + add) & 0xffffffffffffffff)
                counts["ext64"] += 1
            elif ty == 2 and ln == 2 and pc:
                add = struct.unpack_from("<i", img, ra)[0]
                P = load + ra
                struct.pack_into("<i", img, ra, S + add - (P + 4) if S else 0)
                counts["branch"] += 1
            else:
                sys.exit("unhandled ext reloc %s in %s" % ((ty, ln, pc), e["bid"]))
        for i in range(nlocrel):
            ra, w = struct.unpack_from("<iI", m.d, locoff + 8 * i)
            ty, ln, pc = (w >> 28) & 0xf, (w >> 25) & 3, (w >> 24) & 1
            if not (ty == 0 and ln == 3 and not pc):
                sys.exit("unhandled local reloc in %s" % e["bid"])
            v = struct.unpack_from("<Q", img, ra)[0]
            struct.pack_into("<Q", img, ra, (v + load) & 0xffffffffffffffff)
            counts["rebase"] += 1

        # header: segment and section addresses, drop linkedit, mark in-cache
        hdr = img
        for sg in m.segs:
            lc = sg["lc"]
            if sg["name"] == "__LINKEDIT":
                struct.pack_into("<QQQQ", hdr, lc + 24, load + size, 0, 0, 0)
                continue
            struct.pack_into("<Q", hdr, lc + 24, sg["vm"] + load)
        for sc in m.sects:
            if sc["seg"] == "__LINKEDIT":
                continue
            struct.pack_into("<Q", hdr, sc["lc"] + 32, sc["addr"] + load)
        # the symbol table lived in the __LINKEDIT just dropped. XNU's panic backtrace (panic_print_macho_symbol_name)
        # still follows LC_SYMTAB from this header to linkedit.vmaddr + stroff - fileoff, i.e. past the image, and
        # faulted in its %s: every panic with a kext frame nested until the machine reset. Empty, it prints
        # "<kext> + <offset>" instead.
        off = 32
        for _ in range(m.ncmds):
            c, s = struct.unpack_from("<II", hdr, off)
            if c == 2:
                struct.pack_into("<IIII", hdr, off + 8, 0, 0, 0, 0)
            off += s
        fl = struct.unpack_from("<I", hdr, 24)[0]
        struct.pack_into("<I", hdr, 24, fl | MH_DYLIB_IN_CACHE)
        kv = m.find_sym("_kmod_info")
        e["kmod"] = (kv + load) if kv is not None else 0
        if kv is not None:
            hdr_size = 32 + struct.unpack_from("<I", m.d, 20)[0]
            struct.pack_into("<QQQ", hdr, kv + 156, load, size, hdr_size)
            if e["bid"] in a.no_start:
                struct.pack_into("<QQ", hdr, kv + 180, 0, 0)

    # A kext built against current public headers (or an older SDK) still names the padding slots
    # (`_RESERVEDClassN`) that the class has since given real methods. Fill each such slot from the parent
    # class's vtable at the same offset, as kxld and anathema-kc do, instead of the return-0 stub.
    filled, unfilled = {}, set()
    for e, ra, cls, name in reserved:
        own = [v for n, v in e["m"].exports().items() if n.startswith("__ZTV") and v <= ra]
        parent_tv = "__ZTV%d%s" % (len(cls), cls)
        pva = next((ex[parent_tv] for ex in exports_by.values() if parent_tv in ex), None)
        value = 0
        if own and pva:
            at = pva + (ra - max(own))
            for p in entries:
                if p["exe"] and p["load"] <= at and at + 8 <= p["load"] + p["size"]:
                    value = struct.unpack_from("<Q", p["img"], at - p["load"])[0]
        if value:
            struct.pack_into("<Q", e["img"], ra, value)
            filled[name] = filled.get(name, 0) + 1
        else:
            unfilled.add(name)
    for name in filled:
        if name not in unfilled:
            missing.pop(name, None)
    if filled:
        print("reserved vtable slots filled from the parent class: %d (%d symbols)" % (sum(filled.values()), len(filled)))

    # A slot the compiler bound to an ancestor's method although the direct parent overrides it: the parent's public
    # header doesn't show the override (IOAccelMemoryMap::release, which unlinks the map before it is freed). kxld
    # gives every slot the kext doesn't define itself the parent's entry; do the same, parents before children.
    def word(at):
        for p in entries:
            if p["exe"] and p["load"] <= at and at + 8 <= p["load"] + p["size"]:
                return struct.unpack_from("<Q", p["img"], at - p["load"])[0]
        for sg in kernel.segs:
            if sg["vm"] <= at and at + 8 <= sg["vm"] + sg["fs"]:
                return struct.unpack_from("<Q", kernel.d, sg["fo"] + at - sg["vm"])[0]
        return 0

    # A nonzero pointer after either vtable may belong to a different symbol.
    spans = {}

    def index_vtables(m, load):
        ends = [s["addr"] + s["size"] for s in m.sects] + [s["vm"] + s["fs"] for s in m.segs]
        tables = []
        for i in range(m.sym[1]):
            name, t, _, addr = m.sym_at(i)
            if t & 0x0e == 0x0e:
                ends.append(addr)
                if name.startswith("__ZTV"):
                    tables.append(addr)
        ends.sort()
        for addr in tables:
            i = bisect.bisect_right(ends, addr)
            if i < len(ends):
                spans[load + addr] = ends[i] - addr

    index_vtables(kernel, 0)
    for e in entries:
        if e["exe"]:
            index_vtables(e["m"], e["load"])

    pure = ksyms.get("___cxa_pure_virtual")
    for e in entries:
        if not e["exe"]:
            continue
        defined = []
        for i in range(e["m"].sym[1]):
            nm, t, de, v = e["m"].sym_at(i)
            if t & 0x0e == 0x0e:
                defined.append((nm, v))
        syms, bound = dict(defined), e["bound"]
        parents = {}
        for nm, _ in defined:
            at = syms.get("__ZN%s10superClassE" % nm[5:]) if nm.startswith("__ZTV") else None
            if at is None:
                continue
            meta = bound.get(at)
            if meta is None:
                v = struct.unpack_from("<Q", e["img"], at)[0] - e["load"]
                meta = next((n for n, x in defined if x == v and n.endswith("10gMetaClassE")), "")
            if meta.startswith("__ZN") and meta.endswith("10gMetaClassE"):
                parents[nm[5:]] = meta[4:-len("10gMetaClassE")]

        def depth(c):
            n = 0
            while c in parents and n <= len(parents):
                n, c = n + 1, parents[c]
            return n

        count = 0
        for cls in sorted(parents, key=lambda c: (depth(c), c)):
            own, parent_tv = syms["__ZTV" + cls], "__ZTV" + parents[cls]
            if parent_tv in syms:
                parent = syms[parent_tv] + e["load"]
            else:
                parent = next((exports_by[d][parent_tv] for d in deps_closure(e["bid"]) if parent_tv in exports_by.get(d, ())), None) \
                    or ksyms.get(parent_tv) or next((ex[parent_tv] for ex in exports_by.values() if parent_tv in ex), None)
            if not parent:
                print("vtable of %s in %s: no vtable for its parent %s" % (cls, e["bid"], parents[cls]))
                continue
            limit = min(spans.get(e["load"] + own, 0), spans.get(parent, 0))
            for slot in range(16, limit - 7, 8):
                want = word(parent + slot)
                if not want:
                    break
                # a method the kext defines itself is never touched, nor one it declares and lacks: that one is an error
                name = bound.get(own + slot)
                if name in (None, "___cxa_pure_virtual") or want == pure or name.startswith(("__ZN" + cls, "__ZNK" + cls)):
                    continue
                if struct.unpack_from("<Q", e["img"], own + slot)[0] != want:
                    struct.pack_into("<Q", e["img"], own + slot, want)
                    count += 1
        if count:
            print("vtable slots given the parent class's method: %d in %s" % (count, e["bid"]))

    for e in entries:
        if e["exe"] and not e.get("kmod"):
            print("NO _kmod_info symbol:", e["bid"], os.path.relpath(e["exe"], e["b"]["root"]))
    non_kpi = []
    kpi_kexts = {k: set(v) for k, v in exports_by.items()}
    for e in entries:
        if e["exe"]:
            for sym, why in kpi_check(kext_imports(e["m"]), libs_of(e["bid"]) + deps_closure(e["bid"]), kpi_sets, kpi_kexts, ksyms):
                if sym not in missing:
                    non_kpi.append("   %s %s: %s" % (e["bid"], sym, why))
    if a.kpi == "error" and non_kpi:
        sys.exit("%d imports outside the KPI sets and libraries of their kexts (--kpi error):\n%s" % (len(non_kpi), "\n".join(non_kpi)))
    # assemble block and plist
    total = cur - base
    block = bytearray(total)
    for e in entries:
        if e["exe"]:
            off = e["load"] - base
            block[off:off + e["size"]] = e["img"]

    infos = []
    for e in entries:
        b = e["b"]
        d = dict(b["info"])
        if e["bid"] in a.codeless:
            d.pop("CFBundleExecutable", None)
            d.pop("IOKitPersonalities", None)
        for st in a.strip:
            sb, sk = st.split(":", 1)
            if sb == e["bid"]:
                d.pop(sk, None)
        if e["bid"] in a.undefer and "IOKitPersonalities" in d:
            d["IOKitPersonalities"] = {k: {pk: pv for pk, pv in v.items() if pk != "IOMatchDefer"}
                                       for k, v in d["IOKitPersonalities"].items()}
        for dp in a.drop_personality:
            pb, pn = dp.split(":", 1)
            if pb == e["bid"]:
                for key in ("IOKitPersonalities", "IOKitPersonalities_x86_64"):
                    if key in d:
                        d[key] = {k: v for k, v in d[key].items() if k != pn}
        for ps in a.personality_string:
            pb, pn, kv = ps.split(":", 2)
            pk, pv = kv.split("=", 1)
            if pb == e["bid"]:
                for key in ("IOKitPersonalities", "IOKitPersonalities_x86_64"):
                    if pn in d.get(key, {}):
                        d[key] = dict(d[key])
                        d[key][pn] = dict(d[key][pn], **{pk: pv})
        for key in ("OSBundleLibraries", "OSBundleLibraries_x86_64"):
            if key in d:
                d[key] = {k: v for k, v in d[key].items() if k not in a.drop_lib}
        for al in a.add_lib:
            ab, al_id, al_ver = al.split(":", 2)
            if ab == e["bid"]:
                for key in ("OSBundleLibraries", "OSBundleLibraries_x86_64"):
                    if key in d:
                        d[key] = dict(d[key])
                        d[key][al_id] = al_ver
                if "OSBundleLibraries" not in d and "OSBundleLibraries_x86_64" not in d:
                    d["OSBundleLibraries"] = {al_id: al_ver}
        for rn in a.rename:
            ro, rnw = rn.split("=", 1)
            if ro == e["bid"]:
                d["CFBundleIdentifier"] = rnw
        for st in a.set_true:
            sb, sk = st.split(":", 1)
            if sb == e["bid"]:
                d[sk] = True
        rel = os.path.relpath(b["path"], b["root"]).replace("\\", "/")
        d["_PrelinkBundlePath"] = "/System/Library/Extensions/" + rel
        if e["exe"]:
            d["_PrelinkExecutableRelativePath"] = os.path.relpath(e["exe"], b["path"]).replace("\\", "/")
            d["_PrelinkExecutableLoadAddr"] = e["load"]
            d["_PrelinkExecutableSize"] = e["size"]
            d["_PrelinkKmodInfo"] = e["kmod"]
        infos.append(d)
    plist = ('<?xml version="1.0" encoding="UTF-8"?>\n<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" '
             '"http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n<plist version="1.0">\n' +
             xml({"_PrelinkInfoDictionary": infos}) + "\n</plist>\n\0").encode()
    plist_off = (total + PAGE - 1) & ~(PAGE - 1)
    blob = bytearray(plist_off) + plist
    blob[:total] = block
    room = PLIST_RESERVE - 0x2000               # the loader writes the sandbox policy's tables into the last 8 KB
    if len(plist) > room:
        sys.exit("plist of %#x bytes, there is room for %#x" % (len(plist), room))
    blob += bytes(PLIST_RESERVE - len(plist))
    blob += bytes(0x2000)  # two spare pages: stub efi runtime table, stand-in amfi interface
    ccs = [e for e in entries if e["bid"] == "com.apple.kec.corecrypto" and e["exe"]]
    cc_start = cc_kmod = 0
    if ccs:
        cc_start = ccs[0]["load"] + ccs[0]["m"].find_sym("_corecrypto_kext_start")
        cc_kmod = ccs[0]["kmod"]
    head = struct.pack("<QQQQQQQQ", 0x434b58414e41, base, total, plist_off, len(plist), cc_start, cc_kmod, len(blob))
    open(a.out, "wb").write(head + bytes(blob))
    with open(a.out + ".map", "w") as mf:
        for e in entries:
            if e["exe"]:
                mf.write("%s %#x %#x %s\n" % (e["bid"], e["load"], e["size"], e["exe"]))
    print("kexts selected: %d (with code: %d)" % (len(entries), sum(1 for e in entries if e["exe"])))
    print("block %#x bytes, plist %d bytes, relocs: %s" % (total, len(plist), counts))
    print("corecrypto start %#x kmod %#x" % (cc_start, cc_kmod))
    if non_kpi:
        print("non-KPI imports (%d), kmutil would refuse them:" % len(non_kpi))
        print("\n".join(non_kpi))
    if missing:
        print("UNRESOLVED symbols (%d):" % len(missing))
        # all of them, with every kext: the pipeline and anathema-core search this list for names that must not be in it
        for nm, who in sorted(missing.items()):
            print("  ", nm, sorted(who))


main()
