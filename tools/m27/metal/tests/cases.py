# SPDX-License-Identifier: MIT
# cases.py: the T1 test cases. Each case names an MSL source of ours (../fixtures/msl), a kernel, a dispatch, its
# inputs and the expected outputs computed here with numpy (the reference semantics of spec 03). gen.py writes each
# case as a manifest (../harness/manifest.h) with its .bin files.
import numpy as np

CASES = []


def case(name, msl, kernel, dispatch, tg, buffers, tgmem=None, note="", ptrs=None):
    CASES.append(dict(name=name, msl=msl, kernel=kernel, dispatch=dispatch, tg=tg, buffers=buffers,
                      tgmem=tgmem or {}, note=note, ptrs=ptrs or []))


def inp(slot, arr):
    return ("in", slot, np.ascontiguousarray(arr))


def out(slot, expect, kind, tol=0.0, size=None):
    return ("out", slot, np.ascontiguousarray(expect), kind, tol, size)


def inout(slot, arr, expect, kind, tol=0.0):
    return ("inout", slot, np.ascontiguousarray(arr), np.ascontiguousarray(expect), kind, tol)


def setbytes(slot, arr):
    return ("bytes", slot, np.ascontiguousarray(arr))


rng = np.random.default_rng(1234)

# M1: vector add
n = 1 << 16
a = rng.standard_normal(n).astype(np.float32)
b = rng.standard_normal(n).astype(np.float32)
case("vadd", "vadd.metal", "vadd", ("threads", n, 1, 1), (256, 1, 1),
     [inp(0, a), inp(1, b), out(2, a + b, "f32")])
# a grid that is not a multiple of the threadgroup: the last group is partial, nothing past the grid is written
m = 1000
case("vadd_partial", "vadd.metal", "vadd", ("threads", m, 1, 1), (64, 1, 1),
     [inp(0, a[:1024]), inp(1, b[:1024]),
      out(2, np.concatenate([a[:m] + b[:m], np.zeros(24, np.float32)]), "f32", size=4096)])


# ---- T1-G1: SAXPY and reductions over a non-uniform grid (spec 06-tests/01 T1-G1) ----
N1 = 1000003
x1 = rng.standard_normal(N1).astype(np.float32)
y1 = rng.standard_normal(N1).astype(np.float32)
a1 = np.float32(1.75)
want_saxpy = (np.float32(a1) * x1 + y1).astype(np.float32)  # no fma: product rounded, then the sum
case("g1_saxpy_threads", "g1.metal", "saxpy", ("threads", N1, 1, 1), (256, 1, 1),
     [inp(0, x1), inout(1, y1, want_saxpy, "f32", 0.0), setbytes(2, np.array([a1], np.float32)), setbytes(3, np.array([N1], np.uint32))])
g = (N1 + 255) // 256
case("g1_saxpy_groups", "g1.metal", "saxpy", ("groups", g, 1, 1), (256, 1, 1),
     [inp(0, x1), inout(1, y1, want_saxpy, "f32", 0.0), setbytes(2, np.array([a1], np.float32)), setbytes(3, np.array([N1], np.uint32))])
