//! Boot-time USB port map. AppleUSBXHCI creates at most 15 root ports per controller, in xHCI supported-protocol
//! order, and drops the rest. The loader picks the ports to keep per xHCI from the ACPI _UPC/_PLD objects and the
//! controller's protocol capabilities, and hands them to the kernel as a device-tree node (see `dt::usb_map_node`).

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Most root ports AppleUSBXHCI creates on one controller
pub const MAX_PORTS: usize = 15;
const MAX_DEPTH: u32 = 32;

type Seg = [u8; 4];

/// A root hub port found in the ACPI namespace under an xHCI
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpiPort {
    /// the port number; 0 when _ADR is a method, see `port_of`
    pub adr: u32,
    pub name: [u8; 4],
    pub connectable: Option<bool>,
    pub conn_type: Option<u8>,
    pub visible: Option<bool>,
    /// part of the tables around the controller could not be read: a port without a node may have one there
    pub partial: bool,
}

impl AcpiPort {
    /// The port of this node on a controller with `protos`. Intel's reference code computes _ADR of the USB 3 ports
    /// ("SS01", "SS02", ..), which come after a different number of USB 2 ports on each chipset: those go by name.
    fn port_of(&self, protos: &[ProtoRange]) -> u32 {
        if self.adr != 0 {
            return self.adr;
        }
        let major = match &self.name[..2] {
            b"SS" => 3,
            b"HS" => 2,
            _ => return 0,
        };
        let n = core::str::from_utf8(&self.name[2..]).ok().and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
        let mut ports: Vec<u32> =
            protos.iter().filter(|r| r.major == major).flat_map(|r| (0..r.count as u32).map(|i| r.first as u32 + i)).collect();
        ports.sort_unstable();
        n.checked_sub(1).and_then(|i| ports.get(i).copied()).unwrap_or(0)
    }
}

#[derive(Default)]
struct Node {
    is_device: bool,
    adr_is_code: bool,
    adr: Option<u32>,
    /// the data object of Name(_UPC) or the body of Method(_UPC)
    upc: Option<Vec<u8>>,
    upc_is_code: bool,
    pld: Option<Vec<u8>>,
    /// value of a Name() with an integer, for _UPC methods that pass one on
    value: Option<u64>,
    /// the list of terms with this scope has a part that could not be read
    partial: bool,
    /// _ADR, or something else here, is defined more than once and differently (in the branches of an If)
    adr_clash: bool,
    clash: bool,
}

/// Puts `v` in `slot`; true if something else was there
fn set<T: PartialEq>(slot: &mut Option<T>, v: T) -> bool {
    let clash = slot.as_ref().is_some_and(|old| *old != v);
    *slot = Some(v);
    clash
}

type Nodes = BTreeMap<Vec<Seg>, Node>;

// ---- aml primitives ----

/// (length including the pkglen bytes, bytes the pkglen takes) of the PkgLength at `p`
fn pkg_len(b: &[u8], p: usize) -> Option<(usize, usize)> {
    let b0 = *b.get(p)? as usize;
    let extra = b0 >> 6;
    let mut len = if extra == 0 { b0 & 0x3f } else { b0 & 0xf };
    for i in 0..extra {
        len |= (*b.get(p + 1 + i)? as usize) << (4 + 8 * i);
    }
    Some((len, 1 + extra))
}

/// End offset of the package object whose PkgLength starts at `p`, if it fits in `b`
fn pkg_end(b: &[u8], p: usize) -> Option<(usize, usize)> {
    let (len, hdr) = pkg_len(b, p)?;
    let end = p.checked_add(len)?;
    (len >= hdr && end <= b.len()).then_some((end, p + hdr))
}

struct AmlName {
    absolute: bool,
    parents: usize,
    segs: Vec<Seg>,
}

fn name_seg(b: &[u8], p: usize) -> Option<Seg> {
    let s: Seg = b.get(p..p + 4)?.try_into().ok()?;
    let lead = s[0].is_ascii_uppercase() || s[0] == b'_';
    (lead && s[1..].iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == b'_')).then_some(s)
}

