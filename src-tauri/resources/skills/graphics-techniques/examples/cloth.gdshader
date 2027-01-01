shader_type spatial;
render_mode cull_disabled;

uniform sampler2D positions : filter_nearest;
uniform vec3 color : source_color = vec3(0.69, 0.19, 0.19);
uniform sampler2D albedo_texture : source_color, hint_default_white;

vec3 at(ivec2 c, ivec2 size) { return texelFetch(positions, clamp(c, ivec2(0), size - 1), 0).xyz; }

void vertex() {
	ivec2 size = textureSize(positions, 0);
	ivec2 c = ivec2(round(UV * vec2(size - 1)));
	VERTEX = at(c, size);
	vec3 across = at(c + ivec2(1, 0), size) - at(c - ivec2(1, 0), size);
	vec3 down = at(c + ivec2(0, 1), size) - at(c - ivec2(0, 1), size);
	NORMAL = normalize(cross(down, across));
}

void fragment() {
	ALBEDO = color * texture(albedo_texture, UV).rgb;
	ROUGHNESS = 0.85;
}
