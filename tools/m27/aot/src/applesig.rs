//! Is this Mach-O signed by Apple, as one of the system's own programs (`anchor apple`)? Checked, not read off:
//!
//! 1. every page of the file up to the signature has the hash that the CodeDirectory gives it, and so have the requirements
//!    and both forms of the entitlements;
//! 2. the CMS signature covers that CodeDirectory (its digest is a signed attribute);
//! 3. the signer's certificate comes from "Apple Code Signing Certification Authority", and that one from the Apple Root CA,
//!    whose fingerprint stands here.
//!
//! Developers' certificates come from other intermediates (Developer ID, WWDR), so their programs fail at 3; an ad-hoc
//! signature has no CMS at all.
//!
//! Not checked: the Info.plist and the bundle's resources (their hashes are in the CodeDirectory, the files aren't in this one),
//! and the certificates' dates and revocation: Apple's signatures outlive their certificates.
//!
//! Only public keys are used here, so nothing has to run in constant time.

use crate::codesign::sha256;

/// SHA-256 of the certificate "Apple Root CA" (apple.com/certificateauthority, AppleIncRootCertificate.cer).
pub const APPLE_ROOT: [u8; 32] = [
    0xb0, 0xb1, 0x73, 0x0e, 0xcb, 0xc7, 0xff, 0x45, 0x05, 0x14, 0x2c, 0x49, 0xf1, 0x29, 0x5e, 0x6e, 0xda, 0x6b, 0xca, 0xed, 0x7e, 0x2c, 0x68, 0xc5, 0xbe, 0x91, 0xb5, 0xa1, 0x10, 0x01, 0xf0, 0x24,
];
const INTERMEDIATE: (&[u8], &[u8]) = (b"Apple Code Signing Certification Authority", b"Apple Inc.");

/// What a signature that holds says about its program.
#[derive(Debug, PartialEq)]
pub struct Signed {
    pub ident: String,
    pub platform: u8,
    /// the XML entitlements, without the blob's head
    pub ents: Option<Vec<u8>>,
    /// the whole requirements set
    pub reqs: Vec<u8>,
}

fn be32(b: &[u8], o: usize) -> Option<usize> {
    Some(u32::from_be_bytes(b.get(o..o.checked_add(4)?)?.try_into().ok()?) as usize)
}
fn le32(b: &[u8], o: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(o..o.checked_add(4)?)?.try_into().ok()?) as usize)
}

