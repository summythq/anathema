use super::*;

fn bits(w: u32, hi: u32, lo: u32) -> u32 {
    (w >> lo) & ((1u32 << (hi - lo + 1)) - 1)
}

fn sext(v: u32, n: u32) -> i64 {
    let s = 64 - n;
    ((v as u64) << s) as i64 >> s
}

fn rsp(r: u32) -> u8 {
    if r == 31 {
        SP
    } else {
        r as u8
    }
}

pub fn vldst(w: u32) -> Insn {
    let size = bits(w, 31, 30);
    let opc = bits(w, 23, 22);
    let rt = bits(w, 4, 0) as u8;
    let rn = rsp(bits(w, 9, 5));
    if w & 0x3b000000 == 0x18000000 {
        let off = sext(bits(w, 23, 5), 19) << 2;
        return match size {
            0 => Insn::VLd { size: 2, rt, rn: 0, addr: Addr::Lit { off } },
            1 => Insn::VLd { size: 3, rt, rn: 0, addr: Addr::Lit { off } },
            2 => Insn::VLd { size: 4, rt, rn: 0, addr: Addr::Lit { off } },
            _ => Insn::Unsup("vldst-bad"),
        };
    }
    if w & 0x3a000000 == 0x28000000 {
        let ty = bits(w, 24, 23);
        let l = bits(w, 22, 22) != 0;
        let sz = match size {
            0 => 2u8,
            1 => 3,
            2 => 4,
            _ => return Insn::Unsup("vldst-bad"),
        };
        let off = sext(bits(w, 21, 15), 7) << sz;
        let rt2 = bits(w, 14, 10) as u8;
        let mode = match ty {
            0 | 2 => Mode::Offset,
            1 => Mode::Post,
            _ => Mode::Pre,
        };
        return if l {
            Insn::VLdp { sz, rt, rt2, rn, off, mode }
        } else {
            Insn::VStp { sz, rt, rt2, rn, off, mode }
        };
    }
    if w & 0x3a000000 == 0x38000000 {
        let lsz = if opc & 2 != 0 {
            if size != 0 {
                return Insn::Unsup("vldst-bad");
            }
            4u8
        } else {
            size as u8
        };
        let load = opc & 1 != 0;
        let mk = |addr: Addr| {
            if load {
                Insn::VLd { size: lsz, rt, rn, addr }
            } else {
                Insn::VSt { size: lsz, rt, rn, addr }
            }
        };
        if bits(w, 25, 24) == 1 {
            let off = (bits(w, 21, 10) as i64) << lsz;
            return mk(Addr::Imm { off, mode: Mode::Offset });
        }
        if bits(w, 21, 21) == 0 {
            let imm9 = sext(bits(w, 20, 12), 9);
            let mode = match bits(w, 11, 10) {
                0 | 2 => Mode::Offset,
                1 => Mode::Post,
                _ => Mode::Pre,
            };
            return mk(Addr::Imm { off: imm9, mode });
        }
        if bits(w, 11, 10) == 2 {
            let ext = match bits(w, 15, 13) {
                2 => Ext::Uxtw,
                3 => Ext::Uxtx,
                6 => Ext::Sxtw,
                7 => Ext::Sxtx,
                _ => return Insn::Unsup("vldst-bad"),
            };
            let amt = if bits(w, 12, 12) != 0 { lsz } else { 0 };
            return mk(Addr::Reg { rm: bits(w, 20, 16) as u8, ext, amt });
        }
    }
    Insn::Unsup("simd-ldst-other")
}

fn vfp_expand(imm8: u32, ftype: u32) -> u64 {
    let a = (imm8 >> 7) & 1;
    let b = (imm8 >> 6) & 1;
    let cdefgh = imm8 & 0x3f;
    if ftype == 3 {
        let e = if b == 1 { 0b011 } else { 0b100 };
        return ((a << 15) | (e << 12) | (cdefgh << 6)) as u64;
    }
    if ftype == 0 {
        let e = if b == 1 { 0x1f } else { 0x20 };
        ((a << 31) | (e << 25) | (cdefgh << 19)) as u64
    } else {
        let e: u64 = if b == 1 { 0x0ff } else { 0x100 };
        ((a as u64) << 63) | (e << 54) | ((cdefgh as u64) << 48)
    }
}

fn movi_imm(op: u32, cmode: u32, imm8: u32) -> Option<(u64, bool)> {
    let i = imm8 as u64;
    let rep32 = |v: u64| v | (v << 32);
    let (v, inv) = match cmode {
        0 | 2 | 4 | 6 => (rep32(i << (8 * (cmode >> 1))), op == 1),
        8 | 10 => {
            let v = i << (8 * ((cmode >> 1) & 1));
            (v | (v << 16) | (v << 32) | (v << 48), op == 1)
        }
        12 | 13 => {
            let v = if cmode == 12 { (i << 8) | 0xff } else { (i << 16) | 0xffff };
            (rep32(v), op == 1)
        }
        14 => {
            if op == 0 {
                (i * 0x0101_0101_0101_0101, false)
            } else {
                let mut v = 0u64;
                for k in 0..8 {
                    if (imm8 >> k) & 1 != 0 {
                        v |= 0xffu64 << (8 * k);
                    }
                }
                (v, false)
            }
        }
        _ => return None,
    };
    if matches!(cmode, 1 | 3 | 5 | 7 | 9 | 11) {
        return None;
    }
    Some((v, inv))
}

pub fn simd(w: u32) -> Insn {
    match direct(w) {
        Insn::Unsup(_) if interpreted(w) => Insn::VInterp { word: w },
        i => i,
    }
}

