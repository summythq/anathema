// difftest: flags="-O2 -fobjc-arc -framework SceneKit -framework ModelIO"
// simd vectors and matrices through objc_msgSend, whose @encode is blank.
#import <ModelIO/ModelIO.h>
#import <SceneKit/SceneKit.h>
@interface N : SCNNode @end @implementation N - (simd_float4x4)simdTransform { return [super simdTransform]; } - (void)setSimdTransform:(simd_float4x4)m { m.columns[3].x += 1; [super setSimdTransform:m]; } @end
static void m4(const char *n, simd_float4x4 m) { printf("%s", n); for (int i = 0; i < 4; i++) printf(" [%.4f %.4f %.4f %.4f]", m.columns[i].x, m.columns[i].y, m.columns[i].z, m.columns[i].w); puts(""); }
int main(void) { setvbuf(stdout, 0, _IOLBF, 0); @autoreleasepool {
  N *n = [N new]; SCNNode *p = [SCNNode node]; [p addChildNode:n]; n.simdPosition = simd_make_float3(1, 2, 3); n.simdScale = simd_make_float3(2, 2, 2); simd_float3 q = n.simdPosition; printf("pos %g %g %g\n", q.x, q.y, q.z); m4("t", n.simdTransform); simd_float4x4 m = simd_matrix4x4(simd_quaternion(0.5f, simd_make_float3(0, 0, 1))); n.simdTransform = m; m4("set", n.simdTransform); m4("world", n.simdWorldTransform); p.simdTransform = m; m4("both", [n simdConvertTransform:m toNode:nil]);
  n.simdOrientation = simd_quaternion(1.0f, simd_make_float3(0, 1, 0)); simd_quatf o = n.simdOrientation; printf("quat %.4f %.4f %.4f %.4f\n", o.vector.x, o.vector.y, o.vector.z, o.vector.w); q = [p simdConvertPosition:simd_make_float3(1, 0, 0) fromNode:n]; printf("conv %.4f %.4f %.4f\n", q.x, q.y, q.z); SCNVector3 sv = [n convertPosition:SCNVector3Make(1, 2, 3) toNode:nil]; printf("scn %.4f %.4f %.4f\n", sv.x, sv.y, sv.z); SCNMatrix4 sm = n.transform; printf("m44 %.4f\n", sm.m44); SCNMatrix4 sx = SCNMatrix4Mult(sm, SCNMatrix4MakeTranslation(1, 2, 3)); printf("mult %.4f %.4f\n", sx.m41, sx.m43);
  MDLTransform *mt = [[MDLTransform alloc] initWithMatrix:m]; mt.translation = simd_make_float3(7, 8, 9); m4("mdl", mt.matrix); [mt setMatrix:m forTime:1.5]; m4("mdl t", [mt localTransformAtTime:1.5]); } }