/// NameString at `p` and the offset after it
fn name_string(b: &[u8], mut p: usize) -> Option<(AmlName, usize)> {
    let mut absolute = false;
    let mut parents = 0;
    if *b.get(p)? == 0x5c {
        absolute = true;
        p += 1;
    } else {
        while *b.get(p)? == 0x5e {
            parents += 1;
            p += 1;
            if parents > MAX_DEPTH as usize {
                return None;
            }
        }
    }
    let mut segs = Vec::new();
    match *b.get(p)? {
        0x00 => p += 1,
        0x2e => {
            segs.push(name_seg(b, p + 1)?);
            segs.push(name_seg(b, p + 5)?);
            p += 9;
        }
        0x2f => {
            let n = *b.get(p + 1)? as usize;
            for i in 0..n {
                segs.push(name_seg(b, p + 2 + 4 * i)?);
            }
            p += 2 + 4 * n;
        }
        _ => {
            segs.push(name_seg(b, p)?);
            p += 4;
        }
    }
    Some((AmlName { absolute, parents, segs }, p))
}

fn resolve(scope: &[Seg], n: &AmlName) -> Vec<Seg> {
    let mut path: Vec<Seg> = if n.absolute { Vec::new() } else { scope[..scope.len().saturating_sub(n.parents)].to_vec() };
    path.extend_from_slice(&n.segs);
    path
}

/// Integer constant at `p` (ZeroOp, OneOp, OnesOp, byte/word/dword/qword prefix) and the offset after it
fn int_const(b: &[u8], p: usize) -> Option<(u64, usize)> {
    let le = |n: usize| -> Option<u64> {
        let s = b.get(p + 1..p + 1 + n)?;
        Some(s.iter().rev().fold(0u64, |a, &x| a << 8 | x as u64))
    };
    match *b.get(p)? {
        0x00 => Some((0, p + 1)),
        0x01 => Some((1, p + 1)),
        0xff => Some((u64::MAX, p + 1)),
        0x0a => Some((le(1)?, p + 2)),
        0x0b => Some((le(2)?, p + 3)),
        0x0c => Some((le(4)?, p + 5)),
        0x0e => Some((le(8)?, p + 9)),
        _ => None,
    }
}

/// Offset after a data object (as a Name initializer)
fn skip_data(b: &[u8], p: usize) -> Option<usize> {
    if let Some((_, n)) = int_const(b, p) {
        return Some(n);
    }
    match *b.get(p)? {
        0x0d => Some(p + 2 + b.get(p + 1..)?.iter().position(|&c| c == 0)?),
        0x11..=0x13 => pkg_end(b, p + 1).map(|(e, _)| e),
        _ => None,
    }
}

/// Offset after an expression or assignment at `p`, if it is made of constants, names and plain operators. Firmware
/// has such code between the objects of a table; without this the walk would end at the first one.
fn skip_expr(b: &[u8], p: usize, depth: u32) -> Option<usize> {
    if depth > MAX_DEPTH {
        return None;
    }
    if let Some(n) = skip_data(b, p) {
        return Some(n);
    }
    let op = *b.get(p)?;
    let (args, mut at) = match op {
        0x60..=0x6e => (0, p + 1),
        0x71 | 0x75 | 0x76 | 0x83 | 0x87 | 0x8e => (1, p + 1),
        // Lnot also starts LNotEqual, LLessEqual and LGreaterEqual
        0x92 if matches!(b.get(p + 1), Some(0x93..=0x95)) => (2, p + 2),
        0x92 => (1, p + 1),
        0x70 | 0x80 | 0x86 | 0x90 | 0x91 | 0x93..=0x99 => (2, p + 1),
        0x72..=0x74 | 0x77 | 0x79..=0x7f | 0x85 | 0x88 => (3, p + 1),
        0x78 => (4, p + 1),
        0x5b if b.get(p + 1) == Some(&0x12) => (2, p + 2),
        _ => return name_string(b, p).map(|(_, n)| n).filter(|&n| n > p),
    };
    for _ in 0..args {
        at = skip_expr(b, at, depth + 1)?;
    }
    Some(at)
}

// ---- namespace walk ----

fn record_object(nodes: &mut Nodes, full: Vec<Seg>, kind: &Seg, data: &[u8], value: Option<u64>, is_code: bool) {
    let Some((_, parent)) = full.split_last() else { return };
    let n = nodes.entry(parent.to_vec()).or_default();
    match kind {
        b"_ADR" if is_code => n.adr_is_code = true,
        b"_ADR" => {
            if let Some(v) = value {
                n.adr_clash |= set(&mut n.adr, v as u32);
            }
        }
        b"_UPC" => {
            n.clash |= set(&mut n.upc, data.to_vec()) || n.upc_is_code && !is_code;
            n.upc_is_code |= is_code;
        }
        b"_PLD" => n.clash |= set(&mut n.pld, data.to_vec()),
        _ => {}
    }
}

