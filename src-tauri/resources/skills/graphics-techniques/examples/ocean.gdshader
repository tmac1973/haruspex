shader_type spatial;
render_mode cull_disabled;

uniform sampler2D disp0 : repeat_enable, filter_linear;
uniform sampler2D disp1 : repeat_enable, filter_linear;
uniform sampler2D disp2 : repeat_enable, filter_linear;
uniform sampler2D slope0 : repeat_enable, filter_linear;
uniform sampler2D slope1 : repeat_enable, filter_linear;
uniform sampler2D slope2 : repeat_enable, filter_linear;
uniform vec3 patch_lengths;
uniform vec3 slope_variance;
uniform float map_size = 256.0;
uniform float cell_angle;
uniform vec3 deep_color : source_color = vec3(0.01, 0.09, 0.13);
uniform vec3 scatter_color : source_color = vec3(0.08, 0.36, 0.34);
uniform float roughness = 0.08;
varying vec2 flat_xz;
varying float height;

// The maps have no mipmaps, so a cascade fades out where its detail is finer than
// what reads it: the grid cell in vertex(), the pixel in fragment().
float keep(float step_size, float patch_length) {
	return 1.0 - smoothstep(4.0, 24.0, step_size * map_size / patch_length);
}

void vertex() {
	vec3 world = (MODEL_MATRIX * vec4(VERTEX, 1.0)).xyz;
	flat_xz = world.xz;
	float cell = length(VERTEX.xz) * cell_angle;
	vec3 d = textureLod(disp0, flat_xz / patch_lengths.x, 0.0).xyz * keep(cell, patch_lengths.x);
	d += textureLod(disp1, flat_xz / patch_lengths.y, 0.0).xyz * keep(cell, patch_lengths.y);
	d += textureLod(disp2, flat_xz / patch_lengths.z, 0.0).xyz * keep(cell, patch_lengths.z);
	height = d.y;
	VERTEX += d; // the mesh is never turned or scaled, so local and world axes agree
}

float hash(vec2 p) { p = fract(p * vec2(123.34, 456.21)); p += dot(p, p + 45.32); return fract(p.x * p.y); }
float noise(vec2 p) {
	vec2 i = floor(p), f = fract(p);
	f = f * f * (3.0 - 2.0 * f);
	return mix(mix(hash(i), hash(i + vec2(1.0, 0.0)), f.x), mix(hash(i + vec2(0.0, 1.0)), hash(i + 1.0), f.x), f.y);
}

void fragment() {
	vec2 w = fwidth(flat_xz);
	float px = max(w.x, w.y);
	vec3 k = vec3(keep(px, patch_lengths.x), keep(px, patch_lengths.y), keep(px, patch_lengths.z));
	vec4 s = texture(slope0, flat_xz / patch_lengths.x) * k.x + texture(slope1, flat_xz / patch_lengths.y) * k.y
		+ texture(slope2, flat_xz / patch_lengths.z) * k.z;
	float foam = texture(disp0, flat_xz / patch_lengths.x).a + texture(disp1, flat_xz / patch_lengths.y).a * k.y;
	vec2 g = s.xy / max(1.0 + s.zw, 0.25);
	vec3 n = normalize((VIEW_MATRIX * vec4(-g.x, 1.0, -g.y, 0.0)).xyz);
	NORMAL = normalize(n + VIEW * max(0.02 - dot(n, VIEW), 0.0)); // none facing away
	// The slopes that faded out come back as roughness, or far water turns to glass.
	float lost = dot(slope_variance, 1.0 - k);

	vec2 q = flat_xz + g * 0.6;
	float web = abs(noise(q * 1.3) + 0.5 * noise(q * 3.1 + 7.0) - 0.75) * 1.5 + abs(noise(q * 7.0) - 0.5) * 0.9
		+ 0.35 * noise(q * 23.0);
	foam = clamp(foam, 0.0, 1.0);
	float cover = smoothstep(0.0, 0.45, foam * 1.25 - web) * (0.35 + 0.6 * foam);

	ALBEDO = mix(deep_color + scatter_color * clamp(0.15 + 0.12 * height, 0.0, 0.5), vec3(0.85), cover);
	ROUGHNESS = mix(sqrt(sqrt(pow(roughness, 2.0) + 2.0 * lost)), 0.9, cover);
	SPECULAR = 0.35; // 0.16 * 0.35^2 = 0.02, what water reflects head on
}
