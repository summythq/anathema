#version 450
// a triangle turned by pc.angle, kept square by pc.aspect (width / height)
layout(push_constant) uniform PC { float angle; float aspect; } pc;
layout(location = 0) out vec3 color;
const vec2 P[3] = vec2[](vec2(0.0, -0.7), vec2(0.606, 0.35), vec2(-0.606, 0.35));
const vec3 C[3] = vec3[](vec3(1, 0, 0), vec3(0, 1, 0), vec3(0, 0, 1));
void main() {
	float c = cos(pc.angle), s = sin(pc.angle);
	vec2 p = mat2(c, s, -s, c) * P[gl_VertexIndex];
	gl_Position = vec4(p.x / max(pc.aspect, 1.0), p.y * min(pc.aspect, 1.0), 0, 1);
	color = C[gl_VertexIndex];
}