/// Handles one term at `p` in the list `b`, returning the offset after it. None stops the list.
fn step(b: &[u8], p: usize, scope: &[Seg], depth: u32, nodes: &mut Nodes) -> Option<usize> {
    let op = *b.get(p)?;
    match op {
        0x10 | 0x5b if op == 0x10 || b.get(p + 1) == Some(&0x82) => {
            let at = if op == 0x10 { p + 1 } else { p + 2 };
            let (end, body) = pkg_end(b, at)?;
            let (name, next) = name_string(b, body)?;
            let path = resolve(scope, &name);
            if op == 0x5b {
                nodes.entry(path.clone()).or_default().is_device = true;
            }
            if depth < MAX_DEPTH {
                walk(b.get(next..end)?, &path, depth + 1, nodes);
            }
            Some(end)
        }
        0x14 => {
            let (end, body) = pkg_end(b, p + 1)?;
            let (name, next) = name_string(b, body)?;
            let flags_end = next + 1;
            if let Some(last) = name.segs.last().filter(|s| matches!(*s, b"_ADR" | b"_UPC" | b"_PLD")) {
                record_object(nodes, resolve(scope, &name), last, b.get(flags_end..end)?, None, true);
            }
            Some(end)
        }
        0x08 => {
            let (name, next) = name_string(b, p + 1)?;
            let end = skip_data(b, next)?;
            let value = int_const(b, next).map(|(v, _)| v);
            if let Some(last) = name.segs.last().filter(|s| matches!(*s, b"_ADR" | b"_UPC" | b"_PLD")) {
                record_object(nodes, resolve(scope, &name), last, b.get(next..end)?, value, false);
            } else if let Some(v) = value {
                let n = nodes.entry(resolve(scope, &name)).or_default();
                n.clash |= set(&mut n.value, v);
            }
            Some(end)
        }
        // Firmware for several chipsets declares some ports inside an If. Its condition is not known here, and a port
        // that is declared but not there costs nothing: the controller says which ports it has.
        0xa0 | 0xa1 => {
            let (end, body) = pkg_end(b, p + 1)?;
            let list = if op == 0xa0 { skip_expr(b, body, 0) } else { Some(body) };
            match list.and_then(|at| b.get(at..end)).filter(|_| depth < MAX_DEPTH) {
                Some(terms) => walk(terms, scope, depth + 1, nodes),
                None => nodes.entry(scope.to_vec()).or_default().partial = true,
            }
            Some(end)
        }
        0xa2 => pkg_end(b, p + 1).map(|(e, _)| e),
        0x5b => match *b.get(p + 1)? {
            0x83..=0x85 | 0x81 | 0x86 | 0x87 => pkg_end(b, p + 2).map(|(e, _)| e),
            0x80 => {
                let (_, n) = name_string(b, p + 2)?;
                skip_expr(b, skip_expr(b, n + 1, 0)?, 0)
            }
            0x88 => {
                let (_, n) = name_string(b, p + 2)?;
                skip_expr(b, skip_expr(b, skip_expr(b, n, 0)?, 0)?, 0)
            }
            0x01 => name_string(b, p + 2).map(|(_, n)| n + 1),
            0x02 => name_string(b, p + 2).map(|(_, n)| n),
            _ => None,
        },
        0x15 => name_string(b, p + 1).map(|(_, n)| n + 2),
        0x06 => name_string(b, name_string(b, p + 1)?.1).map(|(_, n)| n),
        0x8a..=0x8d | 0x8f => {
            let n = skip_expr(b, skip_expr(b, p + 1, 0)?, 0)?;
            name_string(b, n).map(|(_, n)| n)
        }
        _ => skip_expr(b, p, 0),
    }
}

fn walk(list: &[u8], scope: &[Seg], depth: u32, nodes: &mut Nodes) {
    let mut p = 0;
    while p < list.len() {
        match step(list, p, scope, depth, nodes) {
            Some(n) if n > p => p = n,
            _ => {
                nodes.entry(scope.to_vec()).or_default().partial = true;
                break;
            }
        }
    }
}

// ---- _UPC and _PLD ----