/// The encodings rt/aot_rt.c vsimd runs: Advanced SIMD and scalar forms without a direct lowering. Exactly the allocated
/// ones (tests/neon_sweep.py compares with LLVM's decoder), so that an unallocated word stays a reported trap. Not here:
/// BF16, SM3/SM4, FJCVTZS, FRINT32/64 on a scalar.
fn interpreted(w: u32) -> bool {
    let (q, u, scalar) = (bits(w, 30, 30), bits(w, 29, 29), bits(w, 28, 28) == 1);
    let (size, opc5, misc) = (bits(w, 23, 22), bits(w, 15, 11), bits(w, 16, 12));
    let (a, sz) = (size >> 1, size & 1);
    // .1D is reserved, a scalar D register is not
    let lanes_ok = |es: u32| es < 3 || q == 1 || scalar;
    let hs = size == 1 || size == 2;
    // scalar half precision: one, two and three sources
    if w & 0xff20_0000 == 0x1e20_0000 && size == 3 {
        let op = bits(w, 20, 15);
        return (bits(w, 14, 10) == 0b10000 && matches!(op, 1..=3 | 8..=12 | 14 | 15)) || (bits(w, 11, 10) == 2 && bits(w, 15, 12) <= 8);
    }
    if w & 0xff00_0000 == 0x1f00_0000 {
        return size == 3;
    }
    // SHA512H, SHA512H2, SHA512SU1, SHA512SU0
    if matches!(w & 0xffe0_fc00, 0xce60_8000 | 0xce60_8400 | 0xce60_8800) || w & 0xffff_fc00 == 0xcec0_8000 {
        return true;
    }
    // bit 31 clear, and a scalar form has bit 30 set
    if w >> 31 != 0 || (scalar && q == 0) {
        return false;
    }
    // by element
    if w & 0x0f00_0400 == 0x0f00_0000 {
        let op = bits(w, 15, 12);
        let l = bits(w, 21, 21);
        return match (op, u) {
            (1 | 5 | 9, 0) | (9, 1) => size == 0 || size == 2 || (size == 3 && l == 0 && lanes_ok(3)),
            // SQDMLAL, SQDMLSL, SQDMULL, SQDMULH, SQRDMULH; SQRDMLAH, SQRDMLSH
            (3 | 7 | 11 | 12 | 13, 0) | (13 | 15, 1) => hs,
            // FCMLA: a complex element is two lanes
            (1 | 3 | 5 | 7, 1) => !scalar && ((size == 1 && (bits(w, 11, 11) == 0 || q == 1)) || (size == 2 && l == 0 && q == 1)),
            // FMLAL, FMLSL and their upper halves
            (0 | 4, 0) | (8 | 12, 1) => !scalar && size == 2,
            // SUDOT, USDOT
            (15, 0) => !scalar && (size == 0 || size == 2),
            _ => false,
        };
    }
    // shift by immediate
    if w & 0x0f80_0400 == 0x0f00_0400 {
        let immh = bits(w, 22, 19);
        if immh == 0 {
            return false;
        }
        let es = 31 - immh.leading_zeros();
        return match (opc5, u) {
            // SRI, SLI
            (0x08 | 0x0a, 1) => if scalar { es == 3 } else { lanes_ok(es) },
            // SQSHRUN, SQRSHRUN, [SU]QSHRN, [SU]QRSHRN
            (0x10 | 0x11, 1) | (0x12 | 0x13, _) => es < 3,
            // SQSHLU, [SU]QSHL
            (0x0c, 1) | (0x0e, _) => lanes_ok(es),
            // [SU]CVTF, FCVTZ[SU]
            (0x1c | 0x1f, _) => es > 0 && lanes_ok(es),
            _ => false,
        };
    }
    // three same, half precision
    if w & 0x0f60_c400 == 0x0e40_0400 {
        return match (bits(w, 13, 11), u, a) {
            (3, 0, 0) | (4, 0, 0) | (7, 0, _) | (4 | 5, 1, _) | (2, 1, 1) => true,
            (0 | 6, _, _) | (1 | 2, 0, _) | (2 | 3 | 7, 1, 0) => !scalar,
            _ => false,
        };
    }
    // three same, extra
    if w & 0x0f20_8400 == 0x0e00_8400 {
        return match (bits(w, 14, 11), u) {
            (0 | 1, 1) => hs,
            (3, 0) | (5, 0) => !scalar && size == 2 && (opc5 & 15 == 3 || q == 1),
            (4, _) => !scalar && size == 2 && q == 1,
            (8..=12 | 14, 1) => !scalar && size > 0 && lanes_ok(size),
            _ => false,
        };
    }
    // three same
    if w & 0x0f20_0400 == 0x0e20_0400 {
        return match (opc5, u) {
            (0x01 | 0x05 | 0x09 | 0x0b, _) => lanes_ok(size),
            (0x0a, _) => if scalar { size == 3 } else { lanes_ok(size) },
            (0x13, 1) => !scalar && size == 0,
            (0x16, _) => hs,
            (0x1b, 0) if a == 0 => lanes_ok(2 + sz),
            (0x1d, 1) => lanes_ok(2 + sz),
            // FMAXNMP, FMINNMP, FMAXP, FMINP
            (0x18 | 0x1e, 1) => !scalar && lanes_ok(2 + sz),
            // FMLAL, FMLSL and their upper halves
            (0x1d, 0) | (0x19, 1) => !scalar && sz == 0,
            _ => false,
        };
    }
    // three different: SQDMLAL, SQDMLSL, SQDMULL
    if w & 0x0f20_0c00 == 0x0e20_0000 {
        return u == 0 && hs && matches!(bits(w, 15, 12), 9 | 11 | 13);
    }
    // across lanes; scalar pairwise
    if w & 0x0f3e_0c00 == 0x0e30_0800 {
        return match (misc, a) {
            (0x0c | 0x0f, _) | (0x0d, 0) if scalar => u == 1 || sz == 0,
            (0x0c | 0x0f, _) => sz == 0 && (u == 0 || q == 1),
            _ => false,
        };
    }
    // two registers, half precision
    if w & 0x0f7e_0c00 == 0x0e78_0800 {
        return match (misc, u, a) {
            (0x0c | 0x0d, _, 1) | (0x0e, 0, 1) | (0x1a | 0x1b, _, _) | (0x1c, _, 0) | (0x1d, _, _) => true,
            (0x1f, 0, 1) => scalar,
            (0x0f, _, 1) | (0x18, 0, _) | (0x18, 1, 0) | (0x19, _, _) | (0x1f, 1, 1) => !scalar,
            _ => false,
        };
    }
    // two registers
    if w & 0x0f3e_0c00 == 0x0e20_0800 {
        return match (misc, u, a) {
            (0x03 | 0x07, _, _) => lanes_ok(size),
            (0x05, 1, _) => !scalar && size == 1,
            (0x08 | 0x09 | 0x0b, _, _) | (0x0a, 0, _) => scalar && size == 3,
            (0x12, 1, _) | (0x14, _, _) => scalar && size < 3,
            (0x16, 1, 0) => sz == 1,
            (0x1a | 0x1b, _, _) | (0x1c, _, 0) => lanes_ok(2 + sz),
            (0x1c, _, 1) => !scalar && sz == 0,
            (0x1e | 0x1f, _, 0) => !scalar && lanes_ok(2 + sz),
            (0x1f, 0, 1) => scalar,
            _ => false,
        };
    }
    false
}

