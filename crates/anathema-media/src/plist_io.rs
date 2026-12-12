//! Binary plist (bplist00) reader/writer and an XML writer for [`crate::plist::Value`], so the host can do what
//! `plutil`, `defaults` and `PlistBuddy` did in the install guest. No dependency: only the types the target's
//! property lists use (dict, array, string, int, real, bool, data). `date` is read, not written.
use crate::plist::Value;
use anyhow::{bail, ensure, Result};

fn be(b: &[u8]) -> u64 {
    b.iter().fold(0u64, |a, x| a << 8 | *x as u64)
}

pub fn is_binary(b: &[u8]) -> bool {
    b.starts_with(b"bplist00")
}

/// Parse a bplist00 file.
pub fn parse_binary(b: &[u8]) -> Result<Value> {
    ensure!(is_binary(b) && b.len() >= 40, "not a bplist00");
    let t = &b[b.len() - 32..];
    let (osz, rsz, n, top, tab) = (t[6] as usize, t[7] as usize, be(&t[8..16]) as usize, be(&t[16..24]) as usize, be(&t[24..32]) as usize);
    ensure!((1..=8).contains(&osz) && (1..=8).contains(&rsz) && top < n && tab + n * osz <= b.len() - 32, "bad bplist trailer");
    let off = |i: usize| be(&b[tab + i * osz..tab + (i + 1) * osz]) as usize;
    fn len_at(b: &[u8], p: &mut usize, m: u8) -> Result<usize> {
        let l = (m & 0xF) as usize;
        if l != 0xF {
            return Ok(l);
        }
        ensure!(*p < b.len() && b[*p] >> 4 == 1, "bad length marker");
        let w = 1usize << (b[*p] & 0xF);
        ensure!(*p + 1 + w <= b.len(), "truncated");
        let v = be(&b[*p + 1..*p + 1 + w]) as usize;
        *p += 1 + w;
        Ok(v)
    }
    fn obj(b: &[u8], off: &dyn Fn(usize) -> usize, rsz: usize, i: usize, depth: u32) -> Result<Value> {
        ensure!(depth < 64, "bplist nesting too deep");
        let mut p = off(i);
        ensure!(p < b.len(), "bad offset");
        let m = b[p];
        p += 1;
        Ok(match m >> 4 {
            0 => match m {
                8 => Value::Bool(false),
                9 => Value::Bool(true),
                _ => bail!("unsupported bplist singleton {m:#x}"),
            },
            1 => {
                let w = 1usize << (m & 0xF);
                ensure!(w <= 8 && p + w <= b.len(), "bad int");
                Value::Int(if w == 8 { be(&b[p..p + 8]) as i64 } else { be(&b[p..p + w]) as i64 })
            }
            2 => {
                let w = 1usize << (m & 0xF);
                ensure!(p + w <= b.len(), "bad real");
                Value::Real(if w == 4 { f32::from_bits(be(&b[p..p + 4]) as u32) as f64 } else { f64::from_bits(be(&b[p..p + 8])) })
            }
            3 => Value::Date(format!("{}", f64::from_bits(be(&b[p..p + 8])))),
            4 => {
                let l = len_at(b, &mut p, m)?;
                ensure!(p + l <= b.len(), "truncated data");
                Value::Data(b[p..p + l].to_vec())
            }
            5 => {
                let l = len_at(b, &mut p, m)?;
                ensure!(p + l <= b.len(), "truncated string");
                Value::Str(String::from_utf8_lossy(&b[p..p + l]).into_owned())
            }
            6 => {
                let l = len_at(b, &mut p, m)?;
                ensure!(p + 2 * l <= b.len(), "truncated string");
                let u: Vec<u16> = (0..l).map(|k| be(&b[p + 2 * k..p + 2 * k + 2]) as u16).collect();
                Value::Str(String::from_utf16_lossy(&u))
            }
            0xA => {
                let l = len_at(b, &mut p, m)?;
                ensure!(p + l * rsz <= b.len(), "truncated array");
                Value::Array((0..l).map(|k| obj(b, off, rsz, be(&b[p + k * rsz..p + (k + 1) * rsz]) as usize, depth + 1)).collect::<Result<_>>()?)
            }
            0xD => {
                let l = len_at(b, &mut p, m)?;
                ensure!(p + 2 * l * rsz <= b.len(), "truncated dict");
                let mut d = Vec::with_capacity(l);
                for k in 0..l {
                    let ki = be(&b[p + k * rsz..p + (k + 1) * rsz]) as usize;
                    let vi = be(&b[p + (l + k) * rsz..p + (l + k + 1) * rsz]) as usize;
                    let Value::Str(key) = obj(b, off, rsz, ki, depth + 1)? else { bail!("non-string dict key") };
                    d.push((key, obj(b, off, rsz, vi, depth + 1)?));
                }
                Value::Dict(d)
            }
            x => bail!("unsupported bplist object type {x:#x}"),
        })
    }
    obj(b, &off, rsz, top, 0)
}