/// (connectable, connector type) from the data of Name(_UPC) or the body of Method(_UPC). "Not connectable" costs the
/// port, so a method has to say it without conditions: its body is the return of a package of constants, or of GUPC or
/// TUPC with constants, and nothing else. A method with more in it can fill the package in or return another.
fn parse_upc(d: &[u8], is_code: bool) -> (Option<bool>, Option<u8>) {
    let mut found: Vec<(u64, u8)> = Vec::new();
    let mut sure = !is_code;
    let mut i = 0;
    while i < d.len() {
        let package = (d[i] == 0x12).then(|| pkg_end(d, i + 1)).flatten().filter(|&(_, body)| d.get(body) == Some(&4));
        let elements = package.and_then(|(end, body)| {
            let (e0, n) = int_const(d, body + 1)?;
            Some((end, e0, int_const(d, n)?.0))
        });
        let Some((end, e0, e1)) = elements else {
            i += 1;
            continue;
        };
        sure |= end == d.len() && i == 1 && d[0] == 0xa4 || returned_by_name(d, i, end);
        found.push((e0, e1 as u8));
        i = end;
    }
    if found.is_empty() && is_code && d.first() == Some(&0xa4) {
        if let Some((name, n)) = name_string(d, 1) {
            let args = match name.segs.last() {
                Some(b"GUPC") => int_const(d, n).map(|(a0, n)| (a0, None, n)),
                Some(b"TUPC") => int_const(d, n).and_then(|(a0, n)| int_const(d, n).map(|(a1, n)| (a0, Some(a1 as u8), n))),
                _ => None,
            };
            if let Some((a0, ty, n)) = args {
                return ((a0 != 0 || n == d.len()).then_some(a0 != 0), ty);
            }
        }
    }
    let connectable = match found.iter().any(|f| f.0 != 0) {
        true => Some(true),
        false => (sure && !found.is_empty()).then_some(false),
    };
    let ty = found.first().map(|f| f.1).filter(|t| found.iter().all(|f| f.1 == *t));
    (connectable, ty)
}

/// Is `d` Name (X, the package at start..end) and Return (X)?
fn returned_by_name(d: &[u8], start: usize, end: usize) -> bool {
    d[0] == 0x08 && start > 1 && d.get(end) == Some(&0xa4) && d[1..start] == d[end + 1..] && name_string(d, 1).is_some_and(|(_, n)| n == start)
}

/// What a _UPC method says that returns GUPC (NAME), Intel's way to describe a port, with NAME found from `scope`
/// upwards. A zero is only believed when that return is the whole method (ports of USB-C connectors have zero there and
/// another return) and when nothing in the tables can give NAME another value.
fn upc_by_name(tables: &[&[u8]], nodes: &Nodes, scope: &[Seg], d: &[u8]) -> Option<bool> {
    let at = d.windows(5).position(|w| w[0] == 0xa4 && &w[1..] == b"GUPC")? + 5;
    let (name, end) = name_string(d, at)?;
    let last = *name.segs.last()?;
    let node = (0..=scope.len()).rev().find_map(|n| {
        let mut path = scope[..n].to_vec();
        path.push(last);
        nodes.get(&path).filter(|x| x.value.is_some())
    })?;
    if node.value != Some(0) {
        return Some(true);
    }
    let sure = at == 5 && end == d.len() && !node.clash && tables.iter().all(|t| only_read_by_gupc(t, &last));
    sure.then_some(false)
}

/// Does `seg` stand in `t` only where it is declared with Name and where it is the argument of GUPC? Anything else may
/// be an assignment.
fn only_read_by_gupc(t: &[u8], seg: &Seg) -> bool {
    (0..t.len().saturating_sub(3))
        .filter(|&i| t[i..i + 4] == seg[..])
        .all(|i| i > 0 && t[i - 1] == 0x08 || i >= 4 && &t[i - 4..i] == b"GUPC")
}

/// UserVisible bit of the first buffer in the data or body of _PLD
fn parse_pld(d: &[u8]) -> Option<bool> {
    for i in 0..d.len() {
        if d[i] != 0x11 {
            continue;
        }
        let Some((end, body)) = pkg_end(d, i + 1) else { continue };
        let Some((_, init)) = int_const(d, body) else { continue };
        let bytes = d.get(init..end)?;
        return bytes.get(8).map(|v| v & 1 != 0);
    }
    None
}

