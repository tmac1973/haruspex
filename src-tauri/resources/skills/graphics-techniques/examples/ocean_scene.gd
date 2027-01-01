extends Node3D
## A complete ocean scene for Godot 4: put this on an empty Node3D and run it. Needs
## ocean.gd, ocean.gdshader and ocean_compute.glsl in the same folder.

var ocean: Ocean
var buoy: Node3D


func _ready() -> void:
	# The sea reflects this sky and is lit by this sun. Low sun: turn it down to about 8 degrees.
	var sky_material := ProceduralSkyMaterial.new()
	sky_material.sky_top_color = Color(0.25, 0.42, 0.68)
	sky_material.sky_horizon_color = Color(0.72, 0.78, 0.84)
	sky_material.ground_horizon_color = sky_material.sky_horizon_color # no seam at the horizon
	sky_material.ground_bottom_color = sky_material.sky_horizon_color
	var env := Environment.new()
	env.background_mode = Environment.BG_SKY
	env.sky = Sky.new()
	env.sky.sky_material = sky_material
	env.tonemap_mode = Environment.TONE_MAPPER_ACES
	var world := WorldEnvironment.new()
	world.environment = env
	add_child(world)

	var sun := DirectionalLight3D.new()
	sun.rotation_degrees = Vector3(-20, 155, 0) # 20 degrees up, in front of the camera, to the right
	sun.light_color = Color(1.0, 0.9, 0.75)
	sun.light_energy = 1.5
	add_child(sun)

	ocean = Ocean.new()
	ocean.wind_speed = 12.0 # metres per second: 5 calm, 12 fresh, 22 storm
	add_child(ocean)

	buoy = Node3D.new()
	var hull := MeshInstance3D.new()
	var shape := CylinderMesh.new()
	shape.top_radius = 0.25
	shape.bottom_radius = 0.7
	shape.height = 1.6
	hull.mesh = shape
	var paint := StandardMaterial3D.new()
	paint.albedo_color = Color(0.8, 0.08, 0.04)
	hull.material_override = paint
	hull.position.y = 0.4
	buoy.add_child(hull)
	buoy.position = Vector3(3, 0, -12)
	add_child(buoy)

	var camera := Camera3D.new()
	camera.far = 20000.0 # the horizon is far away
	camera.fov = 60.0
	add_child(camera)
	camera.look_at_from_position(Vector3(0, 5, 0), Vector3(4, 1, -25))


func _process(delta: float) -> void:
	float_on_sea(buoy, 1.4, 1.4, delta)


## Puts `thing` on the water and tilts it with the waves. Length is along its -Z.
func float_on_sea(thing: Node3D, length: float, width: float, delta: float) -> void:
	var at := thing.position
	var turn := Basis(Vector3.UP, thing.get_meta("heading", 0.0))
	var ahead := turn * Vector3(0, 0, -length / 2)
	var side := turn * Vector3(width / 2, 0, 0)
	var bow := ocean.height_at(at.x + ahead.x, at.z + ahead.z)
	var stern := ocean.height_at(at.x - ahead.x, at.z - ahead.z)
	var right := ocean.height_at(at.x + side.x, at.z + side.z)
	var left := ocean.height_at(at.x - side.x, at.z - side.z)
	var forward := (ahead * 2.0 + Vector3(0, bow - stern, 0)).normalized()
	var across := (side * 2.0 + Vector3(0, right - left, 0)).normalized()
	var follow := 1.0 - exp(-4.0 * delta) # heavier things follow more slowly
	thing.position.y = lerpf(at.y, (bow + stern + right + left) / 4, follow)
	var target := Basis.looking_at(forward, across.cross(forward))
	thing.basis = thing.basis.orthonormalized().slerp(target, follow)