fn marker(out: &mut Vec<u8>, m: u8, n: usize) {
    if n < 15 {
        out.push(m << 4 | n as u8);
    } else {
        out.push(m << 4 | 0xF);
        out.extend_from_slice(&[0x13]);
        out.extend_from_slice(&(n as u64).to_be_bytes());
    }
}

/// Serialise to bplist00 (2-byte object references up to 65535 objects, else 4; 4-byte offsets).
pub fn to_binary(v: &Value) -> Result<Vec<u8>> {
    fn count(v: &Value) -> usize {
        match v {
            Value::Array(a) => 1 + a.iter().map(count).sum::<usize>(),
            Value::Dict(d) => 1 + d.iter().map(|(_, x)| 1 + count(x)).sum::<usize>(),
            _ => 1,
        }
    }
    fn emit(v: &Value, objs: &mut Vec<Vec<u8>>, rs: usize) -> Result<usize> {
        let idx = objs.len();
        objs.push(vec![]);
        let r = |i: usize| (i as u64).to_be_bytes()[8 - rs..].to_vec();
        let mut o = vec![];
        match v {
            Value::Bool(x) => o.push(if *x { 9 } else { 8 }),
            Value::Int(i) => match *i {
                0..=0xFF => o.extend_from_slice(&[0x10, *i as u8]),
                0x100..=0xFFFF => (o.push(0x11), o.extend_from_slice(&(*i as u16).to_be_bytes())).1,
                0x1_0000..=0xFFFF_FFFF => (o.push(0x12), o.extend_from_slice(&(*i as u32).to_be_bytes())).1,
                _ => (o.push(0x13), o.extend_from_slice(&i.to_be_bytes())).1,
            },
            Value::Real(x) => (o.push(0x23), o.extend_from_slice(&x.to_bits().to_be_bytes())).1,
            Value::Data(d) => (marker(&mut o, 4, d.len()), o.extend_from_slice(d)).1,
            Value::Str(s) if s.is_ascii() => (marker(&mut o, 5, s.len()), o.extend_from_slice(s.as_bytes())).1,
            Value::Str(s) => {
                let u: Vec<u16> = s.encode_utf16().collect();
                marker(&mut o, 6, u.len());
                u.iter().for_each(|c| o.extend_from_slice(&c.to_be_bytes()));
            }
            Value::Date(_) => bail!("writing dates to a bplist is not supported"),
            Value::Array(a) => {
                marker(&mut o, 0xA, a.len());
                for x in a {
                    let i = emit(x, objs, rs)?;
                    o.extend_from_slice(&r(i));
                }
            }
            Value::Dict(d) => {
                marker(&mut o, 0xD, d.len());
                let mut ks = vec![];
                let mut vs = vec![];
                for (k, x) in d {
                    ks.push(emit(&Value::Str(k.clone()), objs, rs)?);
                    vs.push(emit(x, objs, rs)?);
                }
                ks.iter().chain(&vs).for_each(|i| o.extend_from_slice(&r(*i)));
            }
        }
        objs[idx] = o;
        Ok(idx)
    }
    let rs = if count(v) < 65536 { 2 } else { 4 };
    let mut objs = vec![];
    emit(v, &mut objs, rs)?;
    let mut out = b"bplist00".to_vec();
    let mut offs = vec![];
    for o in &objs {
        offs.push(out.len() as u32);
        out.extend_from_slice(o);
    }
    let tab = out.len() as u64;
    offs.iter().for_each(|o| out.extend_from_slice(&o.to_be_bytes()));
    out.extend_from_slice(&[0; 6]);
    out.extend_from_slice(&[4, rs as u8]);
    out.extend_from_slice(&(objs.len() as u64).to_be_bytes());
    out.extend_from_slice(&0u64.to_be_bytes());
    out.extend_from_slice(&tab.to_be_bytes());
    Ok(out)
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Serialise to an XML plist (tab indented, like plutil/PlistBuddy).
pub fn to_xml(v: &Value) -> String {
    fn w(v: &Value, d: usize, o: &mut String) {
        use base64::Engine;
        let t = "\t".repeat(d);
        match v {
            Value::Bool(b) => o.push_str(&format!("{t}<{b}/>\n")),
            Value::Int(i) => o.push_str(&format!("{t}<integer>{i}</integer>\n")),
            Value::Real(x) => o.push_str(&format!("{t}<real>{x}</real>\n")),
            Value::Str(s) => o.push_str(&format!("{t}<string>{}</string>\n", esc(s))),
            Value::Date(s) => o.push_str(&format!("{t}<date>{s}</date>\n")),
            Value::Data(b) => o.push_str(&format!("{t}<data>{}</data>\n", base64::engine::general_purpose::STANDARD.encode(b))),
            Value::Array(a) if a.is_empty() => o.push_str(&format!("{t}<array/>\n")),
            Value::Array(a) => {
                o.push_str(&format!("{t}<array>\n"));
                a.iter().for_each(|x| w(x, d + 1, o));
                o.push_str(&format!("{t}</array>\n"));
            }
            Value::Dict(m) if m.is_empty() => o.push_str(&format!("{t}<dict/>\n")),
            Value::Dict(m) => {
                o.push_str(&format!("{t}<dict>\n"));
                for (k, x) in m {
                    o.push_str(&format!("{t}\t<key>{}</key>\n", esc(k)));
                    w(x, d + 1, o);
                }
                o.push_str(&format!("{t}</dict>\n"));
            }
        }
    }
    let mut o = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n");
    w(v, 0, &mut o);
    o.push_str("</plist>\n");
    o
}

/// Read a plist file's bytes in either format; the bool says whether it was binary.
pub fn parse_any(b: &[u8]) -> Result<(Value, bool)> {
    if is_binary(b) {
        Ok((parse_binary(b)?, true))
    } else {
        Ok((crate::plist::parse(std::str::from_utf8(b)?)?, false))
    }
}

pub fn write_any(v: &Value, binary: bool) -> Result<Vec<u8>> {
    if binary {
        to_binary(v)
    } else {
        Ok(to_xml(v).into_bytes())
    }
}

/// Dict helpers (insertion ordered, replace in place).
pub fn dict_set(v: &mut Value, key: &str, val: Value) -> Result<()> {
    let Value::Dict(d) = v else { bail!("not a dict") };
    match d.iter_mut().find(|(k, _)| k == key) {
        Some(e) => e.1 = val,
        None => d.push((key.to_string(), val)),
    }
    Ok(())
}

pub fn dict_remove(v: &mut Value, key: &str) -> bool {
    match v {
        Value::Dict(d) => {
            let n = d.len();
            d.retain(|(k, _)| k != key);
            d.len() != n
        }
        _ => false,
    }
}

/// Order-independent form for comparing two plists semantically.
pub fn normalize(v: &Value) -> String {
    match v {
        Value::Dict(d) => {
            let mut e: Vec<_> = d.iter().map(|(k, x)| format!("{k:?}:{}", normalize(x))).collect();
            e.sort();
            format!("{{{}}}", e.join(","))
        }
        Value::Array(a) => format!("[{}]", a.iter().map(normalize).collect::<Vec<_>>().join(",")),
        o => format!("{o:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Value {
        Value::Dict(vec![
            ("a".into(), Value::Array(vec![Value::Str("x".into()), Value::Str("ünï".into()), Value::Int(-5), Value::Int(70000), Value::Int(1 << 40)])),
            ("b".into(), Value::Data(vec![7; 300])),
            ("c".into(), Value::Dict(vec![("t".into(), Value::Bool(true)), ("f".into(), Value::Bool(false)), ("r".into(), Value::Real(1.5))])),
            ("long".into(), Value::Str("y".repeat(40))),
        ])
    }

    #[test]
    fn bplist_roundtrip() {
        let v = sample();
        let b = to_binary(&v).unwrap();
        assert_eq!(normalize(&parse_binary(&b).unwrap()), normalize(&v));
    }

    #[test]
    fn xml_roundtrip() {
        let v = sample();
        assert_eq!(normalize(&crate::plist::parse(&to_xml(&v)).unwrap()), normalize(&v));
    }

    #[test]
    fn dict_edit() {
        let mut v = Value::Dict(vec![]);
        dict_set(&mut v, "k", Value::Int(1)).unwrap();
        dict_set(&mut v, "k", Value::Int(2)).unwrap();
        assert_eq!(normalize(&v), "{\"k\":Int(2)}");
        assert!(dict_remove(&mut v, "k") && !dict_remove(&mut v, "k"));
    }
}