fn direct(w: u32) -> Insn {
    let rd = bits(w, 4, 0) as u8;
    let rn = bits(w, 9, 5) as u8;
    let rm = bits(w, 20, 16) as u8;
    if w & 0xffffcc00 == 0x4e284800 {
        return Insn::Crypto { op: (bits(w, 16, 12) - 4) as u8, rd, rn, rm: 0 };
    }
    if w & 0xffe08c00 == 0x5e000000 && bits(w, 14, 12) < 7 {
        return Insn::Crypto { op: 10 + bits(w, 14, 12) as u8, rd, rn, rm };
    }
    if w & 0xfffecc00 == 0x5e280800 && bits(w, 16, 12) < 3 {
        return Insn::Crypto { op: 20 + bits(w, 16, 12) as u8, rd, rn, rm: 0 };
    }
    if w & 0xbfe0fc00 == 0x0ee0e000 {
        return Insn::Crypto { op: 30 + bits(w, 30, 30) as u8, rd, rn, rm };
    }
    if w & 0xbfe0fc00 == 0x0e20e000 {
        return Insn::Crypto { op: 32 + bits(w, 30, 30) as u8, rd, rn, rm };
    }
    if w & 0xffc08000 == 0xce000000 {
        // EOR3 (bit 21 = 0) / BCAX (bit 21 = 1)
        return Insn::Sha3 { op: bits(w, 21, 21) as u8, rd, rn, rm, ra: bits(w, 14, 10) as u8 };
    }
    if w & 0xffe0fc00 == 0xce608c00 {
        return Insn::Sha3 { op: 2, rd, rn, rm, ra: 0 };
    }
    if w & 0xffe00000 == 0xce800000 {
        return Insn::Sha3 { op: 3, rd, rn, rm, ra: bits(w, 15, 10) as u8 };
    }
    if w & 0x9fe0fc00 == 0x0e809400 {
        return Insn::Dot { u: bits(w, 29, 29) != 0, q: bits(w, 30, 30) != 0, rd, rn, rm, idx: 255 };
    }
    if w & 0x9fc0f400 == 0x0f80e000 {
        let idx = (bits(w, 11, 11) << 1) | bits(w, 21, 21);
        return Insn::Dot { u: bits(w, 29, 29) != 0, q: bits(w, 30, 30) != 0, rd, rn, rm: bits(w, 20, 16) as u8, idx: idx as u8 };
    }
    if w & 0x7f200000 == 0x1e000000 {
        // fixed-point <-> fp conversions
        let ftype = bits(w, 23, 22);
        let sf = w >> 31 != 0;
        let scale = bits(w, 15, 10);
        if ftype == 2 {
            return Insn::Unsup("fp-fixed");
        }
        if !sf && scale < 32 {
            return Insn::Unsup("fp-fixed");
        }
        let fbits = (64 - scale) as u8;
        let ft = ftype as u8;
        return match (bits(w, 20, 19), bits(w, 18, 16)) {
            (0, 2) => Insn::CvtIF { sf, ftype: ft, rd, rn, signed: true, fbits },
            (0, 3) => Insn::CvtIF { sf, ftype: ft, rd, rn, signed: false, fbits },
            (3, 0) => Insn::CvtFI { sf, ftype: ft, rd, rn, signed: true, mode: 3, fbits },
            (3, 1) => Insn::CvtFI { sf, ftype: ft, rd, rn, signed: false, mode: 3, fbits },
            _ => Insn::Unsup("fp-fixed"),
        };
    }
    if w & 0x7f200000 == 0x1e200000 {
        let ftype = bits(w, 23, 22);
        let sf = w >> 31 != 0;
        if bits(w, 15, 10) == 0 {
            let rmode = bits(w, 20, 19);
            let opc = bits(w, 18, 16);
            if ftype == 3 && rmode == 0 && (opc == 6 || opc == 7) {
                // FMOV Wd/Xd, Hn and FMOV Hd, Wn/Xn: the low 16 bits
                return if opc == 6 { Insn::FmovToG { sf, ftype: 3, top: false, rd, rn } } else { Insn::FmovFromG { sf, ftype: 3, top: false, rd, rn } };
            }
            if ftype == 2 && !(rmode == 1 && (opc == 6 || opc == 7)) {
                return Insn::Unsup("fp-conv");
            }
            return match (rmode, opc) {
                // FJCVTZS
                (3, 6) if ftype == 1 && !sf => Insn::CvtFI { sf, ftype: 1, rd, rn, signed: true, mode: 5, fbits: 0 },
                (0, 2) => Insn::CvtIF { sf, ftype: ftype as u8, rd, rn, signed: true, fbits: 0 },
                (0, 3) => Insn::CvtIF { sf, ftype: ftype as u8, rd, rn, signed: false, fbits: 0 },
                // FCVT{N,P,M,Z}{S,U} (opc 0/1) and FCVTA{S,U} (rmode 0, opc 4/5).
                (0..=3, 0 | 1) => Insn::CvtFI { sf, ftype: ftype as u8, rd, rn, signed: opc == 0, mode: rmode as u8, fbits: 0 },
                (0, 4 | 5) => Insn::CvtFI { sf, ftype: ftype as u8, rd, rn, signed: opc == 4, mode: 4, fbits: 0 },
                // FMOV general<->FP only pairs W with S and X with D.
                (0, 6) if sf == (ftype == 1) => Insn::FmovToG { sf, ftype: ftype as u8, top: false, rd, rn },
                (0, 7) if sf == (ftype == 1) => Insn::FmovFromG { sf, ftype: ftype as u8, top: false, rd, rn },
                (1, 6) if ftype == 2 && sf => Insn::FmovToG { sf, ftype: 1, top: true, rd, rn },
                (1, 7) if ftype == 2 && sf => Insn::FmovFromG { sf, ftype: 1, top: true, rd, rn },
                _ => Insn::Unsup("fp-conv"),
            };
        }
        // Outside the int<->fp conversions, bit 31 is M and must be 0.
        if sf {
            return Insn::Unsup("fp-m");
        }
        if bits(w, 14, 10) == 0b10000 && bits(w, 20, 17) == 0b0001 && bits(w, 16, 15) != 2 && ftype != 2 {
            // FCVT between half (ftype 3 / opcode 7), single and double
            let to = match bits(w, 16, 15) {
                0 => 0u8,
                1 => 1,
                _ => 3,
            };
            let from = ftype as u8;
            if from != to && (from == 3 || to == 3) {
                return Insn::Fcvt { from, to, rd, rn };
            }
        }
        if ftype == 3 {
            // half precision: moves, compares and selects only
            if bits(w, 14, 10) == 0b10000 && bits(w, 20, 15) == 0 {
                return Insn::FmovR { ftype: 3, rd, rn };
            }
            if bits(w, 13, 10) == 0b1000 && bits(w, 15, 14) == 0 && matches!(bits(w, 4, 0), 0 | 8 | 16 | 24) {
                let opc2 = bits(w, 4, 0);
                return Insn::Fcmp { ftype: 3, rn, rm, zero: opc2 & 8 != 0, e: opc2 & 16 != 0 };
            }
            if bits(w, 12, 10) == 0b100 && bits(w, 9, 5) == 0 {
                return Insn::FmovI { ftype: 3, rd, imm: vfp_expand(bits(w, 20, 13), 3) };
            }
            if bits(w, 11, 10) == 1 {
                return Insn::Fccmp { ftype: 3, rn, rm, cond: bits(w, 15, 12) as u8, nzcv: bits(w, 3, 0) as u8, e: bits(w, 4, 4) != 0 };
            }
            if bits(w, 11, 10) == 3 {
                return Insn::Fcsel { ftype: 3, rd, rn, rm, cond: bits(w, 15, 12) as u8 };
            }
        }
        if ftype >= 2 {
            return Insn::Unsup("fp-half");
        }
        let ft = ftype as u8;
        if bits(w, 14, 10) == 0b10000 {
            let opcode = bits(w, 20, 15);
            return match opcode {
                0 => Insn::FmovR { ftype: ft, rd, rn },
                1 => Insn::Fp1 { ftype: ft, op: 1, rd, rn },
                2 => Insn::Fp1 { ftype: ft, op: 2, rd, rn },
                3 => Insn::Fp1 { ftype: ft, op: 3, rd, rn },
                // FRINTN/P/M/Z/A/X/I
                8..=12 | 14 | 15 => Insn::Fp1 { ftype: ft, op: opcode as u8, rd, rn },
                // Opcode names the destination: 4 = to single, 5 = to double.
                5 if ftype == 0 => Insn::Fcvt { from: 0, to: 1, rd, rn },
                4 if ftype == 1 => Insn::Fcvt { from: 1, to: 0, rd, rn },
                _ => Insn::Unsup("fp-1src"),
            };
        }
        if bits(w, 13, 10) == 0b1000 && bits(w, 15, 14) == 0 {
            let opc2 = bits(w, 4, 0);
            return match opc2 {
                0 | 8 | 16 | 24 => Insn::Fcmp { ftype: ft, rn, rm, zero: opc2 & 8 != 0, e: opc2 & 16 != 0 },
                _ => Insn::Unsup("fp-cmp"),
            };
        }
        if bits(w, 12, 10) == 0b100 {
            if bits(w, 9, 5) != 0 {
                return Insn::Unsup("fp-imm");
            }
            return Insn::FmovI { ftype: ft, rd, imm: vfp_expand(bits(w, 20, 13), ftype) };
        }
        return match bits(w, 11, 10) {
            1 => Insn::Fccmp { ftype: ft, rn, rm, cond: bits(w, 15, 12) as u8, nzcv: bits(w, 3, 0) as u8, e: bits(w, 4, 4) != 0 },
            2 => {
                let op = bits(w, 15, 12);
                match op {
                    0..=8 => Insn::Fp2 { ftype: ft, op: op as u8, rd, rn, rm },
                    _ => Insn::Unsup("fp-2src"),
                }
            }
            3 => Insn::Fcsel { ftype: ft, rd, rn, rm, cond: bits(w, 15, 12) as u8 },
            _ => Insn::Unsup("fp-other"),
        };
    }
    if w & 0x7f000000 == 0x1f000000 {
        let ftype = bits(w, 23, 22);
        if w >> 31 != 0 {
            return Insn::Unsup("fp-m");
        }
        if ftype >= 2 {
            return Insn::Unsup("fp-half");
        }
        let o = (bits(w, 21, 21) << 1) | bits(w, 15, 15);
        return Insn::Fp3 { ftype: ftype as u8, op: o as u8, rd, rn, rm, ra: bits(w, 14, 10) as u8 };
    }
    let q = bits(w, 30, 30) != 0;
    let u = bits(w, 29, 29);
    let size = bits(w, 23, 22);
    let sz = bits(w, 22, 22) as u8;
    let a = bits(w, 23, 23);
    let fp = |op: FOp, n: Option<u8>, rm: u8, idx: u8, what: &'static str| match n {
        Some(n) => Insn::VFp { op, sz, n, rd, rn, rm, idx },
        None => Insn::Unsup(what),
    };
    let ii = |op: IOp, rm: u8, what: &'static str| {
        if size == 3 && !q {
            Insn::Unsup(what)
        } else {
            Insn::VInt { op, size: size as u8, q, rd, rn, rm }
        }
    };
    if w & 0x9f200400 == 0x0e200400 {
        let opcode = bits(w, 15, 11);
        if opcode >= 0x18 {
            let op = match (opcode, u, a) {
                (0x18, 0, 0) => FOp::Maxnm,
                (0x18, 0, 1) => FOp::Minnm,
                (0x19, 0, 0) => FOp::Mla,
                (0x19, 0, 1) => FOp::Mls,
                (0x1a, 0, 0) => FOp::Add,
                (0x1a, 0, 1) => FOp::Sub,
                (0x1a, 1, 1) => FOp::Abd,
                (0x1b, 1, 0) => FOp::Mul,
                (0x1c, 0, 0) => FOp::Eq,
                (0x1c, 1, 0) => FOp::Ge,
                (0x1c, 1, 1) => FOp::Gt,
                (0x1e, 0, 0) => FOp::Max,
                (0x1e, 0, 1) => FOp::Min,
                (0x1f, 1, 0) => FOp::Div,
                (0x1f, 0, 0) => FOp::Recps,
                (0x1f, 0, 1) => FOp::Rsqrts,
                (0x1a, 1, 0) | (0x1d, 1, _) if flanes(sz, q).is_some() => return Insn::VInterp { word: w },
                _ => return Insn::Unsup("vec-3same"),
            };
            return fp(op, flanes(sz, q), rm, 255, "vec-3same");
        }
        return match (opcode, u) {
            (3, _) => {
                let op = (u << 2) | size;
                Insn::VLog { op: op as u8, q, rd, rn, rm }
            }
            (16, _) => {
                if q || size != 3 {
                    Insn::VArith { sub: u == 1, size: size as u8, q, rd, rn, rm }
                } else {
                    Insn::Unsup("vec-3same")
                }
            }
            (6, 0) => ii(IOp::Cmgt, rm, "vec-3same"),
            (6, _) => ii(IOp::Cmhi, rm, "vec-3same"),
            (7, 0) => ii(IOp::Cmge, rm, "vec-3same"),
            (7, _) => ii(IOp::Cmhs, rm, "vec-3same"),
            (8, 0) => ii(IOp::Sshl, rm, "vec-3same"),
            (8, _) => ii(IOp::Ushl, rm, "vec-3same"),
            (0x01, 0) => ii(IOp::Sqadd, rm, "vec-3same"),
            (0x01, _) => ii(IOp::Uqadd, rm, "vec-3same"),
            (0x05, 0) => ii(IOp::Sqsub, rm, "vec-3same"),
            (0x05, _) => ii(IOp::Uqsub, rm, "vec-3same"),
            (0x0e, 0) if size < 3 => ii(IOp::Sabd, rm, "vec-3same"),
            (0x0e, _) if size < 3 => ii(IOp::Uabd, rm, "vec-3same"),
            (0x0f, 0) if size < 3 => ii(IOp::Saba, rm, "vec-3same"),
            (0x0f, _) if size < 3 => ii(IOp::Uaba, rm, "vec-3same"),
            (0x0c, 0) if size < 3 => ii(IOp::Smax, rm, "vec-3same"),
            (0x0c, _) if size < 3 => ii(IOp::Umax, rm, "vec-3same"),
            (0x0d, 0) if size < 3 => ii(IOp::Smin, rm, "vec-3same"),
            (0x0d, _) if size < 3 => ii(IOp::Umin, rm, "vec-3same"),
            (0x17, 0) if size < 3 || q => Insn::VPairI { op: 0, size: size as u8, q, rd, rn, rm },
            (0x14, _) if size < 3 => Insn::VPairI { op: 1 + u as u8, size: size as u8, q, rd, rn, rm },
            (0x15, _) if size < 3 => Insn::VPairI { op: 3 + u as u8, size: size as u8, q, rd, rn, rm },
            (17, 0) => ii(IOp::Cmtst, rm, "vec-3same"),
            (18, _) | (19, 0) if size < 3 => {
                let op = match (opcode, u) {
                    (19, _) => IOp::Mul,
                    (_, 0) => IOp::Mla,
                    _ => IOp::Mls,
                };
                Insn::VInt { op, size: size as u8, q, rd, rn, rm }
            }
            (17, _) => ii(IOp::Cmeq, rm, "vec-3same"),
            // [SU]HADD / [SU]RHADD / [SU]HSUB
            (0x00 | 0x02 | 0x04, _) if size < 3 => Insn::VInterp { word: w },
            // [SU]QSHL, [SU]RSHL, [SU]QRSHL (register)
            (0x09 | 0x0a | 0x0b, _) if size < 3 || q => Insn::VInterp { word: w },
            // SQDMULH / SQRDMULH
            (0x16, _) if size == 1 || size == 2 => Insn::VInterp { word: w },
            _ => Insn::Unsup("vec-3same"),
        };
    }
    if w & 0xffe0fc00 == 0x5e000400 {
        // DUP (element) to scalar
        let imm5 = bits(w, 20, 16);
        if imm5 & 0xf == 0 {
            return Insn::Unsup("vec-copy");
        }
        let size = imm5.trailing_zeros() as u8;
        return Insn::DupS { size, idx: (imm5 >> (size + 1)) as u8, rd, rn };
    }
    if w & 0x9fe08400 == 0x0e000400 {
        let imm5 = bits(w, 20, 16);
        let imm4 = bits(w, 14, 11);
        if imm5 & 0xf == 0 {
            return Insn::Unsup("vec-copy");
        }
        let size = imm5.trailing_zeros() as u8;
        let idx = (imm5 >> (size + 1)) as u8;
        return match (u, imm4) {
            // 64-bit elements need Q=1 (.1D is reserved); INS (general) is Q=1 only.
            (0, 1) if size < 3 || q => Insn::VDupG { q, size, rd, rn },
            (0, 7) if (size == 3 && q) || (size < 3 && !q) => Insn::Umov { sf: size == 3, size, idx, rd, rn, signed: false },
            // SMOV: Wd from b/h (Q=0), Xd from b/h/s (Q=1)
            (0, 5) if size < 2 || (size == 2 && q) => Insn::Umov { sf: q, size, idx, rd, rn, signed: true },
            (0, 3) if q => Insn::InsG { size, idx, rd, rn },
            (0, 0) if size < 3 || q => Insn::VDupE { q, size, idx, rd, rn },
            (1, _) if q => Insn::InsE { size, di: idx, si: (imm4 >> size) as u8, rd, rn },
            _ => Insn::Unsup("vec-copy"),
        };
    }
    if w & 0x9ff80400 == 0x0f000400 {
        let op = bits(w, 29, 29);
        let cmode = bits(w, 15, 12);
        let imm8 = (bits(w, 18, 16) << 5) | bits(w, 9, 5);
        if bits(w, 11, 11) == 1 {
            // o2: only FMOV (vector, immediate) to .4h/.8h
            if cmode != 15 || op != 0 {
                return Insn::Unsup("vec-modimm");
            }
            return Insn::Movi { q, rd, imm: vfp_expand(imm8, 3).wrapping_mul(0x0001_0001_0001_0001) };
        }
        if cmode == 15 {
            // FMOV (vector, immediate): .2s/.4s (op=0) or .2d (op=1, Q=1)
            return match (op, q) {
                (0, _) => {
                    let v = vfp_expand(imm8, 0);
                    Insn::Movi { q, rd, imm: v | (v << 32) }
                }
                (_, true) => Insn::Movi { q, rd, imm: vfp_expand(imm8, 1) },
                _ => Insn::Unsup("vec-modimm"),
            };
        }
        if matches!(cmode, 1 | 3 | 5 | 7 | 9 | 11) {
            let i = imm8 as u64;
            let v = if cmode < 8 {
                let v = i << (8 * (cmode >> 1));
                v | (v << 32)
            } else {
                let v = i << (8 * ((cmode >> 1) & 1));
                v | (v << 16) | (v << 32) | (v << 48)
            };
            return Insn::VOrrI { q, bic: op == 1, rd, imm: v };
        }
        return match movi_imm(op, cmode, imm8) {
            Some((v, inv)) => {
                let v = if inv { !v } else { v };
                Insn::Movi { q, rd, imm: v }
            }
            None => Insn::Unsup("vec-modimm"),
        };
    }
    if w & 0x9ffe0c00 == 0x0ef80800 && matches!((bits(w, 16, 12), bits(w, 29, 29)), (0x0c, _) | (0x0d, _) | (0x0e, 0) | (0x0f, _)) {
        // FCMGT/FCMGE/FCMEQ/FCMLE/FCMLT (zero), half precision
        return Insn::VInterp { word: w };
    }
    if w & 0x9f3e0c00 == 0x0e200800 {
        let opcode = bits(w, 16, 12);
        let n = flanes(sz, q);
        let f = |op: FOp| fp(op, n, 0, 255, "vec-2reg");
        return match (opcode, u, a) {
            (0x00, 0, _) if size < 3 => Insn::VRev { cbytes: 8, size: size as u8, q, rd, rn },
            (0x00, 1, _) if size < 2 => Insn::VRev { cbytes: 4, size: size as u8, q, rd, rn },
            (0x01, 0, 0) if size == 0 => Insn::VRev { cbytes: 2, size: 0, q, rd, rn },
            (0x05, 1, _) if size == 0 => ii(IOp::Not, 0, "vec-2reg"),
            (0x05, 0, _) if size == 0 => ii(IOp::Cnt, 0, "vec-2reg"),
            (0x02 | 0x06, _, _) if size < 3 => Insn::AddLp { u: u == 1, acc: opcode == 0x06, size: size as u8, q, rd, rn },
            (0x0b, 0, _) => ii(IOp::Abs, 0, "vec-2reg"),
            (0x0b, 1, _) => ii(IOp::Neg, 0, "vec-2reg"),
            (0x18, 0, 0) => f(FOp::FrintN),
            (0x18, 0, 1) => f(FOp::FrintP),
            (0x18, 1, 0) => f(FOp::FrintA),
            (0x19, 0, 0) => f(FOp::FrintM),
            (0x19, 0, 1) => f(FOp::FrintZ),
            (0x19, 1, 0) => f(FOp::FrintX),
            (0x19, 1, 1) => f(FOp::FrintX),
            (0x08, 0, _) => ii(IOp::Gtz, 0, "vec-2reg"),
            (0x08, 1, _) => ii(IOp::Gez, 0, "vec-2reg"),
            (0x09, 0, _) => ii(IOp::Eqz, 0, "vec-2reg"),
            (0x09, 1, _) => ii(IOp::Lez, 0, "vec-2reg"),
            (0x0a, 0, _) => ii(IOp::Ltz, 0, "vec-2reg"),
            (0x12, 0, _) if size < 3 => Insn::Xtn { hi: q, size: size as u8, sh: 0, rnd: false, rd, rn },
            // CLS/CLZ, SHLL, SQXTN/UQXTN, SQXTUN, FCVTN/FCVTL to/from half
            (0x04, _, _) if size < 3 => Insn::VInterp { word: w },
            (0x13, 1, _) if size < 3 => Insn::VInterp { word: w },
            (0x14, _, _) if size < 3 => Insn::VInterp { word: w },
            (0x12, 1, _) if size < 3 => Insn::VInterp { word: w },
            (0x16 | 0x17, 0, 0) if sz == 0 => Insn::VInterp { word: w },
            (0x16, 0, 0) if sz == 1 => Insn::Fcvtn { hi: q, rd, rn },
            (0x17, 0, 0) if sz == 1 => Insn::Fcvtl { hi: q, rd, rn },
            (0x0c, 0, 1) => f(FOp::Gtz),
            (0x0c, 1, 1) => f(FOp::Gez),
            (0x0d, 0, 1) => f(FOp::Eqz),
            (0x0d, 1, 1) => f(FOp::Lez),
            (0x0e, 0, 1) => f(FOp::Ltz),
            (0x0f, 0, 1) => f(FOp::Abs),
            (0x0f, 1, 1) => f(FOp::Neg),
            (0x1f, 1, 1) => f(FOp::Sqrt),
            (0x1d, 0, 0) => f(FOp::Scvtf),
            (0x1d, 1, 0) => f(FOp::Ucvtf),
            (0x1b, 0, 1) => f(FOp::Cvtzs),
            (0x1b, 1, 1) => f(FOp::Cvtzu),
            (0x1d, 0, 1) => f(FOp::Recpe),
            (0x1d, 1, 1) => f(FOp::Rsqrte),
            _ => Insn::Unsup("vec-2reg"),
        };
    }
    if w & 0xdf200400 == 0x5e200400 {
        let opcode = bits(w, 15, 11);
        let op = match (opcode, u, a) {
            (0x1a, 1, 1) => FOp::Abd,
            (0x1c, 0, 0) => FOp::Eq,
            (0x1c, 1, 0) => FOp::Ge,
            (0x1c, 1, 1) => FOp::Gt,
            (0x1f, 0, 0) => FOp::Recps,
            (0x1f, 0, 1) => FOp::Rsqrts,
            _ => {
                // integer forms on D registers: one 64-bit lane, upper half cleared
                if size != 3 {
                    return Insn::Unsup("scalar-3same");
                }
                let op = match (opcode, u) {
                    (16, 0) => IOp::Add,
                    (16, _) => IOp::Sub,
                    (6, 0) => IOp::Cmgt,
                    (6, _) => IOp::Cmhi,
                    (7, 0) => IOp::Cmge,
                    (7, _) => IOp::Cmhs,
                    (8, 0) => IOp::Sshl,
                    (8, _) => IOp::Ushl,
                    (17, 0) => IOp::Cmtst,
                    (17, _) => IOp::Cmeq,
                    _ => return Insn::Unsup("scalar-3same"),
                };
                return Insn::VInt { op, size: 3, q: false, rd, rn, rm };
            }
        };
        return fp(op, Some(1), rm, 255, "scalar-3same");
    }
    if w & 0xdf3e0c00 == 0x5e200800 {
        let op = match (bits(w, 16, 12), u, a) {
            (0x0c, 0, 1) => FOp::Gtz,
            (0x0c, 1, 1) => FOp::Gez,
            (0x0d, 0, 1) => FOp::Eqz,
            (0x0d, 1, 1) => FOp::Lez,
            (0x0e, 0, 1) => FOp::Ltz,
            (0x1d, 0, 0) => FOp::Scvtf,
            (0x1d, 1, 0) => FOp::Ucvtf,
            (0x1b, 0, 1) => FOp::Cvtzs,
            (0x1b, 1, 1) => FOp::Cvtzu,
            (0x1d, 0, 1) => FOp::Recpe,
            (0x1d, 1, 1) => FOp::Rsqrte,
            _ => return Insn::Unsup("scalar-2reg"),
        };
        return fp(op, Some(1), 0, 255, "scalar-2reg");
    }
    if w & 0xdf3e0c00 == 0x5e300800 {
        // scalar pairwise
        let op = match (bits(w, 16, 12), u, a) {
            (0x0c, 1, _) => 1 + a as u8,
            (0x0d, 1, 0) => 0,
            (0x0f, 1, _) => 3 + a as u8,
            (0x1b, 0, _) if size == 3 => return Insn::AddpD { rd, rn },
            _ => return Insn::Unsup("scalar-pair"),
        };
        return Insn::FPair { op, sz, rd, rn };
    }
    if w & 0xdfc00400 == 0x5f400400 {
        // scalar shifts by immediate on D (immh = 1xxx): one 64-bit lane
        let immhb = bits(w, 22, 16);
        let (left, right) = (immhb - 64, 128 - immhb);
        return match (bits(w, 15, 11), u) {
            (0x0a, 0) => Insn::VShl { size: 3, q: false, imm: left as u8, rd, rn },
            (op @ (0x00 | 0x02 | 0x04 | 0x06), _) => Insn::VShr { signed: u == 0, rnd: op & 4 != 0, acc: op & 2 != 0, size: 3, q: false, sh: right as u8, rd, rn },
            _ => Insn::Unsup("scalar-shift-imm"),
        };
    }
    if w & 0x9f000400 == 0x0f000400 {
        // shifts by immediate: SHL, right shifts, narrowing and widening
        let immh = bits(w, 22, 19);
        if immh == 0 || a == 1 {
            return Insn::Unsup("vec-shift-imm");
        }
        let size = 31 - immh.leading_zeros();
        let immhb = bits(w, 22, 16);
        let left = immhb - (8 << size);
        let right = (16 << size) - immhb;
        let wide_ok = size < 3 || q;
        return match (bits(w, 15, 11), u) {
            (0x0a, 0) if wide_ok => Insn::VShl { size: size as u8, q, imm: left as u8, rd, rn },
            (op @ (0x00 | 0x02 | 0x04 | 0x06), _) if wide_ok => Insn::VShr {
                signed: u == 0,
                rnd: op & 4 != 0,
                acc: op & 2 != 0,
                size: size as u8,
                q,
                sh: right as u8,
                rd,
                rn,
            },
            (0x10 | 0x11, 0) if size < 3 => Insn::Xtn { hi: q, size: size as u8, sh: right as u8, rnd: bits(w, 15, 11) == 0x11, rd, rn },
            (0x14, _) if size < 3 => Insn::Shll { signed: u == 0, hi: q, size: size as u8, sh: left as u8, rd, rn },
            // SQSHL / UQSHL / SQSHLU (immediate)
            (0x0e, _) | (0x0c, 1) if wide_ok => Insn::VInterp { word: w },
            // [SU]CVTF / FCVTZ[SU] (vector, fixed-point), single and double
            (0x1c | 0x1f, _) if size == 2 || (size == 3 && q) => Insn::VInterp { word: w },
            _ => Insn::Unsup("vec-shift-imm"),
        };
    }
    if w & 0x9f000400 == 0x0f000000 || w & 0xdf000400 == 0x5f000000 {
        // FMUL/FMLA/FMLS by element (double and single only)
        let scalar = w & 0x9f000000 == 0x1f000000;
        if !scalar && matches!(bits(w, 15, 12), 2 | 6 | 10) && (size == 1 || size == 2) {
            // SMULL/UMULL, SMLAL/UMLAL, SMLSL/UMLSL (+2) by element
            let (h, l, m) = (bits(w, 11, 11), bits(w, 21, 21), bits(w, 20, 20));
            let (idx, rm) = if size == 1 { ((h << 2) | (l << 1) | m, bits(w, 19, 16)) } else { ((h << 1) | l, bits(w, 20, 16)) };
            let op = match bits(w, 15, 12) {
                2 => 8u8,
                6 => 10,
                _ => 12,
            };
            return Insn::VLong { op, u: u == 1, hi: q, size: size as u8, rd, rn, rm: rm as u8, idx: idx as u8 };
        }
        if !scalar && matches!((bits(w, 15, 12), u), (8, 0) | (0, 1) | (4, 1)) && (size == 1 || size == 2) {
            let (h, l, m) = (bits(w, 11, 11), bits(w, 21, 21), bits(w, 20, 20));
            let (idx, rm) = if size == 1 { ((h << 2) | (l << 1) | m, bits(w, 19, 16)) } else { ((h << 1) | l, bits(w, 20, 16)) };
            let op = match bits(w, 15, 12) {
                8 => IOp::Mul,
                0 => IOp::Mla,
                _ => IOp::Mls,
            };
            return Insn::VMulE { op, size: size as u8, q, rd, rn, rm: rm as u8, idx: idx as u8 };
        }
        let op = match (bits(w, 15, 12), u, a) {
            (1, 0, 1) => FOp::Mla,
            (5, 0, 1) => FOp::Mls,
            (9, 0, 1) => FOp::Mul,
            _ => return Insn::Unsup("vec-elem"),
        };
        let (h, l) = (bits(w, 11, 11), bits(w, 21, 21));
        let (idx, ok) = if sz == 1 { (h, l == 0) } else { ((h << 1) | l, true) };
        let n = if scalar { Some(1) } else { flanes(sz, q) };
        if !ok {
            return Insn::Unsup("vec-elem");
        }
        return fp(op, n, rm, idx as u8, "vec-elem");
    }
    if w & 0xbf208c00 == 0x0e000800 {
        let opcode = bits(w, 14, 12);
        if matches!(opcode, 1 | 2 | 3 | 5 | 6 | 7) && (size < 3 || q) {
            return Insn::VPerm { op: opcode as u8, size: size as u8, q, rd, rn, rm };
        }
        return Insn::Unsup("vec-perm");
    }
    if w & 0xbfe08c00 == 0x0e00_0000 {
        return Insn::Tbl { q, len: bits(w, 14, 13) as u8 + 1, tbx: bits(w, 12, 12) != 0, rd, rn, rm };
    }
    if w & 0xbfe08400 == 0x2e000000 {
        let imm = bits(w, 14, 11);
        if q || imm < 8 {
            return Insn::VExt { q, imm: imm as u8, rd, rn, rm };
        }
        return Insn::Unsup("vec-ext");
    }
    if w & 0x9f3e0c00 == 0x0e300800 {
        let op = match (bits(w, 16, 12), u) {
            (0x0a, 0) => 2,
            (0x0a, 1) => 0,
            (0x1a, 0) => 3,
            (0x1a, 1) => 1,
            (0x1b, 0) => 4,
            (0x03, 0) => 5,
            (0x03, 1) => 6,
            _ => return Insn::Unsup("vec-across"),
        };
        if size == 3 || (size == 2 && !q) {
            return Insn::Unsup("vec-across");
        }
        return Insn::Across { op, size: size as u8, q, rd, rn };
    }
    if w & 0x9f200c00 == 0x0e200000 {
        // three registers, different widths
        let opcode = bits(w, 15, 12);
        if size == 3 || !matches!(opcode, 0..=8 | 10 | 12) {
            return Insn::Unsup("vec-3diff");
        }
        return Insn::VLong { op: opcode as u8, u: u == 1, hi: q, size: size as u8, rd, rn, rm, idx: 255 };
    }
    if w & 0xff000000 == 0x4e000000 && bits(w, 28, 24) == 0xe {
        return Insn::Unsup("crypto");
    }
    Insn::Unsup("simd-other")
}

