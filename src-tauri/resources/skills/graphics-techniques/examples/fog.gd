class_name VolumetricFogSetup
extends Node
## Volumetric fog with light shafts in Godot 4. Forward+ has this built in (a froxel grid
## lit by every light, after Hillaire 2015), so don't write a ray marcher for it. The
## Mobile and Compatibility renderers ignore all of it.

## Turns fog on for an Environment. Density is per metre: 0.01 is a haze, 0.1 is thick.
static func apply(env: Environment, density := 0.015) -> void:
	env.volumetric_fog_enabled = true
	env.volumetric_fog_density = density
	env.volumetric_fog_albedo = Color(0.9, 0.93, 1.0)
	env.volumetric_fog_anisotropy = 0.7 # forward scattering: shafts glow when facing the light
	env.volumetric_fog_length = 96.0 # the grid covers this far; shorter is sharper
	env.volumetric_fog_detail_spread = 2.0 # more of the grid's slices near the camera
	env.volumetric_fog_ambient_inject = 0.3 # or fog in shadow is black
	env.volumetric_fog_sky_affect = 1.0
	env.volumetric_fog_temporal_reprojection_enabled = true
	env.volumetric_fog_temporal_reprojection_amount = 0.9 # lower it if moving lights leave trails
	# The grid is 64x64x64 until told otherwise. Shafts thinner than a cell flicker.
	RenderingServer.environment_set_volumetric_fog_volume_size(160, 128)
	RenderingServer.environment_set_volumetric_fog_filter_active(true)


## Lights decide how much they add. They need shadows on for anything to cut a shaft.
static func light(l: Light3D, strength := 1.0) -> void:
	l.shadow_enabled = true
	l.light_volumetric_fog_energy = strength


## A box of patchy, drifting fog that hugs the ground. Add it to the scene and place it.
static func ground_fog(size: Vector3, density := 0.06) -> FogVolume:
	var noise := FastNoiseLite.new()
	noise.noise_type = FastNoiseLite.TYPE_PERLIN
	noise.frequency = 0.04
	var tex := NoiseTexture3D.new()
	tex.noise = noise
	tex.width = 64
	tex.height = 64
	tex.depth = 64
	tex.seamless = true
	var mat := ShaderMaterial.new()
	var here: String = (VolumetricFogSetup as Script).resource_path.get_base_dir()
	mat.shader = load(here.path_join("fog_volume.gdshader")) # keep it beside this file
	mat.set_shader_parameter("noise_texture", tex)
	mat.set_shader_parameter("density", density)
	var volume := FogVolume.new()
	volume.shape = RenderingServer.FOG_VOLUME_SHAPE_BOX
	volume.size = size
	volume.material = mat
	return volume
