#[compute]
#version 450
// The passes of cloth.gd: 0 = forces and motion, 1 = one colour of one kind of link,
// 2 = collisions, 3 = new speeds, 4 = positions to the texture the mesh reads.
layout(local_size_x = 8, local_size_y = 8, local_size_z = 1) in;
layout(set = 0, binding = 0, std430) restrict buffer Positions { vec4 x[]; }; // w: 1 / mass
layout(set = 0, binding = 1, std430) restrict buffer Previous { vec4 prev[]; };
layout(set = 0, binding = 2, std430) restrict buffer Speeds { vec4 v[]; };
layout(set = 0, binding = 3, std430) restrict readonly buffer Spheres { vec4 spheres[]; }; // w: radius
layout(set = 0, binding = 4, rgba32f) uniform restrict writeonly image2D out_positions;
layout(push_constant, std430) uniform Params {
	int pass_id, cols, rows, colour;
	int dc, dr; float rest, compliance;
	float h, time, gravity, damping;
	vec3 wind; float friction;
	float floor_y, thickness, area; int sphere_count;
} p;

int id(ivec2 c) { return c.y * p.cols + c.x; }
vec3 at(ivec2 c) { return x[id(clamp(c, ivec2(0), ivec2(p.cols, p.rows) - 1))].xyz; }

void move(ivec2 c) {
	int i = id(c);
	float w = x[i].w;
	prev[i] = x[i];
	if (w == 0.0) return;
	vec3 speed = v[i].xyz;
	// Air pushes along the normal, by how much of the cloth faces the moving air. The
	// same push everywhere would only swing the cloth, never ripple it.
	vec3 n = cross(at(c + ivec2(0, 1)) - at(c - ivec2(0, 1)), at(c + ivec2(1, 0)) - at(c - ivec2(1, 0)));
	if (dot(n, n) > 1e-16) {
		n = normalize(n);
		vec3 q = x[i].xyz;
		float gust = 1.0 + 0.35 * sin(p.time * 2.1 + q.x * 1.3 + q.y * 0.7) + 0.25 * sin(p.time * 5.3 - q.x * 2.9 + q.z * 2.1);
		vec3 air = p.wind * gust - speed;
		if (dot(p.wind, p.wind) > 0.0) speed += n * (0.5 * 1.2 * p.area * length(air) * dot(air, n) * w * p.h);
	}
	speed *= exp(-p.damping * p.h);
	speed.y += p.gravity * p.h;
	v[i].xyz = speed;
	x[i].xyz += speed * p.h;
}

// Links of one kind and colour share no particle, so they can all move at once.
void link(ivec2 c) {
	ivec2 d = c + ivec2(p.dc, p.dr);
	if (d.x < 0 || d.x >= p.cols || d.y >= p.rows) return;
	int along = p.dc == 0 ? c.y / p.dr : c.x / abs(p.dc);
	if ((along & 1) != p.colour) return;
	int i = id(c), j = id(d);
	vec3 e = x[i].xyz - x[j].xyz;
	float len = length(e), w = x[i].w + x[j].w;
	if (len < 1e-9 || w == 0.0) return;
	vec3 push = e * ((p.rest - len) / (len * (w + p.compliance / (p.h * p.h))));
	x[i].xyz += x[i].w * push;
	x[j].xyz -= x[j].w * push;
}

void contact(int i, vec3 n, float depth) {
	x[i].xyz += n * depth;
	vec3 s = x[i].xyz - prev[i].xyz;
	s -= dot(s, n) * n;
	float slide = length(s);
	if (slide > 1e-9) x[i].xyz -= s * min(1.0, p.friction * depth / slide);
}

void collide(int i) {
	if (x[i].w == 0.0) return;
	for (int s = 0; s < p.sphere_count; s++) {
		vec3 d = x[i].xyz - spheres[s].xyz;
		float len = length(d), r = spheres[s].w + p.thickness;
		if (len < r && len > 1e-9) contact(i, d / len, r - len);
	}
	if (x[i].y < p.floor_y + p.thickness) contact(i, vec3(0, 1, 0), p.floor_y + p.thickness - x[i].y);
}

void main() {
	ivec2 c = ivec2(gl_GlobalInvocationID.xy);
	if (c.x >= p.cols || c.y >= p.rows) return;
	int i = id(c);
	if (p.pass_id == 0) move(c);
	else if (p.pass_id == 1) link(c);
	else if (p.pass_id == 2) collide(i);
	else if (p.pass_id == 3) v[i].xyz = x[i].w == 0.0 ? vec3(0) : (x[i].xyz - prev[i].xyz) / p.h;
	else imageStore(out_positions, c, vec4(x[i].xyz, 1.0));
}