/// Lane count of a FP vector arrangement: .2d needs Q, .4s/.2s by Q.
fn flanes(sz: u8, q: bool) -> Option<u8> {
    match (sz, q) {
        (1, true) => Some(2),
        (1, false) => None,
        (_, true) => Some(4),
        (_, false) => Some(2),
    }
}

/// LD1-LD4/ST1-ST4 (single structure) to or from one lane of each register, with optional post-index.
pub fn vldst_lane(w: u32) -> Insn {
    let q = bits(w, 30, 30);
    let load = bits(w, 22, 22) != 0;
    let post = bits(w, 23, 23) != 0;
    let rm = bits(w, 20, 16);
    let opcode = bits(w, 15, 13);
    let s = bits(w, 12, 12);
    let size = bits(w, 11, 10);
    let rt = bits(w, 4, 0) as u8;
    let rn = rsp(bits(w, 9, 5));
    if !post && rm != 0 {
        return Insn::Unsup("simd-ldst-struct");
    }
    let wb = if post { Some(rm as u8) } else { None };
    if load && s == 0 && (opcode == 6 || opcode == 7) {
        let selem = (((opcode & 1) << 1) | bits(w, 21, 21)) + 1;
        return Insn::LdRep { selem: selem as u8, size: size as u8, q: q != 0, rt, rn, wb };
    }
    let selem = (((opcode & 1) << 1) | bits(w, 21, 21)) + 1;
    let (sz, idx) = match opcode & 6 {
        0 => (0u8, (q << 3) | (s << 2) | size),
        2 if size & 1 == 0 => (1, (q << 2) | (s << 1) | (size >> 1)),
        4 if size == 0 => (2, (q << 1) | s),
        4 if size == 1 && s == 0 => (3, q),
        _ => return Insn::Unsup("simd-ldst-struct"),
    };
    let wb = if post { Some(rm as u8) } else { None };
    Insn::LdLane { store: !load, selem: selem as u8, size: sz, idx: idx as u8, rt, rn, wb }
}