/// Checks the thin 64-bit Mach-O `file` against the root certificate with the fingerprint `root` (APPLE_ROOT).
pub fn verify(file: &[u8], root: &[u8; 32]) -> Result<Signed, &'static str> {
    if le32(file, 0) != Some(0xfeed_facf) {
        return Err("not a thin 64-bit Mach-O");
    }
    let (mut off, mut at) = (32usize, None);
    for _ in 0..le32(file, 16).ok_or("short header")? {
        let (cmd, size) = (le32(file, off).ok_or("short load command")?, le32(file, off + 4).ok_or("short load command")?);
        if cmd == 0x1d {
            if at.is_some() {
                return Err("two signatures");
            }
            at = Some((le32(file, off + 8).ok_or("short load command")?, le32(file, off + 12).ok_or("short load command")?));
        }
        off += size.max(8);
    }
    let (start, len) = at.ok_or("not signed")?;
    let sb = start.checked_add(len).and_then(|e| file.get(start..e)).ok_or("the signature is outside the file")?;
    if be32(sb, 0) != Some(0xfade_0cc0) {
        return Err("no embedded signature");
    }
    let mut blobs: Vec<(usize, &[u8])> = vec![];
    for i in 0..be32(sb, 8).ok_or("short signature")?.min(64) {
        let (kind, o) = (be32(sb, 12 + 8 * i).ok_or("short signature")?, be32(sb, 16 + 8 * i).ok_or("short signature")?);
        let n = be32(sb, o.saturating_add(4)).ok_or("a blob is outside the signature")?;
        let b = o.checked_add(n).and_then(|e| sb.get(o..e)).ok_or("a blob is outside the signature")?;
        if n < 8 || blobs.iter().any(|x| x.0 == kind) {
            return Err("a blob is empty or there twice");
        }
        blobs.push((kind, b));
    }
    let blob = |kind: usize, magic: usize| blobs.iter().find(|b| b.0 == kind).map(|b| b.1).filter(|b| be32(b, 0) == Some(magic));

    // The CMS signature is over the first CodeDirectory. A few programs have one with SHA-1 there, for old systems, and the one
    // with SHA-256 as the second: then only the second is believed, and its digest must be a signed attribute too.
    let first = blob(0, 0xfade_0c02).ok_or("no CodeDirectory")?;
    let is_sha256 = |cd: &[u8]| (cd.get(36), cd.get(37)) == (Some(&32), Some(&2));
    let cd = if is_sha256(first) { first } else { blob(0x1000, 0xfade_0c02).filter(|c| is_sha256(c)).ok_or("no CodeDirectory with SHA-256")? };
    let field = |o: usize| be32(cd, o).ok_or("short CodeDirectory");
    let (hashes, name, special, code, limit) = (field(16)?, field(20)?, field(24)?, field(28)?, field(32)?);
    let page = 1usize.checked_shl(cd[39] as u32).filter(|p| (4096..=65536).contains(p)).ok_or("odd page size")?;
    let slot = |o: Option<usize>| o.and_then(|o| cd.get(o..o.checked_add(32)?));
    if limit != start || code != limit.div_ceil(page) {
        return Err("the CodeDirectory doesn't cover the whole file");
    }
    for (i, p) in file[..limit].chunks(page).enumerate() {
        if slot(hashes.checked_add(32 * i)) != Some(&sha256(p)[..]) {
            return Err("a page was changed after it was signed");
        }
    }
    // requirements, entitlements as XML and as DER: a blob without its hash, or a hash without its blob, is refused too
    for (kind, magic) in [(2, 0xfade_0c01), (5, 0xfade_7171), (7, 0xfade_7172)] {
        let want = if kind <= special { slot(hashes.checked_sub(32 * kind)) } else { None }.filter(|h| h.iter().any(|&b| b != 0));
        let have = blob(kind, magic).map(sha256);
        if want != have.as_ref().map(|h| &h[..]) || (have.is_none() && blobs.iter().any(|b| b.0 == kind)) {
            return Err("requirements or entitlements were changed after they were signed");
        }
    }
    cms(&blob(0x10000, 0xfade_0b01).filter(|b| b.len() > 8).ok_or("ad hoc: nobody signed it")?[8..], first, cd, root)?;
    let id = cd.get(name..).and_then(|s| s.split(|&c| c == 0).next()).ok_or("no identifier")?;
    Ok(Signed {
        ident: String::from_utf8(id.to_vec()).map_err(|_| "odd identifier")?,
        platform: cd[38],
        ents: blob(5, 0xfade_7171).map(|b| b[8..].to_vec()),
        reqs: blob(2, 0xfade_0c01).ok_or("no requirements")?.to_vec(),
    })
}

/// One DER element: its tag, its content, and all of it with the head.
#[derive(Clone, Copy)]
struct Der<'a> {
    tag: u8,
    body: &'a [u8],
    all: &'a [u8],
}

/// The elements that `b` is made of; None if it isn't DER to its last byte.
fn items(mut b: &[u8]) -> Option<Vec<Der<'_>>> {
    let mut out = vec![];
    while !b.is_empty() {
        let (tag, l) = (b[0], *b.get(1)? as usize);
        let (head, n) = match l {
            0..=0x7f => (2, l),
            0x81..=0x83 => (2 + l - 0x80, b.get(2..2 + l - 0x80)?.iter().fold(0, |a, &x| a << 8 | x as usize)),
            _ => return None,
        };
        let all = b.get(..head + n)?;
        out.push(Der { tag, body: &all[head..], all });
        b = &b[head + n..];
    }
    Some(out)
}

