shader_type fog;
// Drifting, patchy ground fog for a FogVolume.

uniform float density = 0.06;
uniform vec3 color : source_color = vec3(0.9, 0.93, 1.0);
uniform float falloff = 0.25; // per metre, above the bottom of the volume
uniform float noise_scale = 0.05;
uniform vec3 wind = vec3(0.6, 0.0, 0.25);
uniform sampler3D noise_texture : repeat_enable, filter_linear;

void fog() {
	float bottom = OBJECT_POSITION.y - SIZE.y * 0.5;
	float height = max(WORLD_POSITION.y - bottom, 0.0);
	vec3 p = (WORLD_POSITION - wind * TIME) * noise_scale;
	float n = texture(noise_texture, p).r * 0.65 + texture(noise_texture, p * 2.7).r * 0.35;
	// Fades out at the sides and top, or the box shows.
	vec3 edge = smoothstep(vec3(0.5), vec3(0.35), abs(UVW - 0.5));
	DENSITY = density * exp(-height * falloff) * smoothstep(0.3, 0.7, n) * 2.0 * edge.x * edge.y * edge.z;
	ALBEDO = color;
}
