; a kernel as Metal's compiler writes it, that takes sine and cosine from one call and writes them to a cube's face
target datalayout = "e-p:64:64:64-i1:8:8-i8:8:8-i16:16:16-i32:32:32-i64:64:64-f32:32:32-f64:64:64-v16:16:16-v24:32:32-v32:32:32-v48:64:64-v64:64:64-v96:128:128-v128:128:128-v192:256:256-v256:256:256-v512:512:512-v1024:1024:1024-n8:16:32"
target triple = "air64-apple-macosx14.0.0"
declare float @air.fast_sincos.f32(float, ptr)
declare void @air.write_texture_cube.v4f32(ptr addrspace(1), <2 x i32>, i32, <4 x float>, i32, i32)
define void @k(ptr addrspace(1) %cube, <3 x i32> %id) {
  %c = alloca float
  %face = extractelement <3 x i32> %id, i32 2
  %at = shufflevector <3 x i32> %id, <3 x i32> undef, <2 x i32> <i32 0, i32 1>
  %x = uitofp i32 %face to float
  %s = call fast float @air.fast_sincos.f32(float %x, ptr %c)
  %cos = load float, ptr %c
  %t = insertelement <4 x float> <float 0.0, float 0.0, float 0.0, float 1.0>, float %s, i32 0
  %u = insertelement <4 x float> %t, float %cos, i32 1
  call void @air.write_texture_cube.v4f32(ptr addrspace(1) %cube, <2 x i32> %at, i32 %face, <4 x float> %u, i32 0, i32 2)
  ret void
}
!air.kernel = !{!0}
!air.version = !{!5}
!air.language_version = !{!6}
!0 = !{ptr @k, !1, !2}
!1 = !{}
!2 = !{!3, !4}
!3 = !{i32 0, !"air.texture", !"air.location_index", i32 0, i32 1, !"air.write", !"air.arg_type_name", !"texturecube<float, write>", !"air.arg_name", !"cube"}
!4 = !{i32 1, !"air.thread_position_in_grid", !"air.arg_type_name", !"uint3", !"air.arg_name", !"id"}
!5 = !{i32 2, i32 6, i32 0}
!6 = !{!"Metal", i32 3, i32 1, i32 0}