const OID_SIGNED_DATA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 7, 2];
const OID_MESSAGE_DIGEST: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 9, 4];
/// Apple's: a SET of (hash algorithm, digest), one for each CodeDirectory
const OID_CD_DIGESTS: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x63, 0x64, 9, 2];
const OID_SHA256: &[u8] = &[0x60, 0x86, 0x48, 1, 0x65, 3, 4, 2, 1];
const OID_RSA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 1];
const OID_RSA_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 1, 1, 11];
const OID_CN: &[u8] = &[0x55, 4, 3];
const OID_O: &[u8] = &[0x55, 4, 10];

struct Cert<'a> {
    all: &'a [u8],
    tbs: &'a [u8],
    sha256: bool,
    signature: &'a [u8],
    subject: &'a [u8],
    n: &'a [u8],
    e: &'a [u8],
}

fn oid<'a>(alg: &Der<'a>) -> Option<&'a [u8]> {
    items(alg.body)?.first().filter(|o| o.tag == 6).map(|o| o.body)
}

fn cert(all: &[u8]) -> Option<Cert<'_>> {
    let c = items(items(all)?.first()?.body)?;
    let [tbs, alg, sig] = c[..] else { return None };
    let t = items(tbs.body)?;
    // [0] version, serial number, algorithm, issuer, validity, subject, key
    if t.first()?.tag != 0xa0 {
        return None;
    }
    let key = items(t.get(6)?.body)?;
    if oid(key.first()?)? != OID_RSA {
        return None;
    }
    let pk = items(items(key.get(1)?.body.strip_prefix(&[0])?)?.first()?.body)?;
    let int = |i: usize| pk.get(i).filter(|x| x.tag == 2).map(|x| x.body.strip_prefix(&[0]).unwrap_or(x.body));
    Some(Cert { all, tbs: tbs.all, sha256: oid(&alg)? == OID_RSA_SHA256 && oid(t.get(2)?)? == OID_RSA_SHA256, signature: sig.body.strip_prefix(&[0])?, subject: t.get(5)?.body, n: int(0)?, e: int(1)? })
}

/// The only value of `key` in a certificate's subject.
fn named<'a>(subject: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    let mut found = None;
    for set in items(subject)? {
        for pair in items(set.body)? {
            let kv = items(pair.body)?;
            if kv.first()?.body == key && found.replace(kv.get(1)?.body).is_some() {
                return None;
            }
        }
    }
    found
}

/// `first` is the CodeDirectory that is signed, `cd` the one that is believed (often the same).
fn cms(b: &[u8], first: &[u8], cd: &[u8], root: &[u8; 32]) -> Result<(), &'static str> {
    let odd = "the CMS signature can't be read";
    // Apple's blob may be padded behind the signature: only its first element counts
    let len = match b.get(..4).ok_or(odd)? {
        [0x30, 0x82, h, l] => 4 + ((*h as usize) << 8 | *l as usize),
        _ => return Err(odd),
    };
    let info = items(items(b.get(..len).ok_or(odd)?).ok_or(odd)?[0].body).ok_or(odd)?;
    if info.len() != 2 || info[0].body != OID_SIGNED_DATA || info[1].tag != 0xa0 {
        return Err(odd);
    }
    let data = items(items(info[1].body).and_then(|x| x.first().copied()).ok_or(odd)?.body).ok_or(odd)?;
    let certs = data.iter().find(|x| x.tag == 0xa0).and_then(|x| items(x.body)).ok_or(odd)?;
    let certs: Vec<Cert> = certs.iter().filter_map(|c| cert(c.all)).collect();
    let signers = data.last().filter(|x| x.tag == 0x31).and_then(|x| items(x.body)).ok_or(odd)?;
    let [signer] = signers[..] else { return Err("not exactly one signer") };
    let s = items(signer.body).ok_or(odd)?;
    // version, signer, digest algorithm, [0] signed attributes, signature algorithm, signature
    if s.len() < 6 || oid(&s[2]) != Some(OID_SHA256) || s[3].tag != 0xa0 || !matches!(oid(&s[4]), Some(OID_RSA | OID_RSA_SHA256)) || s[5].tag != 4 {
        return Err("a kind of signature Apple doesn't use for the system");
    }
    let (mut digest, mut others) = (None, vec![]);
    for a in items(s[3].body).ok_or(odd)? {
        let kv = items(a.body).ok_or(odd)?;
        if kv.first().map(|k| k.body) == Some(OID_MESSAGE_DIGEST) {
            let v = kv.get(1).and_then(|v| items(v.body)).ok_or(odd)?;
            if v.len() != 1 || digest.replace(v[0].body).is_some() {
                return Err("not exactly one digest");
            }
        }
        if kv.first().map(|k| k.body) == Some(OID_CD_DIGESTS) {
            others.extend(items(kv.get(1).ok_or(odd)?.body).ok_or(odd)?);
        }
    }
    let listed = |o: &Der| items(o.body).is_some_and(|x| x.len() == 2 && x[0].body == OID_SHA256 && x[1].body == sha256(cd));
    if digest != Some(&sha256(first)[..]) || (first != cd && !others.iter().any(listed)) {
        return Err("the signature is for another CodeDirectory");
    }
    // what is signed is the attributes as a SET
    let signed = [&[0x31], &s[3].all[1..]].concat();
    let top = certs.iter().find(|c| sha256(c.all) == *root).ok_or("not from the Apple Root CA")?;
    let from = |c: &Cert, by: &Cert| c.sha256 && rsa_sha256(by.n, by.e, c.signature, c.tbs);
    let mid = certs.iter().find(|c| named(c.subject, OID_CN) == Some(INTERMEDIATE.0) && named(c.subject, OID_O) == Some(INTERMEDIATE.1) && from(c, top)).ok_or("not from Apple's own code signing authority")?;
    if !certs.iter().any(|c| from(c, mid) && rsa_sha256(c.n, c.e, s[5].body, &signed)) {
        return Err("the signature doesn't match the signer's certificate");
    }
    Ok(())
}

