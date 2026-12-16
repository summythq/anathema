//! Ad-hoc code signing without Apple tools (the portable path: Linux and Windows/WSL2 hosts).
//!
//! Writes what `codesign -s - -f -i ID --entitlements FILE` writes for a thin x86_64 Mach-O:
//! an LC_CODE_SIGNATURE whose SuperBlob holds a version 0x20400 CodeDirectory (SHA-256, 4 KiB
//! pages, exec-segment fields, special slots for requirements / entitlements / DER entitlements),
//! the empty requirements set, the XML and DER entitlements blobs and the empty CMS wrapper.
//! Also reads the identifier and entitlements out of an existing signature (the arm64e input's).

use crate::macho::{rd32, rd64, LC_CODE_SIGNATURE, LC_SEGMENT_64};

const PAGE: usize = 4096;
const MAGIC_SUPERBLOB: u32 = 0xfade_0cc0;
const MAGIC_CD: u32 = 0xfade_0c02;
const MAGIC_REQS: u32 = 0xfade_0c01;
const MAGIC_ENTS: u32 = 0xfade_7171;
const MAGIC_DER: u32 = 0xfade_7172;
const MAGIC_WRAPPER: u32 = 0xfade_0b01;

// ---------------------------------------------------------------- SHA-256

pub fn sha256_hex(data: &[u8]) -> String {
    sha256(data).iter().map(|b| format!("{b:02x}")).collect()
}

fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01,
        0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc,
        0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147,
        0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08,
        0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
        0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];
    let mut block = |b: &[u8]| {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(b[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let mut v = h;
        for i in 0..64 {
            let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
            let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
            let t1 = v[7].wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
            let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
            let t2 = s0.wrapping_add(maj);
            v = [t1.wrapping_add(t2), v[0], v[1], v[2], v[3].wrapping_add(t1), v[4], v[5], v[6]];
        }
        for i in 0..8 {
            h[i] = h[i].wrapping_add(v[i]);
        }
    };
    let mut chunks = data.chunks_exact(64);
    for c in &mut chunks {
        block(c);
    }
    let rem = chunks.remainder();
    let mut tail = rem.to_vec();
    tail.push(0x80);
    while tail.len() % 64 != 56 {
        tail.push(0);
    }
    tail.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for c in tail.chunks_exact(64) {
        block(c);
    }
    let mut out = [0u8; 32];
    for i in 0..8 {
        out[i * 4..i * 4 + 4].copy_from_slice(&h[i].to_be_bytes());
    }
    out
}

// ---------------------------------------------------------------- reading an existing signature

/// What the input's LC_CODE_SIGNATURE carries that the output keeps.
#[derive(Default)]
pub struct Identity {
    pub ident: Option<String>,
    /// the whole XML entitlements blob (magic and length included)
    pub ents_xml: Option<Vec<u8>>,
    /// the whole DER entitlements blob
    pub ents_der: Option<Vec<u8>>,
}

fn be32(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(o..o + 4)?.try_into().ok()?))
}

/// Read identifier and entitlements from a thin Mach-O's embedded signature.
pub fn read_identity(data: &[u8]) -> Identity {
    let mut id = Identity::default();
    if data.len() < 32 {
        return id;
    }
    let (ncmds, mut off) = (rd32(data, 16), 32usize);
    for _ in 0..ncmds {
        if off + 8 > data.len() {
            break;
        }
        let (cmd, sz) = (rd32(data, off), rd32(data, off + 4) as usize);
        if cmd == LC_CODE_SIGNATURE {
            if sz < 16 || off + 16 > data.len() {
                break;
            }
            let (o, n) = (rd32(data, off + 8) as usize, rd32(data, off + 12) as usize);
            if let Some(sb) = data.get(o..o + n) {
                parse_superblob(sb, &mut id);
            }
        }
        off += sz.max(8);
    }
    id
}

fn parse_superblob(sb: &[u8], id: &mut Identity) {
    if be32(sb, 0) != Some(MAGIC_SUPERBLOB) {
        return;
    }
    let count = be32(sb, 8).unwrap_or(0) as usize;
    for i in 0..count {
        let (Some(t), Some(o)) = (be32(sb, 12 + 8 * i), be32(sb, 16 + 8 * i)) else { return };
        let o = o as usize;
        let (Some(m), Some(l)) = (be32(sb, o), be32(sb, o + 4)) else { return };
        let Some(blob) = sb.get(o..o + l as usize) else { return };
        match (t, m) {
            (0, MAGIC_CD) if id.ident.is_none() => {
                if let Some(io) = be32(blob, 20) {
                    let io = io as usize;
                    if let Some(e) = blob.get(io..).and_then(|s| s.iter().position(|&c| c == 0)) {
                        id.ident = Some(String::from_utf8_lossy(&blob[io..io + e]).into_owned());
                    }
                }
            }
            (5, MAGIC_ENTS) => id.ents_xml = Some(blob.to_vec()),
            (7, MAGIC_DER) => id.ents_der = Some(blob.to_vec()),
            _ => {}
        }
    }
}

