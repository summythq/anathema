; what the 27.3 libraries use of AIR and no fixture covered (ops.py has the inputs and the expected results)
target datalayout = "e-p:64:64:64-i1:8:8-i8:8:8-i16:16:16-i32:32:32-i64:64:64-f32:32:32-f64:64:64-v16:16:16-v24:32:32-v32:32:32-v48:64:64-v64:64:64-v96:128:128-v128:128:128-v192:256:256-v256:256:256-v512:512:512-v1024:1024:1024-n8:16:32"
target triple = "air64-apple-macosx14.0.0"
@ta = internal unnamed_addr addrspace(2) constant [3 x i32] [i32 11, i32 12, i32 13], align 4
@tb = internal unnamed_addr addrspace(2) constant [3 x i32] [i32 21, i32 22, i32 23], align 4
declare i32 @air.quad_shuffle_down.u.i32(i32, i16)
declare i32 @air.quad_shuffle_up.u.i32(i32, i16)
declare i32 @air.quad_shuffle_rotate_down.u.i32(i32, i16)
declare i32 @air.quad_shuffle_rotate_up.u.i32(i32, i16)
declare i32 @air.simd_broadcast_first.u.i32(i32)
declare i16 @air.get_simdgroup_size.i16()
declare i32 @air.get_thread_index_in_simdgroup.i32()
declare i16 @air.ctz.i16(i16, i1)
declare i64 @air.ctz.i64(i64, i1)
declare i16 @air.clz.i16(i16, i1)
declare i64 @air.clz.i64(i64, i1)
declare <2 x i64> @air.popcount.v2i64(<2 x i64>)
declare i32 @llvm.usub.sat.i32(i32, i32)
declare i32 @llvm.fshl.i32(i32, i32, i32)
declare i32 @air.mad_sat.s.i32(i32, i32, i32)
declare i32 @air.min3.u.i32(i32, i32, i32)
declare i32 @air.max3.s.i32(i32, i32, i32)
declare <3 x float> @air.unpack.unorm.rgb9e5.v3f32(i32)
declare <3 x float> @air.unpack.unorm.rg11b10f.v3f32(i32)
declare <4 x float> @air.unpack.unorm.rgb10a2.v4f32(i32)
declare i1 @air.simd_is_first()
define void @ops(ptr addrspace(1) %in, ptr addrspace(1) %out, i32 %i) {
entry:
  %wi = zext i32 %i to i64
  %p = getelementptr inbounds i32, ptr addrspace(1) %in, i64 %wi
  %x = load i32, ptr addrspace(1) %p, align 4
  %ten = mul i32 %i, 10
  %q0 = call i32 @air.quad_shuffle_down.u.i32(i32 %ten, i16 1)
  %q1 = call i32 @air.quad_shuffle_up.u.i32(i32 %ten, i16 1)
  %q2 = call i32 @air.quad_shuffle_rotate_down.u.i32(i32 %ten, i16 1)
  %q3 = call i32 @air.quad_shuffle_rotate_up.u.i32(i32 %ten, i16 1)
  %b1 = add i32 %ten, 7
  %q4 = call i32 @air.simd_broadcast_first.u.i32(i32 %b1)
  %s0 = call i16 @air.get_simdgroup_size.i16()
  %q5 = zext i16 %s0 to i32
  %q6 = call i32 @air.get_thread_index_in_simdgroup.i32()
  %x16 = trunc i32 %x to i16
  %c0 = call i16 @air.ctz.i16(i16 %x16, i1 false)
  %q7 = zext i16 %c0 to i32
  ; a 64-bit load that is only aligned to 4, as mlx copies complex numbers
  %x64 = load i64, ptr addrspace(1) %p, align 4
  %c1 = call i64 @air.ctz.i64(i64 %x64, i1 false)
  %q8 = trunc i64 %c1 to i32
  %q9 = call i32 @llvm.usub.sat.i32(i32 %x, i32 1000)
  %q10 = call i32 @llvm.fshl.i32(i32 %x, i32 -1412567040, i32 %i)
  %q11 = call i32 @air.mad_sat.s.i32(i32 %x, i32 65536, i32 -3)
  %m0 = call i32 @air.min3.u.i32(i32 %x, i32 %ten, i32 100)
  %m1 = call i32 @air.max3.s.i32(i32 %x, i32 %ten, i32 100)
  %q12 = add i32 %m0, %m1
  %f = call <3 x float> @air.unpack.unorm.rgb9e5.v3f32(i32 %x)
  %fr = extractelement <3 x float> %f, i32 0
  %fg = extractelement <3 x float> %f, i32 1
  %fb = extractelement <3 x float> %f, i32 2
  %q13 = bitcast float %fr to i32
  %q14 = bitcast float %fg to i32
  %q15 = bitcast float %fb to i32
  %bit = and i32 %i, 3
  switch i32 %bit, label %two [ i32 0, label %join
                                i32 1, label %one ]
one:
  br label %join
two:
  br label %join
join:
  ; the address of a table, chosen by the block it comes from
  %tab = phi ptr addrspace(2) [ @ta, %entry ], [ @tb, %one ], [ getelementptr inbounds ([3 x i32], ptr addrspace(2) @ta, i64 0, i64 1), %two ]
  %half = lshr i64 %wi, 2
  %which = and i64 %half, 1
  %entry16 = getelementptr inbounds i32, ptr addrspace(2) %tab, i64 %which
  %q16 = load i32, ptr addrspace(2) %entry16, align 4
  %row = mul i64 %wi, 124
  %o = getelementptr inbounds i8, ptr addrspace(1) %out, i64 %row
  %v0 = insertelement <4 x i32> undef, i32 %q0, i32 0
  %v1 = insertelement <4 x i32> %v0, i32 %q1, i32 1
  %v2 = insertelement <4 x i32> %v1, i32 %q2, i32 2
  %v3 = insertelement <4 x i32> %v2, i32 %q3, i32 3
  store <4 x i32> %v3, ptr addrspace(1) %o, align 2
  %o4 = getelementptr inbounds i32, ptr addrspace(1) %o, i64 4
  store i32 %q4, ptr addrspace(1) %o4, align 4
  %o5 = getelementptr inbounds i32, ptr addrspace(1) %o, i64 5
  store i32 %q5, ptr addrspace(1) %o5, align 4
  %o6 = getelementptr inbounds i32, ptr addrspace(1) %o, i64 6
  store i32 %q6, ptr addrspace(1) %o6, align 4
  %o7 = getelementptr inbounds i32, ptr addrspace(1) %o, i64 7
  store i32 %q7, ptr addrspace(1) %o7, align 4
  %o8 = getelementptr inbounds i32, ptr addrspace(1) %o, i64 8
  store i32 %q8, ptr addrspace(1) %o8, align 4
  %o9 = getelementptr inbounds i32, ptr addrspace(1) %o, i64 9
  store i32 %q9, ptr addrspace(1) %o9, align 4
  %o10 = getelementptr inbounds i32, ptr addrspace(1) %o, i64 10
  store i32 %q10, ptr addrspace(1) %o10, align 4
  %o11 = getelementptr inbounds i32, ptr addrspace(1) %o, i64 11
  store i32 %q11, ptr addrspace(1) %o11, align 4
  %o12 = getelementptr inbounds i32, ptr addrspace(1) %o, i64 12
  store i32 %q12, ptr addrspace(1) %o12, align 4
  %o13 = getelementptr inbounds i32, ptr addrspace(1) %o, i64 13
  store i32 %q13, ptr addrspace(1) %o13, align 4
  %o14 = getelementptr inbounds i32, ptr addrspace(1) %o, i64 14
  store i32 %q14, ptr addrspace(1) %o14, align 4
  %o15 = getelementptr inbounds i32, ptr addrspace(1) %o, i64 15
  store i32 %q15, ptr addrspace(1) %o15, align 4
  %o16 = getelementptr inbounds i32, ptr addrspace(1) %o, i64 16
  store i32 %q16, ptr addrspace(1) %o16, align 4
  ; and a 64-bit store aligned to 1
  %o17 = getelementptr inbounds i32, ptr addrspace(1) %o, i64 17
  store i64 %x64, ptr addrspace(1) %o17, align 1
  %finite = and i32 %x, 2145385471 ; no infinity or NaN in any of the three
  %u11 = call <3 x float> @air.unpack.unorm.rg11b10f.v3f32(i32 %finite)
  %o20 = getelementptr inbounds i32, ptr addrspace(1) %o, i64 20
  %u11r = extractelement <3 x float> %u11, i32 0
  store float %u11r, ptr addrspace(1) %o20, align 4
  %o21 = getelementptr inbounds i32, ptr addrspace(1) %o, i64 21
  %u11g = extractelement <3 x float> %u11, i32 1
  store float %u11g, ptr addrspace(1) %o21, align 4
  %o22 = getelementptr inbounds i32, ptr addrspace(1) %o, i64 22
  %u11b = extractelement <3 x float> %u11, i32 2
  store float %u11b, ptr addrspace(1) %o22, align 4
  %u10 = call <4 x float> @air.unpack.unorm.rgb10a2.v4f32(i32 %x)
  %t10 = fmul <4 x float> %u10, <float 1.023000e+03, float 1.023000e+03, float 1.023000e+03, float 3.000000e+00>
  %h10 = fadd <4 x float> %t10, <float 5.000000e-01, float 5.000000e-01, float 5.000000e-01, float 5.000000e-01>
  %i10 = fptoui <4 x float> %h10 to <4 x i32>
  %o23 = getelementptr inbounds i32, ptr addrspace(1) %o, i64 23
  store <4 x i32> %i10, ptr addrspace(1) %o23, align 4
  %is = call i1 @air.simd_is_first()
  %is32 = zext i1 %is to i32
  %o27 = getelementptr inbounds i32, ptr addrspace(1) %o, i64 27
  store i32 %is32, ptr addrspace(1) %o27, align 4
  %z0 = call i16 @air.clz.i16(i16 %x16, i1 false)
  %z032 = zext i16 %z0 to i32
  %o28 = getelementptr inbounds i32, ptr addrspace(1) %o, i64 28
  store i32 %z032, ptr addrspace(1) %o28, align 4
  %high = lshr i64 %x64, %wi ; so that the upper half is empty in some lanes
  %z1 = call i64 @air.clz.i64(i64 %high, i1 false)
  %z132 = trunc i64 %z1 to i32
  %o29 = getelementptr inbounds i32, ptr addrspace(1) %o, i64 29
  store i32 %z132, ptr addrspace(1) %o29, align 4
  %pv0 = insertelement <2 x i64> undef, i64 %x64, i32 0
  %pv1 = insertelement <2 x i64> %pv0, i64 %wi, i32 1
  %pc = call <2 x i64> @air.popcount.v2i64(<2 x i64> %pv1)
  %pc0 = extractelement <2 x i64> %pc, i32 0
  %pc1 = extractelement <2 x i64> %pc, i32 1
  %pcs = shl i64 %pc1, 8
  %pcb = or i64 %pcs, %pc0
  %pc32 = trunc i64 %pcb to i32
  %o30 = getelementptr inbounds i32, ptr addrspace(1) %o, i64 30
  store i32 %pc32, ptr addrspace(1) %o30, align 4
  ret void
}
!air.kernel = !{!0}
!air.version = !{!6}
!air.language_version = !{!7}
!0 = !{ptr @ops, !1, !2}
!1 = !{}
!2 = !{!3, !4, !5}
!3 = !{i32 0, !"air.buffer", !"air.location_index", i32 0, i32 1, !"air.read", !"air.address_space", i32 1, !"air.arg_type_size", i32 4, !"air.arg_type_align_size", i32 4, !"air.arg_type_name", !"uint", !"air.arg_name", !"in"}
!4 = !{i32 1, !"air.buffer", !"air.location_index", i32 1, i32 1, !"air.read_write", !"air.address_space", i32 1, !"air.arg_type_size", i32 4, !"air.arg_type_align_size", i32 4, !"air.arg_type_name", !"uint", !"air.arg_name", !"out"}
!5 = !{i32 2, !"air.thread_position_in_grid", !"air.arg_type_name", !"uint", !"air.arg_name", !"i"}
!6 = !{i32 2, i32 6, i32 0}
!7 = !{!"Metal", i32 3, i32 1, i32 0}
