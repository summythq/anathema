use anyhow::{anyhow, bail, Result};

pub fn lzfse_stream(data: &[u8], expected: usize) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(expected);
    lzfse_rust::decode_bytes(data, &mut out).map_err(|e| anyhow!("lzfse: {e:?}"))?;
    Ok(out)
}

#[derive(Copy, Clone, PartialEq)]
enum Vop {
    SmlL,
    LrgL,
    SmlM,
    LrgM,
    PreD,
    SmlD,
    MedD,
    LrgD,
    Eos,
    Udef,
    Nop,
}

const VOP: [Vop; 256] = {
    use Vop::*;
    [
        SmlD, SmlD, SmlD, SmlD, SmlD, SmlD, Eos, LrgD, SmlD, SmlD, SmlD, SmlD, SmlD, SmlD, Nop, LrgD,
        SmlD, SmlD, SmlD, SmlD, SmlD, SmlD, Nop, LrgD, SmlD, SmlD, SmlD, SmlD, SmlD, SmlD, Udef, LrgD,
        SmlD, SmlD, SmlD, SmlD, SmlD, SmlD, Udef, LrgD, SmlD, SmlD, SmlD, SmlD, SmlD, SmlD, Udef, LrgD,
        SmlD, SmlD, SmlD, SmlD, SmlD, SmlD, Udef, LrgD, SmlD, SmlD, SmlD, SmlD, SmlD, SmlD, Udef, LrgD,
        SmlD, SmlD, SmlD, SmlD, SmlD, SmlD, PreD, LrgD, SmlD, SmlD, SmlD, SmlD, SmlD, SmlD, PreD, LrgD,
        SmlD, SmlD, SmlD, SmlD, SmlD, SmlD, PreD, LrgD, SmlD, SmlD, SmlD, SmlD, SmlD, SmlD, PreD, LrgD,
        SmlD, SmlD, SmlD, SmlD, SmlD, SmlD, PreD, LrgD, SmlD, SmlD, SmlD, SmlD, SmlD, SmlD, PreD, LrgD,
        Udef, Udef, Udef, Udef, Udef, Udef, Udef, Udef, Udef, Udef, Udef, Udef, Udef, Udef, Udef, Udef,
        SmlD, SmlD, SmlD, SmlD, SmlD, SmlD, PreD, LrgD, SmlD, SmlD, SmlD, SmlD, SmlD, SmlD, PreD, LrgD,
        SmlD, SmlD, SmlD, SmlD, SmlD, SmlD, PreD, LrgD, SmlD, SmlD, SmlD, SmlD, SmlD, SmlD, PreD, LrgD,
        MedD, MedD, MedD, MedD, MedD, MedD, MedD, MedD, MedD, MedD, MedD, MedD, MedD, MedD, MedD, MedD,
        MedD, MedD, MedD, MedD, MedD, MedD, MedD, MedD, MedD, MedD, MedD, MedD, MedD, MedD, MedD, MedD,
        SmlD, SmlD, SmlD, SmlD, SmlD, SmlD, PreD, LrgD, SmlD, SmlD, SmlD, SmlD, SmlD, SmlD, PreD, LrgD,
        Udef, Udef, Udef, Udef, Udef, Udef, Udef, Udef, Udef, Udef, Udef, Udef, Udef, Udef, Udef, Udef,
        LrgL, SmlL, SmlL, SmlL, SmlL, SmlL, SmlL, SmlL, SmlL, SmlL, SmlL, SmlL, SmlL, SmlL, SmlL, SmlL,
        LrgM, SmlM, SmlM, SmlM, SmlM, SmlM, SmlM, SmlM, SmlM, SmlM, SmlM, SmlM, SmlM, SmlM, SmlM, SmlM,
    ]
};

fn vn_byte(d: &[u8], i: usize) -> Result<usize> {
    d.get(i).map(|&b| b as usize).ok_or_else(|| anyhow!("lzvn: opcode truncated at {i}"))
}

fn vn_literals(out: &mut Vec<u8>, d: &[u8], start: usize, n: usize) -> Result<()> {
    let end = start.checked_add(n).ok_or_else(|| anyhow!("lzvn: literal length overflow"))?;
    let s = d.get(start..end).ok_or_else(|| anyhow!("lzvn: literal run past end of stream"))?;
    out.extend_from_slice(s);
    Ok(())
}

fn vn_match(out: &mut Vec<u8>, dist: usize, n: usize) -> Result<()> {
    if dist == 0 || dist > out.len() {
        bail!("lzvn: bad match distance {dist} with {} bytes out", out.len());
    }
    let mut sp = out.len() - dist;
    for _ in 0..n {
        let b = out[sp];
        out.push(b);
        sp += 1;
    }
    Ok(())
}