// ---------------------------------------------------------------- entitlements: XML plist -> DER

#[derive(Debug)]
enum Pv {
    Bool(bool),
    Int(i64),
    Str(String),
    Data(Vec<u8>),
    Arr(Vec<Pv>),
    Dict(Vec<(String, Pv)>),
}

struct PlistParser<'a> {
    s: &'a [u8],
    p: usize,
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
}

impl<'a> PlistParser<'a> {
    fn skip_ws(&mut self) {
        while self.p < self.s.len() && self.s[self.p].is_ascii_whitespace() {
            self.p += 1;
        }
    }
    /// next `<...>` tag as (name, is_close, is_selfclose), skipping prolog, doctype and comments
    fn tag(&mut self) -> Result<(String, bool, bool), String> {
        loop {
            self.skip_ws();
            if self.s.get(self.p) != Some(&b'<') {
                return Err(format!("plist: expected a tag at {}", self.p));
            }
            let rest = &self.s[self.p..];
            let end = if rest.starts_with(b"<!--") {
                rest.windows(3).position(|w| w == b"-->").map(|e| e + 3)
            } else {
                rest.iter().position(|&c| c == b'>').map(|e| e + 1)
            }
            .ok_or("plist: unterminated tag")?;
            let body = String::from_utf8_lossy(&rest[1..end - 1]).into_owned();
            self.p += end;
            if body.starts_with('?') || body.starts_with('!') {
                continue;
            }
            let close = body.starts_with('/');
            let selfc = body.ends_with('/');
            let name = body.trim_matches('/').split_whitespace().next().unwrap_or("").to_string();
            return Ok((name, close, selfc));
        }
    }
    fn text(&mut self) -> String {
        let st = self.p;
        while self.p < self.s.len() && self.s[self.p] != b'<' {
            self.p += 1;
        }
        unescape(&String::from_utf8_lossy(&self.s[st..self.p]))
    }
    fn value(&mut self, name: &str, selfc: bool) -> Result<Pv, String> {
        match name {
            "true" => Ok(Pv::Bool(true)),
            "false" => Ok(Pv::Bool(false)),
            "string" | "integer" | "data" | "real" | "date" => {
                let t = if selfc { String::new() } else {
                    let t = self.text();
                    self.tag()?; // closing tag
                    t
                };
                match name {
                    "string" => Ok(Pv::Str(t)),
                    "integer" => Ok(Pv::Int(t.trim().parse().map_err(|_| format!("plist: bad integer {t}"))?)),
                    "data" => Ok(Pv::Data(b64(&t)?)),
                    _ => Err(format!("plist: <{name}> not supported in entitlements")),
                }
            }
            "array" => {
                let mut v = vec![];
                if !selfc {
                    loop {
                        let (n, close, sc) = self.tag()?;
                        if close {
                            break;
                        }
                        v.push(self.value(&n, sc)?);
                    }
                }
                Ok(Pv::Arr(v))
            }
            "dict" => {
                let mut v = vec![];
                if !selfc {
                    loop {
                        let (n, close, _) = self.tag()?;
                        if close {
                            break;
                        }
                        if n != "key" {
                            return Err(format!("plist: expected <key>, got <{n}>"));
                        }
                        let k = self.text();
                        self.tag()?;
                        let (vn, _, vsc) = self.tag()?;
                        v.push((k, self.value(&vn, vsc)?));
                    }
                }
                Ok(Pv::Dict(v))
            }
            _ => Err(format!("plist: unsupported <{name}>")),
        }
    }
}

