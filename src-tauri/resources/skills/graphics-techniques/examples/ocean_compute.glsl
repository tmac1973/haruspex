#[compute]
#version 450
// The passes of ocean.gd: 0 = h(k,t) and its derivatives, 1 = one radix-2 Stockham
// pass of the inverse transform, 2 = the maps the surface reads.
layout(local_size_x = 8, local_size_y = 8, local_size_z = 1) in;
layout(set = 0, binding = 0, rgba32f) uniform restrict readonly image2D h0_map;
layout(set = 0, binding = 1, rgba32f) uniform restrict image2D a0;
layout(set = 0, binding = 2, rgba32f) uniform restrict image2D b0;
layout(set = 0, binding = 3, rgba32f) uniform restrict image2D a1;
layout(set = 0, binding = 4, rgba32f) uniform restrict image2D b1;
layout(set = 0, binding = 5, rgba16f) uniform restrict image2D displacement;
layout(set = 0, binding = 6, rgba16f) uniform restrict writeonly image2D slopes;
layout(push_constant, std430) uniform Params {
	int pass_id, n, size, along_x;
	int from_second; float time, patch_length, chop;
	float dt, foam_at, foam_width, foam_fade;
} p;

vec2 mul(vec2 a, vec2 b) { return vec2(a.x * b.x - a.y * b.y, a.x * b.y + a.y * b.x); }
vec2 muli(vec2 a) { return vec2(-a.y, a.x); }
vec4 mul2(vec2 w, vec4 v) { return vec4(mul(w, v.xy), mul(w, v.zw)); }

void spectrum(ivec2 at) {
	// Texel i holds wave number i, or i - N in the upper half, so the transform needs
	// no checkerboard sign flip at the end.
	ivec2 m = ivec2(at.x < p.n / 2 ? at.x : at.x - p.n, at.y < p.n / 2 ? at.y : at.y - p.n);
	vec2 k = 6.283185307 * vec2(m) / p.patch_length;
	float kl = max(length(k), 1e-6);
	vec4 h0 = imageLoad(h0_map, at); // h0(k), conj(h0(-k))
	float w = sqrt(9.81 * kl) * p.time;
	vec2 e = vec2(cos(w), sin(w));
	vec2 h = mul(h0.xy, vec2(e.x, -e.y)) + mul(h0.zw, e);
	vec2 ih = muli(h);
	vec2 dx = ih * k.x / kl, dz = ih * k.y / kl; // pulls points towards the crests
	vec2 dxx = -h * k.x * k.x / kl, dzz = -h * k.y * k.y / kl, dxz = -h * k.x * k.y / kl;
	// Every field is real in space, so two go in one complex number.
	imageStore(a0, at, vec4(h + muli(dx), dz + muli(dxz)));
	imageStore(b0, at, vec4(ih * k.x + muli(ih * k.y), dxx + muli(dzz)));
}

void fft(ivec2 at) {
	int i = p.along_x == 1 ? at.x : at.y;
	int even = (i / p.size) * (p.size / 2) + i % (p.size / 2);
	ivec2 s = p.along_x == 1 ? ivec2(even, at.y) : ivec2(at.x, even);
	ivec2 t = s + (p.along_x == 1 ? ivec2(p.n / 2, 0) : ivec2(0, p.n / 2));
	float angle = 6.283185307 * float(i % p.size) / float(p.size);
	vec2 w = vec2(cos(angle), sin(angle));
	if (p.from_second == 0) {
		imageStore(a1, at, imageLoad(a0, s) + mul2(w, imageLoad(a0, t)));
		imageStore(b1, at, imageLoad(b0, s) + mul2(w, imageLoad(b0, t)));
	} else {
		imageStore(a0, at, imageLoad(a1, s) + mul2(w, imageLoad(a1, t)));
		imageStore(b0, at, imageLoad(b1, s) + mul2(w, imageLoad(b1, t)));
	}
}

void maps(ivec2 at) {
	// An even number of passes (2 log2 N) ends where it began, in a0 and b0.
	vec4 a = imageLoad(a0, at), b = imageLoad(b0, at);
	float j = (1.0 + p.chop * b.z) * (1.0 + p.chop * b.w) - p.chop * p.chop * a.w * a.w;
	float old = imageLoad(displacement, at).a * exp(-p.dt * p.foam_fade);
	float foam = max(old, clamp((p.foam_at - j) / p.foam_width, 0.0, 1.0));
	imageStore(displacement, at, vec4(p.chop * a.y, a.x, p.chop * a.z, foam));
	imageStore(slopes, at, vec4(b.xy, p.chop * b.z, p.chop * b.w));
}

void main() {
	ivec2 at = ivec2(gl_GlobalInvocationID.xy);
	if (p.pass_id == 0) spectrum(at);
	else if (p.pass_id == 1) fft(at);
	else maps(at);
}