/// PKCS #1 v1.5 with SHA-256: the whole block that a right signature opens to is built here and compared.
fn rsa_sha256(n: &[u8], e: &[u8], sig: &[u8], msg: &[u8]) -> bool {
    const HEAD: [u8; 19] = [0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05, 0x00, 0x04, 0x20];
    if !(256..=512).contains(&n.len()) || n[0] < 0x80 || n[n.len() - 1] & 1 == 0 || e != [1, 0, 1] || sig.len() != n.len() || sig >= n {
        return false;
    }
    let mut want = vec![0, 1];
    want.resize(n.len() - 52, 0xff);
    want.push(0);
    want.extend(HEAD);
    want.extend(sha256(msg));
    // sig ^ 65537
    let (m, s) = (limbs(n), limbs(sig));
    let mut x = s.clone();
    for _ in 0..16 {
        x = mul(&x, &x, &m);
    }
    mul(&x, &s, &m) == limbs(&want)
}

/// Big-endian bytes as 64-bit digits, lowest first.
fn limbs(b: &[u8]) -> Vec<u64> {
    b.rchunks(8).map(|c| c.iter().fold(0, |a, &x| a << 8 | x as u64)).collect()
}

/// a * b mod m, bit by bit (a, b < m, all of the same length): slow, short, and used for a few dozen programs only.
fn mul(a: &[u64], b: &[u64], m: &[u64]) -> Vec<u64> {
    // r = r + y mod m
    let add = |r: &mut Vec<u64>, y: &[u64]| {
        let mut carry = 0u128;
        for i in 0..m.len() {
            carry += r[i] as u128 + y[i] as u128;
            r[i] = carry as u64;
            carry >>= 64;
        }
        if carry != 0 || r.iter().rev().ge(m.iter().rev()) {
            let mut borrow = false;
            for i in 0..m.len() {
                let (d, b1) = r[i].overflowing_sub(m[i]);
                let (d, b2) = d.overflowing_sub(borrow as u64);
                (r[i], borrow) = (d, b1 || b2);
            }
        }
    };
    let mut r = vec![0; m.len()];
    for i in (0..64 * m.len()).rev() {
        let twice = r.clone();
        add(&mut r, &twice);
        if b[i / 64] >> (i % 64) & 1 == 1 {
            add(&mut r, a);
        }
    }
    r
}
