extends Node3D
## A complete scene with light beams for Godot 4 (Forward+): put this on an empty Node3D
## and run it. Needs fog.gd and fog_volume.gdshader in the same folder.

## On: a closed hall, lit through tall windows. Off: a forest in mist.
@export var indoors := false


func _ready() -> void:
	var env := Environment.new()
	env.tonemap_mode = Environment.TONE_MAPPER_ACES
	env.background_mode = Environment.BG_SKY
	env.sky = Sky.new()
	env.sky.sky_material = ProceduralSkyMaterial.new()
	VolumetricFogSetup.apply(env, 0.03 if indoors else 0.015)
	if indoors:
		env.ambient_light_source = Environment.AMBIENT_SOURCE_COLOR
		env.ambient_light_color = Color(0.4, 0.45, 0.6)
		env.ambient_light_energy = 0.4
		env.volumetric_fog_ambient_inject = 0.05
	var world := WorldEnvironment.new()
	world.environment = env
	add_child(world)

	var sun := DirectionalLight3D.new()
	sun.light_color = Color(1.0, 0.88, 0.7)
	sun.light_energy = 6.0 if indoors else 3.0
	VolumetricFogSetup.light(sun, 2.0) # its shadows cut the beams
	add_child(sun)

	var camera := Camera3D.new()
	camera.fov = 62.0
	add_child(camera)
	if indoors:
		sun.look_at_from_position(Vector3.ZERO, Vector3(-0.8, -0.9, 0.35)) # in from +X, down and across
		camera.look_at_from_position(Vector3(-3.5, 1.7, 13), Vector3(2.5, 4, -4))
		hall()
	else:
		sun.rotation_degrees = Vector3(-35, 160, 0) # 35 degrees up, in front of the camera, to one side
		camera.look_at_from_position(Vector3(0, 1.8, 14), Vector3(0, 5, -10))
		forest()
		var mist := VolumetricFogSetup.ground_fog(Vector3(90, 5, 90), 0.03)
		mist.position = Vector3(0, 2.5, -15)
		add_child(mist)


## Crowns must touch: what makes the beams is that most of the sun is blocked.
func forest() -> void:
	var bark := paint(Color(0.29, 0.23, 0.17))
	var leaves := paint(Color(0.18, 0.32, 0.19))
	var rng := RandomNumberGenerator.new()
	rng.seed = 11
	for i in 300:
		var x := rng.randf_range(-35, 35)
		var z := rng.randf_range(-58, 12)
		if absf(x) < 2.2 or Vector2(x, z - 14).length() < 5: # a path, and room for the camera
			continue
		var height := rng.randf_range(12, 18)
		var trunk := CylinderMesh.new()
		trunk.top_radius = 0.18
		trunk.bottom_radius = 0.34
		trunk.height = height
		solid(trunk, bark, Vector3(x, height / 2, z))
		for k in 5:
			var crown := SphereMesh.new()
			crown.radius = rng.randf_range(0.9, 1.8)
			crown.height = crown.radius * 2
			var off := Vector3(rng.randf_range(-2, 2), -rng.randf_range(0, 4), rng.randf_range(-2, 2))
			solid(crown, leaves, Vector3(x, height, z) + off)
	box(Vector3(400, 0.2, 400), Vector3(0, -0.1, 0), paint(Color(0.24, 0.27, 0.16)))


## A closed roof and closed walls. Light gets in through the windows at +X only.
## The boxes overlap: where edges only touch, light leaks through.
func hall() -> void:
	var stone := paint(Color(0.5, 0.48, 0.44))
	box(Vector3(15, 1, 35), Vector3(0, -0.5, 0), stone) # floor
	box(Vector3(15, 1, 35), Vector3(0, 10.5, 0), stone) # roof
	box(Vector3(1, 11, 34), Vector3(-6.5, 5, 0), stone)
	box(Vector3(14, 11, 1), Vector3(0, 5, -16.5), stone)
	box(Vector3(14, 11, 1), Vector3(0, 5, 16.5), stone)
	box(Vector3(1, 3.5, 34), Vector3(6.5, 1.25, 0), stone) # below the windows
	box(Vector3(1, 2, 34), Vector3(6.5, 9.5, 0), stone) # above them
	for i in 9: # between them
		box(Vector3(1, 6, 2.4), Vector3(6.5, 5.75, -16 + i * 4), stone)


func paint(colour: Color) -> StandardMaterial3D:
	var material := StandardMaterial3D.new()
	material.albedo_color = colour
	return material


func box(size: Vector3, at: Vector3, material: Material) -> void:
	var mesh := BoxMesh.new()
	mesh.size = size
	solid(mesh, material, at)


func solid(mesh: Mesh, material: Material, at: Vector3) -> void:
	var node := MeshInstance3D.new()
	node.mesh = mesh
	node.material_override = material
	node.position = at
	add_child(node)
