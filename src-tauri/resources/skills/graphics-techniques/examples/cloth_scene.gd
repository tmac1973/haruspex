extends Node3D
## A complete cloth scene for Godot 4: put this on an empty Node3D and run it. Needs
## cloth.gd, cloth.gdshader and cloth_compute.glsl in the same folder.

var flag: Cloth
var time := 0.0


func _ready() -> void:
	var env := Environment.new()
	env.background_mode = Environment.BG_SKY
	env.sky = Sky.new()
	env.sky.sky_material = ProceduralSkyMaterial.new()
	env.tonemap_mode = Environment.TONE_MAPPER_ACES
	env.ambient_light_energy = 0.6
	var world := WorldEnvironment.new()
	world.environment = env
	add_child(world)

	var sun := DirectionalLight3D.new()
	sun.rotation_degrees = Vector3(-50, 40, 0)
	sun.light_energy = 1.3
	sun.shadow_enabled = true
	add_child(sun)

	var camera := Camera3D.new()
	camera.fov = 50.0
	add_child(camera)
	camera.look_at_from_position(Vector3(0.5, 2.2, 7.5), Vector3(0, 1.5, 0))

	var ground := PlaneMesh.new()
	ground.size = Vector2(60, 60)
	solid(ground, Color(0.45, 0.5, 0.42), Vector3.ZERO)

	# A flag: pinned along its left edge.
	var pole := CylinderMesh.new()
	pole.top_radius = 0.04
	pole.bottom_radius = 0.04
	pole.height = 3.4
	solid(pole, Color(0.6, 0.6, 0.62), Vector3(-3.04, 1.7, 0))
	flag = Cloth.new()
	flag.size = Vector2(2.4, 1.6)
	flag.cols = 60
	flag.rows = 40
	flag.place = func(u, v): return Vector3(-3.0 + u * 2.4, 3.3 - v * 1.6, 0.0)
	flag.pins = range(0, flag.cols * flag.rows, flag.cols)
	flag.wind = Vector3(9, 0, 2)
	add_child(flag)

	# A sheet that falls on a ball. To hang a cloth from its top edge instead, set
	# `pins` to range(0, cols, 4) and let `place` go down with v.
	var centre := Vector3(1.6, 0.8, 0)
	var ball := SphereMesh.new()
	ball.radius = 0.49 # a little smaller than the sphere the cloth meets
	ball.height = 0.98
	solid(ball, Color(0.85, 0.7, 0.3), centre)
	var sheet := Cloth.new()
	sheet.place = func(u, v): return centre + Vector3((u - 0.5) * 2.0, 1.2, (v - 0.5) * 2.0)
	sheet.spheres = [Vector4(centre.x, centre.y, centre.z, 0.5)] # set it again each frame if it moves
	sheet.floor_y = 0.0
	add_child(sheet)


func _process(delta: float) -> void:
	time += delta
	# Gusts: real wind is never steady.
	flag.wind = Vector3(9, 0, 2) * (1.0 + 0.35 * sin(time * 1.3) + 0.2 * sin(time * 3.1))


func solid(mesh: Mesh, colour: Color, at: Vector3) -> MeshInstance3D:
	var node := MeshInstance3D.new()
	var material := StandardMaterial3D.new()
	material.albedo_color = colour
	node.mesh = mesh
	node.material_override = material
	node.position = at
	add_child(node)
	return node