# partial sums: compare per group against float64 sums, relative 1e-3 of the total magnitude
xs = rng.random(N1).astype(np.float32)
def partial(vals, width):
    padded = np.zeros(((len(vals) + width - 1) // width) * width, np.float64)
    padded[:len(vals)] = vals
    return padded.reshape(-1, width).sum(axis=1).astype(np.float32)
case("g1_tg_sum", "g1.metal", "tg_sum", ("threads", N1, 1, 1), (256, 1, 1),
     [inp(0, xs), out(1, partial(xs, 256), "f32", 0.05), setbytes(2, np.array([N1], np.uint32))])
case("g1_simd_sum", "g1.metal", "simd_sum_k", ("threads", ((N1 + 31) // 32) * 32, 1, 1), (256, 1, 1),
     [inp(0, xs), out(1, partial(xs, 32), "f32", 0.01), setbytes(2, np.array([N1], np.uint32))])

# ---- T1-G2: histograms ----
NB = 16 << 20
data = rng.integers(0, 256, NB, dtype=np.uint8)
hist = np.bincount(data, minlength=256).astype(np.uint32)
case("g2_hist_device", "g2.metal", "hist_device", ("threads", NB, 1, 1), (256, 1, 1),
     [inp(0, data), out(1, hist, "u32"), setbytes(2, np.array([NB], np.uint32))])
case("g2_hist_tg", "g2.metal", "hist_tg", ("threads", NB, 1, 1), (256, 1, 1),
     [inp(0, data), out(1, hist, "u32"), setbytes(2, np.array([NB], np.uint32))])

# ---- 03-T1-01..03 layout ----
S = np.dtype({"names": ["a", "b", "c", "d", "e", "f", "g", "h", "m"],
              "formats": ["i1", "<i2", "<i4", "<i8", "<f2", "<f4", ("<f4", 3), ("<f4", 4), ("<f4", (2, 4))],
              "offsets": [0, 2, 4, 8, 16, 20, 24, 48, 64], "itemsize": 96})
s_in = np.zeros(2, S)
for k, f in enumerate(S.names):
    s_in[f] = (np.arange(s_in[f].size).reshape(s_in[f].shape) + 3 + 17 * k).astype(s_in[f].dtype)
s_out = s_in.view(np.uint8).copy().reshape(2, 96)  # (a structured copy would not keep the padding bytes)
# the float3 member is copied as 12 bytes (its padding lane stays 0); the matrix is copied with memcpy (all 32 bytes)
s_out[:, 60:64] = 0
info = np.array([0, 2, 4, 8, 16, 20, 24, 48, 64, 96], np.uint32)
case("t1_01_layout", "layout.metal", "layout_copy", ("threads", 2, 1, 1), (2, 1, 1),
     [inp(0, s_in.view(np.uint8)), out(1, s_out.reshape(-1), "bytes"), out(2, info, "u32")],
     note="padding of float3 and matrix columns is not compared")
v3 = np.arange(16, dtype=np.float32)          # 4 float3 (stride 16)
p3 = np.arange(100, 112, dtype=np.float32)    # 4 packed_float3 (stride 12)
case("t1_02_vec3", "layout.metal", "vec3_stride", ("threads", 4, 1, 1), (4, 1, 1),
     [inp(0, v3), inp(1, p3), out(2, np.concatenate([v3[2::4], p3[2::3]]), "f32")])
case("t1_03_punning", "layout.metal", "punning", ("threads", 4, 1, 1), (4, 1, 1),
     [inp(0, np.zeros(4, np.uint32)), out(1, np.ones(4, np.float32), "f32")])

# ---- 03-T1-04..09, 31 threadgroup memory and shapes ----
case("t1_04_subword", "tgmem.metal", "subword_stores", ("groups", 1, 1, 1), (256, 1, 1),
     [out(0, (255 - np.arange(256)).astype(np.uint8), "bytes")])
case("t1_05_dyn_tgmem", "tgmem.metal", "dyn_tgmem", ("groups", 1, 1, 1), (1024, 1, 1),
     [out(0, ((1023 - np.arange(1024)) * 3).astype(np.uint32), "u32"), out(1, np.array([7.0], np.float32), "f32")],
     tgmem={0: 64, 1: 4096})
case("t1_06_tg_zero", "tgmem.metal", "tg_zero", ("groups", 1, 1, 1), (1024, 1, 1),
     [inout(0, np.full(1024, 0xffffffff, np.uint32), np.zeros(1024, np.uint32), "u32"), setbytes(1, np.array([0xffffffff], np.uint32))])
gid = np.arange(1000)
lid = gid % 256
tptg = np.where(gid >= 768, 232, 256)
nxt = gid - lid + (lid + 1) % tptg
case("t1_07_early_return", "tgmem.metal", "early_return_barrier", ("threads", 1000, 1, 1), (256, 1, 1),
     [out(0, np.concatenate([nxt, np.zeros(24)]).astype(np.uint32), "u32", size=1024 * 4)])
# 120 invocations past the grid's end, whole SIMD-groups of them: hardware waits for ever if they skip the barrier
lid = gid % 224
nxt = gid - lid + (lid + 1) % np.where(gid >= 896, 104, 224)
case("t1_07b_early_return_simd", "tgmem.metal", "early_return_barrier", ("threads", 1000, 1, 1), (224, 1, 1),
     [out(0, np.concatenate([nxt, np.zeros(24)]).astype(np.uint32), "u32", size=1024 * 4)])
gid = np.arange(512)
lid = gid % 256
j = (lid + 1) % 256
j = np.where(j == 5, 6, j)
w = (gid - lid + j).astype(np.uint32)
w[lid == 5] = 0
case("t1_08_lid5_return", "tgmem.metal", "lid5_return", ("groups", 2, 1, 1), (256, 1, 1), [out(0, w, "u32")])
case("t1_09_deep_tg", "tgmem.metal", "deep_tg", ("groups", 1, 1, 1), (1, 1, 1024), [out(0, np.arange(1024, dtype=np.uint32), "u32")])
recs = np.zeros((5, 37, 4), np.uint32)
for y in range(5):
    for x in range(37):
        tx = min(16, 37 - (x // 16) * 16)
        ty = min(4, 5 - (y // 4) * 4)
        recs[y, x] = (tx, ty, (tx * ty + 31) // 32, x + 100 * y)
case("t1_31_partial", "tgmem.metal", "partial_tg", ("threads", 37, 5, 1), (16, 4, 1), [out(0, recs.reshape(-1), "u32")])

# ---- 03-T1-10 grid builtins: (3,2,1) groups of (4,4,1) ----
b10 = np.zeros((8, 12, 16), np.uint32)
for py in range(8):
    for px in range(12):
        lx, ly = px % 4, py % 4
        li = ly * 4 + lx
        b10[py, px] = (px, py, 12, 8, px // 4, py // 4, 3, 2, li, li // 32, li % 32, 32, 1, li // 4, lx + 10 * ly, 99)
case("t1_10_builtins", "builtins.metal", "builtins", ("groups", 3, 2, 1), (4, 4, 1), [out(0, b10.reshape(-1), "u32")])

# ---- 03-T1-11..14 SIMD and quad ----
def butterfly(v):
    v = v.astype(np.float32).copy()
    m = 16
    while m:
        v = np.array([np.float32(v[k] + v[k ^ m]) for k in range(32)], np.float32)
        m >>= 1
    return v
v11 = np.where(np.arange(32) == 0, 1.0e8, 1.0).astype(np.float32)
case("t1_11_simd_sum", "simd.metal", "simdsum_det", ("groups", 1, 1, 1), (32, 1, 1),
     [inp(0, v11), out(1, butterfly(v11), "f32", 0.0)],
     note="the layer sums in a fixed butterfly order on every device, so the bits are the same everywhere")
v11b = ((np.arange(32) + 1) * np.float32(0.1)).astype(np.float32)
case("t1_11_simd_sum_b", "simd.metal", "simdsum_det", ("groups", 1, 1, 1), (32, 1, 1), [inp(0, v11b), out(1, butterfly(v11b), "f32", 0.0)])
perm = np.zeros((64, 9), np.uint32)
for gidx in range(64):
    l = gidx % 32
    base = gidx - l
    x = lambda k: base + (k % 32)
    perm[gidx, 0] = x(31 - l)
    perm[gidx, 1] = gidx if l < 3 else x(l - 3)
    perm[gidx, 2] = gidx if l >= 29 else x(l + 3)
    perm[gidx, 3] = x(l ^ 5)
    perm[gidx, 4] = x((l + 7) % 32)
    blk, inb = l - l % 8, l % 8
    jj = inb + 2
    perm[gidx, 5] = base + blk + jj if jj < 8 else 1000 + base + blk + jj - 8
    perm[gidx, 6] = base + 17
    perm[gidx, 7] = 0xAAAAAAAA
    perm[gidx, 8] = l
case("t1_12_permutes", "simd.metal", "simd_permutes", ("groups", 1, 1, 1), (64, 1, 1), [out(0, perm.reshape(-1), "u32")])
w13 = np.zeros(32, np.uint32)
w13[0::2] = (np.arange(32) ^ 2)[0::2]
case("t1_13_inactive", "simd.metal", "simd_inactive", ("groups", 1, 1, 1), (32, 1, 1), [out(0, w13, "u32")])
q = np.zeros((32, 3), np.uint32)
for l in range(32):
    q[l] = (4 * (l & ~3) + 6, l ^ 1, (l & ~3) + 2)
case("t1_14_quad", "simd.metal", "quad_ops", ("groups", 1, 1, 1), (32, 1, 1), [out(0, q.reshape(-1), "u32")])
vr = rng.integers(-1000, 1000, 64).astype(np.int32)
rr = np.zeros((64, 6), np.int64)
for gg in range(64):
    blk = vr[gg - gg % 32: gg - gg % 32 + 32]
    l = gg % 32
    rr[gg] = (blk.max(), blk.min(), np.prod(np.where(blk & 1, 1, 2).astype(np.int64)) & 0xffffffff, blk[:l + 1].sum(),
              np.bitwise_and.reduce(blk | 0x100), np.bitwise_or.reduce(blk & 7))
case("t1_simd_reduce", "simd.metal", "simd_reduce_misc", ("groups", 1, 1, 1), (64, 1, 1),
     [inp(0, vr), out(1, rr.astype(np.uint32).view(np.int32).reshape(-1), "i32")])

# ---- 03-T1-15 atomics ----
gid = np.arange(1024)
case("t1_15_atomics", "atomics.metal", "atomics", ("groups", 1, 1, 1), (1024, 1, 1),
     [inout(0, np.zeros(1, np.uint32), np.array([1024], np.uint32), "u32"),
      inout(1, np.array([-100000], np.int32), np.array([511], np.int32), "i32"),
      inout(2, np.array([0xffffffff], np.uint32), np.array([(gid ^ 0x155).min()], np.uint32), "u32"),
      out(3, np.array([1024], np.uint32), "u32"),
      inout(4, np.zeros(1, np.uint32), np.array([1024], np.uint32), "u32"),
      inout(5, np.zeros(1, np.float32), np.array([512.0], np.float32), "f32")])

# ---- 03-T1-16, 17 conversions and integer edges ----
f16in = np.array([np.nan, np.inf, -np.inf, 3e9, -3e9, 2.5, -2.5, 1e20, 65504.0, -0.0], np.float32)
def sat(v, lo, hi):
    r = np.where(np.isnan(v), 0, np.clip(np.trunc(np.nan_to_num(v, nan=0, posinf=hi, neginf=lo)), lo, hi))
    return r
case("t1_16_f2i", "convert.metal", "f2i", ("threads", 10, 1, 1), (10, 1, 1),
     [inp(0, f16in), out(1, sat(f16in.astype(np.float64), -2**31, 2**31 - 1).astype(np.int32), "i32"),
      out(2, sat(f16in.astype(np.float64), 0, 2**32 - 1).astype(np.uint32), "u32"),
      out(3, sat(f16in.astype(np.float64), -2**15, 2**15 - 1).astype(np.int16), "bytes"),
      out(4, sat(f16in.astype(np.float64), 0, 255).astype(np.uint8), "bytes"),
      out(5, np.array([0, 2**63 - 1, -2**63, 3000000000, -3000000000, 2, -2, 2**63 - 1, 65504, 0], np.int64), "i64"),
      out(6, np.array([0, 2**64 - 1, 0, 3000000000, 0, 2, 0, 100000000000000000000 if False else 2**64 - 1, 65504, 0], np.uint64), "u64")],
     note="long(+inf): the layer gives LONG_MAX (Apple: 0, documented difference)")
ia = np.array([7, -2**31, 100, -7], np.int32)
ib = np.array([0, -1, 7, 2], np.int32)
q = np.array([7, -2**31, 14, -3], np.int32)    # our defined answers for x/0 (x/1) and INT_MIN/-1 (wraps)
r = np.array([0, 0, 2, -1], np.int32)
case("t1_17_int_edges", "convert.metal", "int_edges", ("threads", 4, 1, 1), (4, 1, 1),
     [inp(0, ia), inp(1, ib), out(2, q, "i32"), out(3, r, "i32"), inp(4, np.zeros(4, np.uint32))],
     note="x/0 and INT_MIN/-1 are undefined in MSL: the layer's answers are pinned so they never trap")
ua = rng.integers(0, 2**32, 64, dtype=np.uint64).astype(np.uint32); ua[0] = 0; ua[1] = 0xffffffff
ub = rng.integers(0, 2**32, 64, dtype=np.uint64).astype(np.uint32); ub[0] = 0
def clz32(v): return np.array([32 - int(x).bit_length() for x in v], np.uint32)
def ctz32(v): return np.array([32 if x == 0 else (int(x) & -int(x)).bit_length() - 1 for x in v], np.uint32)
def rot(x, k): k = k & 31; return ((x.astype(np.uint64) << k) | (x.astype(np.uint64) >> ((32 - k) & 63) if True else 0)).astype(np.uint64) & 0xffffffff
A, B = ua.astype(np.uint64), ub.astype(np.uint64)
rotv = np.array([((int(x) << (int(k) & 31)) | (int(x) >> ((32 - (int(k) & 31)) % 32) if (int(k) & 31) else 0)) & 0xffffffff for x, k in zip(ua, ub)], np.uint64)
rotv = np.array([int(x) if (int(k) & 31) == 0 else rotv[i] for i, (x, k) in enumerate(zip(ua, ub))], np.uint64)
ops = np.stack([clz32(ua), ctz32(ua), np.array([bin(int(x)).count("1") for x in ua], np.uint64), rotv,
                (A * B) >> 32, np.minimum(A + B, 0xffffffff), np.where(A > B, A - B, 0), np.where(A > B, A - B, B - A),
                (A + B) >> 1, (A + B + 1) >> 1, np.array([int(f"{int(x):032b}"[::-1], 2) for x in ua], np.uint64),
                (A >> (B & 15)) & 0xff], axis=1).astype(np.uint32)
case("t1_int_ops", "convert.metal", "int_ops", ("threads", 64, 1, 1), (64, 1, 1), [inp(0, ua), inp(1, ub), out(2, ops.reshape(-1), "u32")])
sa = rng.integers(-2**31, 2**31, 64, dtype=np.int64).astype(np.int32); sa[0] = -2**31
sb = rng.integers(-2**31, 2**31, 64, dtype=np.int64).astype(np.int32)
SA, SB = sa.astype(np.int64), sb.astype(np.int64)
sops = np.stack([np.abs(SA) & 0xffffffff, np.maximum(SA, SB), np.minimum(SA, SB), np.clip(SA, -100, 100), (SA * SB) >> 32,
                 np.clip(SA + SB, -2**31, 2**31 - 1), np.clip(SA - SB, -2**31, 2**31 - 1), (SA >> 3) ^ ((SB << 2) & 0xffffffff)], axis=1)
case("t1_int_signed", "convert.metal", "int_signed_ops", ("threads", 64, 1, 1), (64, 1, 1),
     [inp(0, sa), inp(1, sb), out(2, (sops & 0xffffffff).astype(np.uint32).view(np.int32).reshape(-1), "i32")])

# ---- 03-T1-18..23 math ----
dv = np.array([[3, 3], [1, 3], [1e30, 2.0**127], [-7, 0.1]], np.float32)
case("t1_18_fdiv", "math.metal", "fdiv", ("threads", 4, 1, 1), (4, 1, 1), [inp(0, dv), out(1, (dv[:, 0] / dv[:, 1]).astype(np.float32), "f32r", 3e-7)])
xm = np.linspace(-3, 3, 4096).astype(np.float32)
X = xm.astype(np.float64)
with np.errstate(all="ignore"):
    um = np.stack([np.sin(X), np.cos(X), np.tan(X), np.exp(X), np.exp2(X), np.log(np.abs(X)), np.log2(np.abs(X)), np.sqrt(np.abs(X)),
                   1 / np.sqrt(np.abs(X)), np.arctan2(X, 0.5), np.sin(np.pi * (X - 2 * np.round(X / 2))), np.cos(np.pi * (X - 2 * np.round(X / 2))), np.abs(X) ** 1.5, np.tanh(X),
                   np.arcsin(np.clip(X, -1, 1)), 10 ** X], axis=1).astype(np.float32)
case("t1_19_math", "math.metal", "unary_math", ("threads", 4096, 1, 1), (256, 1, 1), [inp(0, xm), out(1, um.reshape(-1), "f32r", 2e-5)],
     note="relative 2e-5 is a smoke bound; MSL Table 8.1 per function is the real bound")
nanin = np.array([np.nan, 0.0, 1.0, np.inf, 1e-40], np.float32)
pf = np.array([3, -3, 1, np.nextafter(np.float32(1), np.float32(0)), 2, 1, 1, 1, np.pi, -np.pi, np.inf, 1, np.nan, np.nan, np.nan, 1e-40], np.float32)
case("t1_20_pinned", "math.metal", "pinned", ("groups", 1, 1, 1), (1, 1, 1),
     [out(0, pf, "f32", 1e-39), out(1, np.array([32, 32, 8, 3], np.uint32), "u32"), inp(2, nanin)],
     note="f[15] (denormal * 1) accepts 1e-40 or 0 (03-T1-23)")
h = np.array([1.0, 0.0004883, 2049 / 2048, -1.0, 3.0, 5.0, 1.0], np.float16)
hf = np.array([65519.0, 65520.0, 5.96e-8], np.float32)
hw = np.array([np.float16(1.0) + np.float16(0.0004883), np.float16(65504), np.float16(np.inf), np.float16(5.96e-8),
               np.float16(np.float64(h[2]) * np.float64(h[2]) + np.float64(h[3])), np.float16(np.float64(h[4]) * np.float64(h[5]) - np.float64(h[6]))], np.float16)
case("t1_21_half", "math.metal", "half_ops", ("groups", 1, 1, 1), (1, 1, 1), [inp(0, h), inp(1, hf), out(2, hw, "f16", 0.0)])

# ---- 03-T1-28, 29 constants and pointers in memory ----
case("t1_28_const", "pointers.metal", "const_table", ("threads", 5, 1, 1), (5, 1, 1),
     [inp(0, np.array([4, 3, 2, 1, 0], np.uint32)), out(1, np.array([5, 4, 3, 2, 1, 4], np.float32), "f32")])
B0 = np.arange(10, 26, dtype=np.float32)
case("t1_29_ptrs", "pointers.metal", "ptrs_in_memory", ("threads", 4, 1, 1), (4, 1, 1),
     [inp(0, np.zeros(4, np.uint64)), out(1, np.array([10, 15, 20, 25, 11], np.float32), "f32"), inp(2, np.zeros(1, np.uint64)), inp(3, B0)],
     ptrs=[(0, 0, 3, 0), (0, 8, 3, 20), (0, 16, 3, 40), (0, 24, 3, 60)])

# ---- control flow ----
cin = rng.integers(1, 10000, 256).astype(np.uint32)
def collatz(n):
    s = 0
    while n != 1 and s < 1000:
        n = 3 * n + 1 if n & 1 else n >> 1
        s += 1
    return s
case("ctl_collatz", "control.metal", "collatz", ("threads", 256, 1, 1), (64, 1, 1),
     [inp(0, cin), out(1, np.array([collatz(int(v)) for v in cin], np.uint32), "u32")])
def mixed(x):
    acc = 0
    for k in range(64):
        if k == x: break
        if (k & 3) == 1: continue
        m = k % 5
        if m == 0: acc += k
        elif m == 1: acc -= 2 * k
        elif m == 3: acc ^= k
        else: acc += 1
        for j in range(k & 7):
            if acc > 1000:
                acc -= 997
                continue
            acc += j
    return -1 if x < 0 else acc
lin = rng.integers(-5, 70, 256).astype(np.int32)
case("ctl_loops_mixed", "control.metal", "loops_mixed", ("threads", 256, 1, 1), (64, 1, 1),
     [inp(0, lin), out(1, np.array([mixed(int(v)) for v in lin], np.int32), "i32")])

# ---- 03-T1-30 out of range through a bound buffer: reads 0, the write lands nowhere ----
case("t1_30_oob", "pointers.metal", "oob_bound", ("threads", 1, 1, 1), (1, 1, 1),
     [inout(0, np.array([1, 2, 3, 4], np.uint32), np.array([1, 2, 3, 4], np.uint32), "u32"),
      inout(1, np.array([0xdeadbeef], np.uint32), np.array([0], np.uint32), "u32")])