pub fn lzvn_raw(data: &[u8], raw: usize) -> Result<Vec<u8>> {
    let mut out: Vec<u8> = Vec::with_capacity(raw);
    let mut p = 0usize;
    let mut dist = 0usize;
    while out.len() < raw {
        let b0 = vn_byte(data, p)?;
        match VOP[b0] {
            Vop::SmlL => {
                let ll = b0 & 0x0f;
                vn_literals(&mut out, data, p + 1, ll)?;
                p += 1 + ll;
            }
            Vop::LrgL => {
                let ll = vn_byte(data, p + 1)? + 0x10;
                vn_literals(&mut out, data, p + 2, ll)?;
                p += 2 + ll;
            }
            Vop::SmlM => {
                vn_match(&mut out, dist, b0 & 0x0f)?;
                p += 1;
            }
            Vop::LrgM => {
                let ml = vn_byte(data, p + 1)? + 0x10;
                vn_match(&mut out, dist, ml)?;
                p += 2;
            }
            Vop::PreD => {
                let ll = (b0 >> 6) & 0x03;
                let ml = ((b0 >> 3) & 0x07) + 3;
                vn_literals(&mut out, data, p + 1, ll)?;
                vn_match(&mut out, dist, ml)?;
                p += 1 + ll;
            }
            Vop::SmlD => {
                let b1 = vn_byte(data, p + 1)?;
                let ll = (b0 >> 6) & 0x03;
                let ml = ((b0 >> 3) & 0x07) + 3;
                dist = ((b0 & 0x07) << 8) | b1;
                vn_literals(&mut out, data, p + 2, ll)?;
                vn_match(&mut out, dist, ml)?;
                p += 2 + ll;
            }
            Vop::MedD => {
                let b1 = vn_byte(data, p + 1)?;
                let b2 = vn_byte(data, p + 2)?;
                let ll = (b0 >> 3) & 0x03;
                let ml = (((b0 & 0x07) << 2) | (b1 & 0x03)) + 3;
                dist = (b1 >> 2) | (b2 << 6);
                vn_literals(&mut out, data, p + 3, ll)?;
                vn_match(&mut out, dist, ml)?;
                p += 3 + ll;
            }
            Vop::LrgD => {
                let b1 = vn_byte(data, p + 1)?;
                let b2 = vn_byte(data, p + 2)?;
                let ll = (b0 >> 6) & 0x03;
                let ml = ((b0 >> 3) & 0x07) + 3;
                dist = b1 | (b2 << 8);
                vn_literals(&mut out, data, p + 3, ll)?;
                vn_match(&mut out, dist, ml)?;
                p += 3 + ll;
            }
            Vop::Nop => {
                p += 1;
            }
            Vop::Eos => break,
            Vop::Udef => bail!("lzvn: undefined opcode {b0:#04x} at {p}"),
        }
    }
    if out.len() != raw {
        bail!("lzvn: produced {} bytes, expected {raw}", out.len());
    }
    Ok(out)
}

pub fn has_bvx_magic(data: &[u8]) -> bool {
    data.len() >= 4 && matches!(&data[..4], b"bvx2" | b"bvx1" | b"bvxn" | b"bvx-")
}

pub fn lzvn_or_lzfse(data: &[u8], raw: usize) -> Result<Vec<u8>> {
    let out = if has_bvx_magic(data) { lzfse_stream(data, raw)? } else { lzvn_raw(data, raw)? };
    if out.len() != raw {
        bail!("decompressed to {} bytes, expected {raw}", out.len());
    }
    Ok(out)
}

fn u24(b: &[u8], o: usize) -> usize {
    b[o] as usize | (b[o + 1] as usize) << 8 | (b[o + 2] as usize) << 16
}

struct Nibbles<'a> {
    d: &'a [u8],
    pos: usize,
    high: bool,
}

impl Nibbles<'_> {
    fn next(&mut self, end: usize) -> Result<u8> {
        if self.pos >= end {
            bail!("lzbitmap nibble stream overrun");
        }
        let v = if self.high { self.d[self.pos] >> 4 } else { self.d[self.pos] & 15 };
        if self.high {
            self.pos += 1;
        }
        self.high = !self.high;
        Ok(v)
    }
    fn rewind(&mut self) {
        if self.high {
            self.high = false;
        } else {
            self.high = true;
            self.pos -= 1;
        }
    }
}

