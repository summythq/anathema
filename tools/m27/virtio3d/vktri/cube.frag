#version 450
layout(location = 0) in vec3 normal;
layout(location = 1) in vec3 color;
layout(location = 2) in vec2 uv;
layout(location = 0) out vec4 o;
void main() {
	// a checker "texture" and a soft edge, lit by one light and a little ambient
	vec2 g = floor(uv * 6.0);
	float check = mod(g.x + g.y, 2.0) < 1.0 ? 1.0 : 0.72;
	vec2 e = min(uv, 1.0 - uv);
	float edge = smoothstep(0.0, 0.04, min(e.x, e.y));
	float light = max(dot(normalize(normal), normalize(vec3(0.5, -0.7, -0.6))), 0.0);
	o = vec4(color * check * edge * (0.25 + 0.75 * light), 1);
}
