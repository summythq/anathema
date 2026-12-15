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
    pub adr: u32,
    pub name: [u8; 4],
    pub connectable: Option<bool>,
    pub conn_type: Option<u8>,
    pub visible: Option<bool>,
}

#[derive(Default)]
struct Node {
    is_device: bool,
    adr: Option<u32>,
    /// the data object of Name(_UPC) or the body of Method(_UPC)
    upc: Option<Vec<u8>>,
    pld: Option<Vec<u8>>,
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

/// Offset after a TermArg that is an integer constant or a bare NameString
fn skip_simple_arg(b: &[u8], p: usize) -> Option<usize> {
    int_const(b, p).map(|(_, n)| n).or_else(|| name_string(b, p).map(|(_, n)| n))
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

// ---- namespace walk ----

fn record_object(nodes: &mut Nodes, full: Vec<Seg>, kind: &Seg, data: &[u8], value: Option<u64>) {
    let Some((_, parent)) = full.split_last() else { return };
    let parent = parent.to_vec();
    let n = nodes.entry(parent).or_default();
    match kind {
        b"_ADR" => n.adr = value.map(|v| v as u32),
        b"_UPC" => n.upc = Some(data.to_vec()),
        b"_PLD" => n.pld = Some(data.to_vec()),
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
            if let Some(last) = name.segs.last().filter(|s| *s == b"_UPC" || *s == b"_PLD") {
                record_object(nodes, resolve(scope, &name), last, b.get(flags_end..end)?, None);
            }
            Some(end)
        }
        0x08 => {
            let (name, next) = name_string(b, p + 1)?;
            let end = skip_data(b, next)?;
            if let Some(last) = name.segs.last().filter(|s| matches!(*s, b"_ADR" | b"_UPC" | b"_PLD")) {
                let value = int_const(b, next).map(|(v, _)| v);
                record_object(nodes, resolve(scope, &name), last, b.get(next..end)?, value);
            }
            Some(end)
        }
        0xa0..=0xa2 => pkg_end(b, p + 1).map(|(e, _)| e),
        0x5b => match *b.get(p + 1)? {
            0x83..=0x85 | 0x81 | 0x86 | 0x87 => pkg_end(b, p + 2).map(|(e, _)| e),
            0x80 => {
                let (_, n) = name_string(b, p + 2)?;
                skip_simple_arg(b, skip_simple_arg(b, n + 1)?)
            }
            0x88 => {
                let (_, n) = name_string(b, p + 2)?;
                skip_simple_arg(b, skip_simple_arg(b, skip_simple_arg(b, n)?)?)
            }
            0x01 => name_string(b, p + 2).map(|(_, n)| n + 1),
            0x02 => name_string(b, p + 2).map(|(_, n)| n),
            _ => None,
        },
        0x15 => name_string(b, p + 1).map(|(_, n)| n + 2),
        0x06 => name_string(b, name_string(b, p + 1)?.1).map(|(_, n)| n),
        0x8a..=0x8d | 0x8f => {
            let n = skip_simple_arg(b, skip_simple_arg(b, p + 1)?)?;
            name_string(b, n).map(|(_, n)| n)
        }
        _ => None,
    }
}

fn walk(list: &[u8], scope: &[Seg], depth: u32, nodes: &mut Nodes) {
    let mut p = 0;
    while p < list.len() {
        match step(list, p, scope, depth, nodes) {
            Some(n) if n > p => p = n,
            _ => break,
        }
    }
}

// ---- _UPC and _PLD ----

/// (connectable, connector type) from the data of Name(_UPC) or the body of Method(_UPC)
fn parse_upc(d: &[u8]) -> (Option<bool>, Option<u8>) {
    for i in 0..d.len() {
        if d[i] != 0x12 {
            continue;
        }
        let Some((_, body)) = pkg_end(d, i + 1) else { continue };
        if d.get(body) != Some(&4) {
            continue;
        }
        let Some((e0, n)) = int_const(d, body + 1) else { continue };
        let Some((e1, _)) = int_const(d, n) else { continue };
        return (Some(e0 != 0), Some((e1 & 0xff) as u8));
    }
    if d.first() == Some(&0xa4) {
        if let Some((name, n)) = name_string(d, 1) {
            let last = name.segs.last().copied();
            if last == Some(*b"GUPC") || last == Some(*b"TUPC") {
                if let Some((a0, n)) = int_const(d, n) {
                    let ty = (last == Some(*b"TUPC")).then(|| int_const(d, n)).flatten().map(|(v, _)| (v & 0xff) as u8);
                    return (Some(a0 != 0), ty);
                }
            }
        }
    }
    (None, None)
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
    }
    let is_dev = |path: &[Seg]| nodes.get(path).is_some_and(|n| n.is_device);
    let controllers: Vec<&Vec<Seg>> =
        nodes.iter().filter(|(_, n)| n.is_device && n.adr == Some(pci_adr)).map(|(p, _)| p).collect();
    let mut out = Vec::new();
    for (path, n) in nodes.iter().filter(|(_, n)| n.is_device) {
        let (Some(adr), Some((name, parent))) = (n.adr, path.split_last()) else { continue };
        if !(1..=255).contains(&adr) {
            continue;
        }
        let under_rhub = || {
            parent.split_last().is_some_and(|(_, gp)| {
                is_dev(parent) && nodes.get(parent).and_then(|r| r.adr) == Some(0) && controllers.iter().any(|c| c.as_slice() == gp)
            })
        };
        if !(controllers.iter().any(|c| c.as_slice() == parent) || under_rhub()) {
            continue;
        }
        let (connectable, conn_type) = n.upc.as_deref().map(parse_upc).unwrap_or((None, None));
        out.push(AcpiPort {
            adr,
            name: *name,
            connectable,
            conn_type,
            visible: n.pld.as_deref().and_then(parse_pld),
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
    let info = |port: u8| acpi.iter().find(|a| a.adr == port as u32);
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
            let drop = info(p).is_some_and(|a| a.connectable == Some(false)) && !in_use.contains(&p);
            if drop {
                log(&format!("port {} dropped: _UPC says not connectable", p));
            }
            !drop
        });
        while kept.len() > MAX_PORTS {
            let any_acpi = kept.iter().any(|&p| info(p).is_some());
            let rank = |p: u8| {
                let a = info(p);
                if in_use.contains(&p) {
                    4
                } else if a.is_none() && any_acpi {
                    0
                } else if a.is_some_and(|a| a.visible == Some(false) && a.conn_type != Some(0xff)) {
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
            let why = ["no ACPI node", "hidden port", "USB3 over the limit", "USB2 over the limit", "in use, over the limit"][rank(victim)];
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