pub fn lzbitmap(data: &[u8], expected: usize) -> Result<Vec<u8>> {
    if data.len() < 4 || &data[..4] != b"ZBM\x09" {
        bail!("missing lzbitmap magic");
    }
    let mut out: Vec<u8> = Vec::with_capacity(expected);
    let mut p = 4;
    loop {
        if p + 6 > data.len() {
            bail!("truncated lzbitmap chunk header");
        }
        let len = u24(data, p);
        let dlen = u24(data, p + 3);
        if len < 6 || p + len > data.len() || dlen > 0x8000 {
            bail!("bad lzbitmap chunk");
        }
        if dlen == 0 {
            break;
        }
        let chunk = &data[p..p + len];
        if len == dlen + 6 {
            out.extend_from_slice(&chunk[6..]);
        } else {
            lzbitmap_chunk(chunk, dlen, &mut out)?;
        }
        p += len;
    }
    Ok(out)
}

fn lzbitmap_chunk(c: &[u8], dlen: usize, out: &mut Vec<u8>) -> Result<()> {
    let len = c.len();
    if len < 15 + 17 {
        bail!("short lzbitmap chunk");
    }
    let off1 = u24(c, 6);
    let off2 = u24(c, 9);
    let off3 = u24(c, 12);
    if off1 >= len || off2 >= len || off3 >= len {
        bail!("lzbitmap metadata offset out of range");
    }
    let mut data = 15usize;
    let mut m1 = off1;
    let mut m2 = off2;
    let mut m3 = Nibbles { d: c, pos: off3, high: false };
    let mut maps = [(0u8, 0u8); 12];
    let bits_at = len - 17;
    let mut bit = 0usize;
    let rd = |bit: &mut usize| -> Result<u8> {
        let byte = bits_at + *bit / 8;
        if byte >= len {
            bail!("lzbitmap bitmap table overrun");
        }
        let v = (c[byte] >> (*bit % 8)) & 1;
        *bit += 1;
        Ok(v)
    };
    for m in maps.iter_mut() {
        let mut bm = 0u8;
        for i in 0..8 {
            bm |= rd(&mut bit)? << i;
        }
        let mut pb = 0u8;
        for i in 0..2 {
            pb |= rd(&mut bit)? << i;
        }
        if pb > 2 {
            bail!("bad lzbitmap period byte count");
        }
        *m = (bm, pb);
    }
    let mut period = 8usize;
    let mut written = 0usize;
    let apply = |out: &mut Vec<u8>, written: &mut usize, period: &mut usize, data: &mut usize, m1: &mut usize, bm: u8, pb: u8| -> Result<()> {
        if pb > 0 {
            *period = 0;
            for i in 0..pb as usize {
                if *m1 >= len {
                    bail!("lzbitmap period overrun");
                }
                *period |= (c[*m1] as usize) << (i * 8);
                *m1 += 1;
            }
        }
        if *period == 0 {
            bail!("zero lzbitmap period");
        }
        for i in 0..8 {
            if *written == dlen {
                break;
            }
            if bm & (1 << i) != 0 {
                if *data >= len {
                    bail!("lzbitmap literal overrun");
                }
                out.push(c[*data]);
                *data += 1;
            } else {
                if out.len() < *period {
                    bail!("lzbitmap backreference before start");
                }
                let b = out[out.len() - *period];
                out.push(b);
            }
            *written += 1;
        }
        Ok(())
    };
    while written < dlen {
        let num = m3.next(len)?;
        let mut repeat = 1usize;
        if dlen - written > 8 {
            let n = m3.next(len)?;
            if n != 0xf {
                m3.rewind();
            } else {
                let mut total = 4usize;
                let mut n = 0xfu8;
                while n == 0xf {
                    n = m3.next(len)?;
                    total += n as usize;
                }
                repeat = total;
            }
        }
        for _ in 0..repeat {
            if num == 0xf {
                bail!("bad lzbitmap bitmap number");
            }
            if num > 2 {
                let (bm, pb) = maps[(num - 3) as usize];
                apply(out, &mut written, &mut period, &mut data, &mut m1, bm, pb)?;
            } else {
                if m2 >= len {
                    bail!("lzbitmap bitmap stream overrun");
                }
                let bm = c[m2];
                m2 += 1;
                apply(out, &mut written, &mut period, &mut data, &mut m1, bm, num)?;
            }
        }
    }
    Ok(())
}

pub fn block(data: &[u8], raw: usize) -> Result<Vec<u8>> {
    if data.len() >= 4 && &data[..4] == b"ZBM	" {
        let out = lzbitmap(data, raw)?;
        if out.len() != raw {
            bail!("lzbitmap produced {} bytes, expected {raw}", out.len());
        }
        return Ok(out);
    }
    if data.len() == raw {
        return Ok(data.to_vec());
    }
    if data.len() == raw + 1 && data[0] == 0xff {
        return Ok(data[1..].to_vec());
    }
    lzvn_or_lzfse(data, raw).map_err(|e| anyhow!("{e}; chunk len {} want {raw} head {:02x?}", data.len(), &data[..data.len().min(8)]))
}