fn b64(s: &str) -> Result<Vec<u8>, String> {
    let mut out = vec![];
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err("plist: bad base64".into()),
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

fn der_tlv(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut o = vec![tag];
    let n = body.len();
    if n < 0x80 {
        o.push(n as u8);
    } else {
        let b: Vec<u8> = n.to_be_bytes().iter().copied().skip_while(|&x| x == 0).collect();
        o.push(0x80 | b.len() as u8);
        o.extend_from_slice(&b);
    }
    o.extend_from_slice(body);
    o
}

fn der_int(v: i64) -> Vec<u8> {
    let b = v.to_be_bytes();
    let mut s = 0;
    while s < 7 && ((b[s] == 0 && b[s + 1] & 0x80 == 0) || (b[s] == 0xff && b[s + 1] & 0x80 != 0)) {
        s += 1;
    }
    der_tlv(0x02, &b[s..])
}

fn der_val(v: &Pv) -> Vec<u8> {
    match v {
        Pv::Bool(b) => der_tlv(0x01, &[if *b { 0xff } else { 0 }]),
        Pv::Int(i) => der_int(*i),
        Pv::Str(s) => der_tlv(0x0c, s.as_bytes()),
        Pv::Data(d) => der_tlv(0x04, d),
        Pv::Arr(a) => der_tlv(0x30, &a.iter().flat_map(der_val).collect::<Vec<u8>>()),
        Pv::Dict(d) => der_dict(d),
    }
}

fn der_dict(d: &[(String, Pv)]) -> Vec<u8> {
    // codesign emits the keys sorted (byte order), whatever order the plist has them in
    let mut d: Vec<&(String, Pv)> = d.iter().collect();
    d.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let mut body = vec![];
    for (k, v) in d {
        let mut pair = der_tlv(0x0c, k.as_bytes());
        pair.extend(der_val(v));
        body.extend(der_tlv(0x30, &pair));
    }
    der_tlv(0xb0, &body)
}

/// The DER entitlements blob (magic 0xfade7172) for an XML entitlements plist.
pub fn ents_der_blob(xml: &[u8]) -> Result<Vec<u8>, String> {
    let mut p = PlistParser { s: xml, p: 0 };
    let (n, _, _) = p.tag()?;
    if n != "plist" {
        return Err("entitlements: not a plist".into());
    }
    let (n, _, sc) = p.tag()?;
    let Pv::Dict(d) = p.value(&n, sc)? else { return Err("entitlements: top level is not a dict".into()) };
    let mut body = der_int(1);
    body.extend(der_dict(&d));
    Ok(blob(MAGIC_DER, &der_tlv(0x70, &body)))
}

/// execSegFlags bits that codesign derives from the entitlements
fn exec_seg_flags(xml: &[u8]) -> u64 {
    let mut p = PlistParser { s: xml, p: 0 };
    let Ok((n, _, _)) = p.tag() else { return 0 };
    if n != "plist" {
        return 0;
    }
    let Ok((n, _, sc)) = p.tag() else { return 0 };
    let Ok(Pv::Dict(d)) = p.value(&n, sc) else { return 0 };
    let mut f = 0;
    for (k, v) in &d {
        if !matches!(v, Pv::Bool(true)) {
            continue;
        }
        // fitted to codesign's output: the hardened-runtime bits (JIT, debugger, ...) are not set without --options runtime
        f |= match k.as_str() {
            "get-task-allow" | "run-unsigned-code" => 0x10,
            "com.apple.private.cs.debugger" => 0x20,
            "com.apple.private.skip-library-validation" => 0x80,
            "com.apple.private.amfi.can-load-cdhash" => 0x100,
            "com.apple.private.amfi.can-execute-cdhash" => 0x200,
            _ => 0,
        };
    }
    f
}

// ---------------------------------------------------------------- writing

fn blob(magic: u32, body: &[u8]) -> Vec<u8> {
    let mut o = magic.to_be_bytes().to_vec();
    o.extend_from_slice(&((body.len() + 8) as u32).to_be_bytes());
    o.extend_from_slice(body);
    o
}

pub struct SignOpts<'a> {
    pub ident: &'a str,
    /// XML entitlements file contents
    pub ents: Option<&'a [u8]>,
    /// ready-made DER blob for `ents` (else generated from the XML)
    pub ents_der: Option<&'a [u8]>,
    /// ld64-style "linker-signed" signature: flags 0x20002, CodeDirectory only, no special slots
    pub linker_signed: bool,
}

fn align(v: usize, a: usize) -> usize {
    (v + a - 1) / a * a
}