/// The root hub ports of every device in `tables` (full SDTs, DSDT and SSDTs) whose _ADR is `pci_adr`
/// ((pci device << 16) | function)
pub fn acpi_ports(tables: &[&[u8]], pci_adr: u32) -> Vec<AcpiPort> {
    let mut nodes = Nodes::new();
    for t in tables {
        let Some(len) = t.get(4..8).map(|l| u32::from_le_bytes(l.try_into().unwrap()) as usize) else { continue };
        let Some(body) = t.get(36..len.min(t.len())) else { continue };
        walk(body, &[], 0, &mut nodes);
        if len > t.len() {
            nodes.entry(Vec::new()).or_default().partial = true;
        }
    }
    let is_dev = |path: &[Seg]| nodes.get(path).is_some_and(|n| n.is_device);
    let controllers: Vec<&Vec<Seg>> =
        nodes.iter().filter(|(_, n)| n.is_device && n.adr == Some(pci_adr)).map(|(p, _)| p).collect();
    // unreadable parts elsewhere, in the embedded controller's device for one, do not matter
    let partial = nodes.iter().any(|(s, n)| n.partial && controllers.iter().any(|c| c.starts_with(s) || s.starts_with(c)));
    let mut out = Vec::new();
    for (path, n) in nodes.iter().filter(|(_, n)| n.is_device) {
        let adr = if n.adr_is_code { Some(0) } else { n.adr.filter(|a| !n.adr_clash && (1..=255).contains(a)) };
        let (Some(adr), Some((name, parent))) = (adr, path.split_last()) else { continue };
        let under_rhub = || {
            parent.split_last().is_some_and(|(_, gp)| {
                is_dev(parent) && nodes.get(parent).and_then(|r| r.adr) == Some(0) && controllers.iter().any(|c| c.as_slice() == gp)
            })
        };
        if !(controllers.iter().any(|c| c.as_slice() == parent) || under_rhub()) {
            continue;
        }
        let upc = n.upc.as_deref().filter(|_| !n.clash);
        let (mut connectable, conn_type) = upc.map(|d| parse_upc(d, n.upc_is_code)).unwrap_or((None, None));
        if connectable.is_none() {
            connectable = upc.and_then(|d| upc_by_name(tables, &nodes, path, d));
        }
        out.push(AcpiPort {
            adr,
            name: *name,
            connectable,
            conn_type,
            visible: n.pld.as_deref().filter(|_| !n.clash).and_then(parse_pld),
            partial,
        });
    }
    out.sort_by_key(|p| (p.adr, p.name));
    out.dedup_by_key(|p| (p.adr, p.name));
    out
}

// ---- xHCI protocol capabilities ----

/// A Supported Protocol capability: ports first..first+count (1-based) speak USB `major`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtoRange {
    pub major: u8,
    pub first: u8,
    pub count: u8,
}

/// The Supported Protocol capabilities (ext cap id 2) in the xHCI extended capabilities, `read` fetching the dword at
/// an offset from BAR0. `xecp` is HCCPARAMS1 bits 31:16 (in dwords).
pub fn xhci_protocols(xecp: u32, read: &mut dyn FnMut(u32) -> u32) -> Vec<ProtoRange> {
    let mut out = Vec::new();
    let mut off = xecp << 2;
    if off == 0 {
        return out;
    }
    for _ in 0..64 {
        let h = read(off);
        if h & 0xff == 2 {
            let d2 = read(off + 8);
            out.push(ProtoRange { major: (h >> 24) as u8, first: d2 as u8, count: (d2 >> 8) as u8 });
        }
        let next = (h >> 8 & 0xff) << 2;
        if next == 0 {
            break;
        }
        off += next;
    }
    out
}

// ---- selection ----

/// A root port to expose to the kernel
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapPort {
    /// 1-based xHCI port number
    pub port: u8,
    pub usb3: bool,
    /// UsbConnector value from _UPC, kept only for 0x00 (USB2 type A), 0x03 (USB3 type A) and 0xFF (internal)
    pub connector: Option<u8>,
    pub acpi_name: Option<[u8; 4]>,
}

/// "1-14,16" for a list of ports
pub fn fmt_ports(ports: &[u8]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < ports.len() {
        let mut j = i;
        while j + 1 < ports.len() && ports[j + 1] as u16 == ports[j] as u16 + 1 {
            j += 1;
        }
        if !out.is_empty() {
            out.push(',');
        }
        out.push_str(&if j > i { format!("{}-{}", ports[i], ports[j]) } else { format!("{}", ports[i]) });
        i = j + 1;
    }
    out
}

