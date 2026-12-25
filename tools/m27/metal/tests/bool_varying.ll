; a bool and a bool2 from a vertex to a fragment function, as Metal's compiler writes them: i1 in the return value
target datalayout = "e-p:64:64:64-i1:8:8-i8:8:8-i16:16:16-i32:32:32-i64:64:64-f32:32:32-f64:64:64-v16:16:16-v24:32:32-v32:32:32-v48:64:64-v64:64:64-v96:128:128-v128:128:128-v192:256:256-v256:256:256-v512:512:512-v1024:1024:1024-n8:16:32"
target triple = "air64-apple-macosx14.0.0"
define { <4 x float>, i1, <2 x i1> } @vs(i32 %vid) {
  %a = icmp ugt i32 %vid, 1
  %v = insertelement <2 x i32> undef, i32 %vid, i32 0
  %w = insertelement <2 x i32> %v, i32 3, i32 1
  %c = icmp eq <2 x i32> %w, <i32 2, i32 3>
  %x = uitofp i32 %vid to float
  %p = insertelement <4 x float> <float 0.0, float 0.0, float 0.0, float 1.0>, float %x, i32 0
  %r0 = insertvalue { <4 x float>, i1, <2 x i1> } undef, <4 x float> %p, 0
  %r1 = insertvalue { <4 x float>, i1, <2 x i1> } %r0, i1 %a, 1
  %r2 = insertvalue { <4 x float>, i1, <2 x i1> } %r1, <2 x i1> %c, 2
  ret { <4 x float>, i1, <2 x i1> } %r2
}
define <4 x float> @fs(<4 x float> %pos, i1 %on, <2 x i1> %two) {
  %t = extractelement <2 x i1> %two, i32 1
  %b = and i1 %on, %t
  %r = select i1 %b, <4 x float> <float 1.0, float 0.0, float 0.0, float 1.0>, <4 x float> zeroinitializer
  ret <4 x float> %r
}
!air.vertex = !{!0}
!air.fragment = !{!10}
!air.version = !{!20}
!air.language_version = !{!21}
!0 = !{ptr @vs, !1, !5}
!1 = !{!2, !3, !4}
!2 = !{!"air.position", !"air.arg_type_name", !"float4", !"air.arg_name", !"pos"}
!3 = !{!"air.vertex_output", !"generated(2onb)", !"air.arg_type_name", !"bool", !"air.arg_name", !"on"}
!4 = !{!"air.vertex_output", !"generated(3twoDv2_b)", !"air.arg_type_name", !"bool2", !"air.arg_name", !"two"}
!5 = !{!6}
!6 = !{i32 0, !"air.vertex_id", !"air.arg_type_name", !"uint", !"air.arg_name", !"vid"}
!10 = !{ptr @fs, !11, !13}
!11 = !{!12}
!12 = !{!"air.render_target", i32 0, i32 0, !"air.arg_type_name", !"float4"}
!13 = !{!14, !15, !16}
!14 = !{i32 0, !"air.position", !"air.center", !"air.no_perspective", !"air.arg_type_name", !"float4", !"air.arg_name", !"pos"}
!15 = !{i32 1, !"air.fragment_input", !"generated(2onb)", !"air.flat", !"air.arg_type_name", !"bool", !"air.arg_name", !"on"}
!16 = !{i32 2, !"air.fragment_input", !"generated(3twoDv2_b)", !"air.flat", !"air.arg_type_name", !"bool2", !"air.arg_name", !"two"}
!20 = !{i32 2, i32 6, i32 0}
!21 = !{!"Metal", i32 3, i32 1, i32 0}
