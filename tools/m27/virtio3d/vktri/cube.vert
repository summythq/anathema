#version 450
// a cube from gl_VertexIndex alone: 6 faces x 2 triangles; per face a normal and a colour, per corner a uv
layout(push_constant) uniform PC { mat4 mvp; mat4 model; } pc;
layout(location = 0) out vec3 normal;
layout(location = 1) out vec3 color;
layout(location = 2) out vec2 uv;
const vec3 N[6] = vec3[](vec3(1, 0, 0), vec3(-1, 0, 0), vec3(0, 1, 0), vec3(0, -1, 0), vec3(0, 0, 1), vec3(0, 0, -1));
const vec3 U[6] = vec3[](vec3(0, 1, 0), vec3(0, 1, 0), vec3(0, 0, 1), vec3(0, 0, 1), vec3(1, 0, 0), vec3(1, 0, 0));
const vec3 COL[6] = vec3[](vec3(0.95, 0.30, 0.25), vec3(0.25, 0.80, 0.35), vec3(0.30, 0.45, 0.95),
                           vec3(0.95, 0.80, 0.25), vec3(0.80, 0.35, 0.90), vec3(0.25, 0.85, 0.90));
const vec2 C[6] = vec2[](vec2(-1, -1), vec2(1, -1), vec2(1, 1), vec2(-1, -1), vec2(1, 1), vec2(-1, 1));
void main() {
	int f = gl_VertexIndex / 6, k = gl_VertexIndex % 6;
	vec3 n = N[f], u = U[f], v = cross(n, u);
	vec2 c = C[k];
	vec3 p = n + c.x * u + c.y * v;
	gl_Position = pc.mvp * vec4(p * 0.5, 1);
	normal = mat3(pc.model) * n;
	color = COL[f];
	uv = c * 0.5 + 0.5;
}
