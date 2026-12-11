//! Plist plumbing: parse either format, edit the top-level dict keeping key order, write back in the same format.

use anyhow::{Context, Result};
use plist::{Dictionary, Value};
use std::io::Cursor;

pub fn is_binary(bytes: &[u8]) -> bool {
    bytes.starts_with(b"bplist00")
}

/// Parse a plist; the flag says whether it was binary.
pub fn load(bytes: &[u8]) -> Result<(Value, bool)> {
    let v = Value::from_reader(Cursor::new(bytes)).context("not a plist")?;
    Ok((v, is_binary(bytes)))
}

pub fn dump(v: &Value, binary: bool) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    if binary {
        v.to_writer_binary(&mut out)?;
    } else {
        v.to_writer_xml(&mut out)?;
    }
    Ok(out)
}

pub fn empty_dict() -> Value {
    Value::Dictionary(Dictionary::new())
}

pub fn dict_mut(v: &mut Value) -> Option<&mut Dictionary> {
    v.as_dictionary_mut()
}

/// Remove a key without disturbing the order of the others. True if it was there.
pub fn remove_key(d: &mut Dictionary, key: &str) -> bool {
    let mut found = false;
    d.retain(|k, _| {
        if k == key {
            found = true;
            false
        } else {
            true
        }
    });
    found
}

pub fn strings(items: &[&str]) -> Value {
    Value::Array(items.iter().map(|s| Value::String((*s).to_string())).collect())
}

/// The array at `key`, created (empty) when missing or not an array.
pub fn array_mut<'a>(d: &'a mut Dictionary, key: &str) -> &'a mut Vec<Value> {
    if !matches!(d.get(key), Some(Value::Array(_))) {
        d.insert(key.to_string(), Value::Array(Vec::new()));
    }
    match d.get_mut(key) {
        Some(Value::Array(a)) => a,
        _ => unreachable!(),
    }
}

pub fn array_has(d: &Dictionary, key: &str, s: &str) -> bool {
    match d.get(key) {
        Some(Value::Array(a)) => a.iter().any(|v| v.as_string() == Some(s)),
        _ => false,
    }
}

pub fn first_string(d: &Dictionary, key: &str) -> Option<String> {
    match d.get(key) {
        Some(Value::Array(a)) => match a.first() {
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Integer(i)) => Some(i.to_string()),
            _ => None,
        },
        _ => None,
    }
}

pub fn b64_decode(s: &str) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            c if c.is_ascii_whitespace() => continue,
            _ => anyhow::bail!("bad base64 byte {c:#x}"),
        };
        acc = (acc << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Ok(out)
}