/// LD1-LD4 / ST1-ST4 (multiple structures), no offset or post-index.
pub fn vldst_multi(w: u32) -> Insn {
    let q = bits(w, 30, 30) != 0;
    let load = bits(w, 22, 22) != 0;
    let post = bits(w, 23, 23) != 0;
    let rm = bits(w, 20, 16);
    let size = bits(w, 11, 10) as u8;
    let rt = bits(w, 4, 0) as u8;
    let rn = rsp(bits(w, 9, 5));
    if bits(w, 21, 21) != 0 || (!post && rm != 0) {
        return Insn::Unsup("simd-ldst-struct");
    }
    let (selem, rpt) = match bits(w, 15, 12) {
        0 => (4, 1),
        2 => (1, 4),
        4 => (3, 1),
        6 => (1, 3),
        7 => (1, 1),
        8 => (2, 1),
        10 => (1, 2),
        _ => return Insn::Unsup("simd-ldst-struct"),
    };
    if size == 3 && !q && selem > 1 {
        return Insn::Unsup("simd-ldst-struct");
    }
    let wb = if post { Some(rm as u8) } else { None };
    Insn::LdMul { store: !load, selem, rpt, size, q, rt, rn, wb }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpreted_forms() {
        for w in [
            0x4f7fc841u32, // sqdmulh v1.8h, v2.8h, v15.h[7]
            0x5fbfd841,    // sqrdmulh s1, s2, v31.s[3]
            0x4fa3b041,    // sqdmull2 v1.2d, v2.4s, v3.s[1]
            0x4f3f1841,    // fmla v1.8h, v2.8h, v15.h[7]
        ] {
            assert_eq!(simd(w), Insn::VInterp { word: w }, "{w:#x}");
        }
        // what has a direct lowering keeps it
        assert!(matches!(simd(0x4fc39841), Insn::VFp { op: FOp::Mul, sz: 1, idx: 1, .. })); // fmul v1.2d, v2.2d, v3.d[1]
        // half precision .4h, not the single precision .2s next to it
        assert_eq!(simd(0x0f03fe01), Insn::Movi { q: false, rd: 1, imm: 0x3c00_3c00_3c00_3c00 }); // fmov v1.4h, #1.0
    }

    #[test]
    fn unallocated_words_stay_reported() {
        for w in [
            0x4f3fc841u32, // sqdmulh by element, size 0
            0x4fffc841,    // the same, size 3
            0x2f7fc841,    // U = 1 there
            0x4fe39841,    // fmul by element, .2d with L set
            0x0f887441,    // shift by immediate with bit 23 set
        ] {
            assert!(matches!(simd(w), Insn::Unsup(_)), "{w:#x}: {:?}", simd(w));
        }
    }
}