/// Sign a thin x86_64 Mach-O image in place of any signature it already has.
pub fn sign(mut buf: Vec<u8>, o: &SignOpts) -> Result<Vec<u8>, String> {
    if buf.len() < 32 || rd32(&buf, 0) != 0xfeedfacf {
        return Err("codesign: not a 64-bit thin Mach-O".into());
    }
    let ncmds = rd32(&buf, 16) as usize;
    let mut sizeofcmds = rd32(&buf, 20) as usize;
    let filetype = rd32(&buf, 12);
    // drop an existing signature (it must be the tail of the file)
    let mut off = 32usize;
    let mut old_sig = None;
    let mut old_sig_bytes: (usize, Vec<u8>) = (0, vec![]);
    let (mut linkedit, mut text, mut first_content) = (None, None, usize::MAX);
    let mut info_plist: Option<(usize, usize)> = None; // __TEXT,__info_plist (file offset, size)
    for _ in 0..ncmds {
        let (cmd, sz) = (rd32(&buf, off), rd32(&buf, off + 4) as usize);
        if cmd == LC_CODE_SIGNATURE {
            old_sig = Some((off, sz, rd32(&buf, off + 8) as usize));
        } else if cmd == LC_SEGMENT_64 {
            let name = &buf[off + 8..off + 24];
            let name = &name[..name.iter().position(|&c| c == 0).unwrap_or(16)];
            if name == b"__LINKEDIT" {
                linkedit = Some(off);
            } else if name == b"__TEXT" {
                text = Some(off);
            }
            for i in 0..rd32(&buf, off + 64) as usize {
                let so = off + 72 + i * 80;
                let (offset, size, ty) = (rd32(&buf, so + 48) as usize, rd64(&buf, so + 40), rd32(&buf, so + 64) & 0xff);
                if &buf[so..so + 13] == b"__info_plist\0" && name == b"__TEXT" && offset > 0 && size > 0 {
                    info_plist = Some((offset, size as usize));
                }
                if offset > 0 && size > 0 && !matches!(ty, 1 | 0xc | 0x12) {
                    first_content = first_content.min(offset);
                }
            }
        }
        off += sz;
    }
    let (linkedit, text) = (linkedit.ok_or("codesign: no __LINKEDIT")?, text.ok_or("codesign: no __TEXT")?);
    if let Some((cmd_off, sz, data_off)) = old_sig {
        if cmd_off + sz != 32 + sizeofcmds {
            return Err("codesign: existing LC_CODE_SIGNATURE is not the last load command".into());
        }
        // codesign writes the new signature over the old one in place and leaves the old bytes
        // past the new SuperBlob, so keep them to come out byte-identical
        old_sig_bytes = (data_off, buf[data_off..].to_vec());
        buf.truncate(data_off);
        for b in &mut buf[cmd_off..cmd_off + sz] {
            *b = 0;
        }
        sizeofcmds -= sz;
        let nc = (ncmds - 1) as u32;
        buf[16..20].copy_from_slice(&nc.to_le_bytes());
        buf[20..24].copy_from_slice(&(sizeofcmds as u32).to_le_bytes());
    }
    let ncmds = rd32(&buf, 16) as usize;
    if 32 + sizeofcmds + 16 > first_content {
        return Err(format!("codesign: no room for LC_CODE_SIGNATURE ({} + 16 > {first_content:#x})", 32 + sizeofcmds));
    }
    let le_fileoff = rd64(&buf, linkedit + 40) as usize;
    let data_off = align(buf.len(), 16);
    buf.resize(data_off, 0);

    // blobs
    let reqs = blob(MAGIC_REQS, &[0, 0, 0, 0]);
    let ents_xml = o.ents.map(|e| blob(MAGIC_ENTS, e));
    let ents_der = match (o.ents, o.ents_der) {
        (Some(_), Some(d)) => Some(d.to_vec()),
        (Some(e), None) => Some(ents_der_blob(e)?),
        _ => None,
    };
    let wrapper = blob(MAGIC_WRAPPER, &[]);
    // codesign binds an embedded __TEXT,__info_plist through special slot 1 (cdInfoSlot)
    let info_hash = info_plist.and_then(|(off, sz)| buf.get(off..off + sz)).map(sha256);
    let nspecial = if o.linker_signed { 0 } else if ents_xml.is_some() { 7 } else { 2 };
    let mut special: Vec<[u8; 32]> = vec![[0u8; 32]; nspecial];
    if !o.linker_signed {
        // special[k] is slot k+1 (2 requirements, 5 entitlements, 7 DER entitlements)
        special[1] = sha256(&reqs);
        if let Some(h) = info_hash {
            special[0] = h;
        }
        if let (Some(x), Some(d)) = (&ents_xml, &ents_der) {
            special[4] = sha256(x);
            special[6] = sha256(d);
        }
    }
    let ncode = align(data_off, PAGE) / PAGE;
    let ident = o.ident.as_bytes();
    let hash_off = 88 + ident.len() + 1 + nspecial * 32;
    let cd_len = hash_off + ncode * 32;
    let mut blobs: Vec<(u32, Vec<u8>)> = vec![(0, vec![])];
    if !o.linker_signed {
        blobs.push((2, reqs.clone()));
        if let (Some(x), Some(d)) = (&ents_xml, &ents_der) {
            blobs.push((5, x.clone()));
            blobs.push((7, d.clone()));
        }
        blobs.push((0x10000, wrapper));
    }
    let hdr_len = 12 + 8 * blobs.len();
    let sb_len = hdr_len + cd_len + blobs.iter().map(|b| b.1.len()).sum::<usize>();
    // the room codesign reserves for the signature: fitted to its output (150 entitlement sets)
    let sig_size = if o.linker_signed { align(sb_len, 8) } else { ((sb_len + 7) & !15) + 16 };
    let total = data_off + sig_size;

    // load command + LINKEDIT sizes, as codesign leaves them
    let at = 32 + sizeofcmds;
    buf.resize(total, 0);
    for (i, v) in [LC_CODE_SIGNATURE, 16, data_off as u32, sig_size as u32].iter().enumerate() {
        buf[at + i * 4..at + i * 4 + 4].copy_from_slice(&v.to_le_bytes());
    }
    buf[16..20].copy_from_slice(&((ncmds + 1) as u32).to_le_bytes());
    buf[20..24].copy_from_slice(&((sizeofcmds + 16) as u32).to_le_bytes());
    let le_filesize = total - le_fileoff;
    buf[linkedit + 48..linkedit + 56].copy_from_slice(&(le_filesize as u64).to_le_bytes());
    let vmsize = align(le_filesize, 0x4000) as u64;
    // codesign resets vmsize to fit, shrinking it too when a bigger (CMS) signature was replaced
    buf[linkedit + 32..linkedit + 40].copy_from_slice(&vmsize.to_le_bytes());

    // CodeDirectory
    let mut cd = Vec::with_capacity(cd_len);
    let flags: u32 = if o.linker_signed { 0x20002 } else { 0x2 };
    let be = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_be_bytes());
    be(&mut cd, MAGIC_CD);
    be(&mut cd, cd_len as u32);
    be(&mut cd, 0x20400);
    be(&mut cd, flags);
    be(&mut cd, hash_off as u32);
    be(&mut cd, 88);
    be(&mut cd, nspecial as u32);
    be(&mut cd, ncode as u32);
    be(&mut cd, data_off as u32);
    cd.extend_from_slice(&[32, 2, 0, 12]); // hashSize, SHA-256, platform, 4 KiB pages
    cd.extend_from_slice(&[0; 16]); // spare2, scatter, team, spare3
    cd.extend_from_slice(&0u64.to_be_bytes()); // codeLimit64
    let (tfo, tfs) = (rd64(&buf, text + 40), rd64(&buf, text + 48));
    let mut esf: u64 = if filetype == 2 { 1 } else { 0 };
    if let Some(e) = o.ents {
        esf |= exec_seg_flags(e);
    }
    cd.extend_from_slice(&tfo.to_be_bytes());
    cd.extend_from_slice(&tfs.to_be_bytes());
    cd.extend_from_slice(&esf.to_be_bytes());
    cd.extend_from_slice(ident);
    cd.push(0);
    for h in special.iter().rev() {
        cd.extend_from_slice(h);
    }
    debug_assert_eq!(cd.len(), hash_off);
    for p in 0..ncode {
        cd.extend_from_slice(&sha256(&buf[p * PAGE..((p + 1) * PAGE).min(data_off)]));
    }
    blobs[0].1 = cd;

    // SuperBlob
    let mut sb = Vec::with_capacity(sig_size);
    be(&mut sb, MAGIC_SUPERBLOB);
    be(&mut sb, sb_len as u32);
    be(&mut sb, blobs.len() as u32);
    let mut bo = hdr_len;
    for (t, b) in &blobs {
        be(&mut sb, *t);
        be(&mut sb, bo as u32);
        bo += b.len();
    }
    for (_, b) in &blobs {
        sb.extend_from_slice(b);
    }
    buf[data_off..data_off + sb.len()].copy_from_slice(&sb);
    if old_sig_bytes.0 == data_off {
        let tail = data_off + sb.len()..total;
        let src = &old_sig_bytes.1;
        for i in tail {
            if let Some(&b) = src.get(i - data_off) {
                buf[i] = b;
            }
        }
    }
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_vectors() {
        let hex = |d: [u8; 32]| d.iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(hex(sha256(b"")), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(hex(sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let long = vec![b'a'; 1000];
        assert_eq!(hex(sha256(&long)), "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3");
    }
}