/// Decides which ports of one xHCI to give the kernel. `keep` is an explicit list that overrides the ACPI rules.
/// `in_use` are the ports with a device on them now: they stay whatever the tables say, as long as there is room. One
/// of them can be the stick macOS starts from, and on a controller with 15 or more USB 2 ports nothing else would keep
/// a USB 3 port.
/// None means nothing to change: no ports, or every port stays and there are at most 15.
pub fn select_ports(
    protos: &[ProtoRange],
    acpi: &[AcpiPort],
    keep: Option<&[u8]>,
    in_use: &[u8],
    log: &mut dyn FnMut(&str),
) -> Option<Vec<MapPort>> {
    let mut cand: BTreeMap<u8, bool> = BTreeMap::new();
    for r in protos {
        for port in r.first as u16..r.first as u16 + r.count as u16 {
            if (1..=255).contains(&port) {
                cand.entry(port as u8).or_insert(r.major >= 3);
            }
        }
    }
    let total = cand.len();
    // a node that has the port's number as _ADR before one that only has it by its name
    let nodes = |port: u8| acpi.iter().filter(move |a| a.port_of(protos) == port as u32);
    let info = |port: u8| nodes(port).max_by_key(|a| a.adr != 0);
    // a port goes only if every node that could be its own says so, and one of them for certain
    let dead = |port: u8| nodes(port).all(|a| a.connectable == Some(false)) && nodes(port).any(|a| a.adr != 0);
    let mut kept: Vec<u8> = cand.keys().copied().collect();
    if let Some(k) = keep {
        for &p in &kept {
            if !k.contains(&p) {
                log(&format!("port {} dropped: not in the keep list", p));
            }
        }
        kept.retain(|p| k.contains(p));
    } else {
        kept.retain(|&p| {
            let drop = dead(p) && !in_use.contains(&p);
            if drop {
                log(&format!("port {} dropped: _UPC says not connectable", p));
            }
            !drop
        });
        while kept.len() > MAX_PORTS {
            let any_acpi = kept.iter().any(|&p| info(p).is_some_and(|a| !a.partial));
            let rank = |p: u8| {
                let a = info(p);
                if in_use.contains(&p) {
                    4
                } else if a.is_none() && any_acpi {
                    0
                } else if a.is_some_and(|a| a.visible == Some(false) && a.conn_type != Some(0xff) || a.connectable == Some(false)) {
                    1
                } else if cand[&p] {
                    2
                } else {
                    3
                }
            };
            let Some((&victim, _)) = kept.iter().map(|p| (p, rank(*p))).min_by_key(|&(p, r)| (r, core::cmp::Reverse(*p))) else {
                break;
            };
            let why = ["no ACPI node", "hidden or not connectable", "USB3 over the limit", "USB2 over the limit", "in use, over the limit"][rank(victim)];
            log(&format!("port {} dropped: {}, more than {} ports", victim, why, MAX_PORTS));
            kept.retain(|&p| p != victim);
        }
    }
    if kept.is_empty() || (kept.len() == total && total <= MAX_PORTS) {
        return None;
    }
    log(&format!("keeping {} of {} ports: {}", kept.len(), total, fmt_ports(&kept)));
    Some(
        kept.iter()
            .map(|&port| {
                let a = info(port);
                MapPort {
                    port,
                    usb3: cand[&port],
                    connector: a.and_then(|a| a.conn_type).filter(|t| matches!(t, 0x00 | 0x03 | 0xff)),
                    acpi_name: a.map(|a| a.name),
                }
            })
            .collect(),
    )
}

/// The port list for function `bus:dev.func` from an override file: lines `BB:DD.F 1-6,9,16-21` with hex bus and
/// device, decimal ports, `#` comments
pub fn parse_keep_list(text: &str, bus: u8, dev: u8, func: u8) -> Option<Vec<u8>> {
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("");
        let mut it = line.split_whitespace();
        let (Some(loc), Some(list)) = (it.next(), it.next()) else { continue };
        let parsed = (|| {
            let (b, rest) = loc.split_once(':')?;
            let (d, f) = rest.split_once('.')?;
            Some((u8::from_str_radix(b, 16).ok()?, u8::from_str_radix(d, 16).ok()?, u8::from_str_radix(f, 16).ok()?))
        })();
        if parsed != Some((bus, dev, func)) {
            continue;
        }
        let mut ports: Vec<u8> = Vec::new();
        for item in list.split(',') {
            let (lo, hi) = match item.split_once('-') {
                Some((a, b)) => (a.parse::<u8>(), b.parse::<u8>()),
                None => (item.parse::<u8>(), item.parse::<u8>()),
            };
            if let (Ok(lo), Ok(hi)) = (lo, hi) {
                ports.extend(lo.max(1)..=hi);
            }
        }
        ports.sort_unstable();
        ports.dedup();
        return (!ports.is_empty()).then_some(ports);
    }
    None
}
