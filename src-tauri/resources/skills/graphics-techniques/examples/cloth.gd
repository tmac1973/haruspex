class_name Cloth
extends MeshInstance3D
## Cloth for Godot 4 in a compute shader (Forward+ or Mobile). Method: XPBD with small
## steps (Macklin et al., "XPBD", 2016, and "Small Steps in Physics Simulation", 2019).
## It can't blow up, and its stiffness doesn't change with the frame rate.
##
## Keep cloth_compute.glsl and cloth.gdshader beside this file.
##   var cloth := Cloth.new()
##   cloth.place = func(u, v): return Vector3(u * 3.0, 4.0 - v * 2.0, 0.0) # u, v from 0 to 1
##   cloth.pins = [0, cloth.cols - 1]   # the top corners
##   add_child(cloth)
## Positions are in world space: leave the node at the origin. Particle (col, row) has
## the index row * cols + col. Units: metres, kilograms, seconds.
## For a few small cloths with physics bodies, SoftBody3D is built in and simpler.

@export var size := Vector2(2.0, 2.0)
@export var cols := 48
@export var rows := 48
@export var density := 0.2 ## Kilograms per square metre.
@export var stretch := 1e-7 ## Compliance, the inverse of stiffness: metres per newton.
@export var shear := 1e-5
@export var bend := 1e-3
@export var substeps := 12
@export var damping := 0.3
@export var friction := 0.4
@export var thickness := 0.01
@export var gravity := -9.81
@export var wind := Vector3.ZERO
@export var floor_y := -1e6
var spheres: Array[Vector4] = [] ## Centre and radius, up to 16. Change them at any time.
var pins: Array = []
var place := func(u: float, v: float) -> Vector3: return Vector3((u - 0.5) * size.x, 2.0 - v * size.y, 0.0)

const STEP := 1.0 / 60.0
var _rd: RenderingDevice
var _shader: RID
var _pipeline: RID
var _set: RID
var _buffers: Array[RID] = []
var _image: RID
var _texture := Texture2DRD.new()
var _links: Array = []
var _left := 0.0
var _time := 0.0


func _ready() -> void:
	_rd = RenderingServer.get_rendering_device()
	if _rd == null:
		push_error("Cloth needs the Forward+ or Mobile renderer.")
		set_process(false)
		return
	var w := cols * rows / (density * size.x * size.y)
	var start := PackedFloat32Array()
	for r in rows:
		for c in cols:
			var p: Vector3 = place.call(c / float(cols - 1), r / float(rows - 1))
			start.append_array([p.x, p.y, p.z, 0.0 if pins.has(r * cols + c) else w])
	var d := Vector2(size.x / (cols - 1), size.y / (rows - 1))
	# Neighbours hold the size, diagonals the shape, and every second particle resists folding.
	for l in [[1, 0, stretch], [0, 1, stretch], [1, 1, shear], [-1, 1, shear], [2, 0, bend], [0, 2, bend]]:
		_links.append({ dc = l[0], dr = l[1], rest = (Vector2(l[0], l[1]) * d).length(), compliance = l[2] })
	mesh = _grid()
	custom_aabb = AABB(Vector3.ONE * -1000.0, Vector3.ONE * 2000.0) # the shader moves it
	var mat := ShaderMaterial.new()
	mat.shader = load(get_script().resource_path.get_base_dir().path_join("cloth.gdshader"))
	mat.set_shader_parameter("positions", _texture)
	material_override = mat
	RenderingServer.call_on_render_thread(_setup_gpu.bind(start.to_byte_array()))


func _process(delta: float) -> void:
	# Always the same step length. After a long pause it drops time instead of catching up.
	_left = minf(_left + delta, 4.0 * STEP)
	var steps := int(_left / STEP)
	_left -= steps * STEP
	if steps > 0:
		var s := PackedFloat32Array()
		for v in spheres.slice(0, 16):
			s.append_array([v.x, v.y, v.z, v.w])
		RenderingServer.call_on_render_thread(_run.bind(steps, s.to_byte_array(), spheres.size()))


## Hold a particle at a position, or carry one that is pinned.
func pin(index: int, at: Vector3) -> void:
	_write(index, at, 0.0)


## Let a pinned particle go, from where it is held.
func unpin(index: int, at: Vector3) -> void:
	_write(index, at, cols * rows / (density * size.x * size.y))


func _write(index: int, at: Vector3, w: float) -> void:
	var data := PackedFloat32Array([at.x, at.y, at.z, w]).to_byte_array()
	RenderingServer.call_on_render_thread(func(): _rd.buffer_update(_buffers[0], index * 16, 16, data))


func _exit_tree() -> void:
	if _rd:
		_texture.texture_rd_rid = RID()
		RenderingServer.call_on_render_thread(_free_gpu)


func _grid() -> ArrayMesh:
	var pos := PackedVector3Array()
	var uv := PackedVector2Array()
	var index := PackedInt32Array()
	for r in rows:
		for c in cols:
			pos.append(Vector3.ZERO)
			uv.append(Vector2(c / float(cols - 1), r / float(rows - 1)))
			if r + 1 < rows and c + 1 < cols:
				var a := r * cols + c
				index.append_array([a, a + 1, a + cols, a + 1, a + cols + 1, a + cols])
	var arrays := []
	arrays.resize(Mesh.ARRAY_MAX)
	arrays[Mesh.ARRAY_VERTEX] = pos
	arrays[Mesh.ARRAY_TEX_UV] = uv
	arrays[Mesh.ARRAY_INDEX] = index
	var m := ArrayMesh.new()
	m.add_surface_from_arrays(Mesh.PRIMITIVE_TRIANGLES, arrays)
	return m


# ---- On the render thread ----

func _setup_gpu(start: PackedByteArray) -> void:
	var file: RDShaderFile = load(get_script().resource_path.get_base_dir().path_join("cloth_compute.glsl"))
	_shader = _rd.shader_create_from_spirv(file.get_spirv())
	_pipeline = _rd.compute_pipeline_create(_shader)
	var zero := PackedByteArray()
	zero.resize(start.size())
	var balls := PackedByteArray()
	balls.resize(16 * 16)
	var uniforms: Array[RDUniform] = []
	for data in [start, start, zero, balls]:
		var b := _rd.storage_buffer_create(data.size(), data)
		_buffers.append(b)
		uniforms.append(_uniform(RenderingDevice.UNIFORM_TYPE_STORAGE_BUFFER, uniforms.size(), b))
	var f := RDTextureFormat.new()
	f.width = cols
	f.height = rows
	f.format = RenderingDevice.DATA_FORMAT_R32G32B32A32_SFLOAT
	f.usage_bits = RenderingDevice.TEXTURE_USAGE_STORAGE_BIT | RenderingDevice.TEXTURE_USAGE_SAMPLING_BIT \
		| RenderingDevice.TEXTURE_USAGE_CAN_COPY_FROM_BIT
	_image = _rd.texture_create(f, RDTextureView.new(), [start])
	uniforms.append(_uniform(RenderingDevice.UNIFORM_TYPE_IMAGE, 4, _image))
	_set = _rd.uniform_set_create(uniforms, _shader, 0)
	_texture.texture_rd_rid = _image


func _uniform(type: int, binding: int, rid: RID) -> RDUniform:
	var u := RDUniform.new()
	u.uniform_type = type
	u.binding = binding
	u.add_id(rid)
	return u


func _run(steps: int, balls: PackedByteArray, ball_count: int) -> void:
	if not _pipeline.is_valid():
		return
	if balls:
		_rd.buffer_update(_buffers[3], 0, balls.size(), balls)
	var none := { dc = 0, dr = 0, rest = 0.0, compliance = 0.0 }
	var list := _rd.compute_list_begin()
	_rd.compute_list_bind_compute_pipeline(list, _pipeline)
	_rd.compute_list_bind_uniform_set(list, _set, 0)
	for s in steps * substeps:
		_time += STEP / substeps
		_pass(list, 0, 0, none, ball_count)
		for l in _links:
			_pass(list, 1, 0, l, ball_count)
			_pass(list, 1, 1, l, ball_count)
		_pass(list, 2, 0, none, ball_count)
		_pass(list, 3, 0, none, ball_count)
	_pass(list, 4, 0, none, ball_count)
	_rd.compute_list_end()


func _pass(list: int, id: int, colour: int, l: Dictionary, ball_count: int) -> void:
	var push := PackedInt32Array([id, cols, rows, colour, l.dc, l.dr]).to_byte_array()
	push.append_array(PackedFloat32Array([l.rest, l.compliance, STEP / substeps, _time, gravity, damping,
		wind.x, wind.y, wind.z, friction, floor_y, thickness, size.x * size.y / (cols * rows) * 0.5]).to_byte_array())
	push.append_array(PackedInt32Array([mini(ball_count, 16)]).to_byte_array())
	_rd.compute_list_set_push_constant(list, push, push.size())
	_rd.compute_list_dispatch(list, ceili(cols / 8.0), ceili(rows / 8.0), 1)
	_rd.compute_list_add_barrier(list) # each pass reads what the one before wrote


func _free_gpu() -> void:
	for b in _buffers:
		_rd.free_rid(b)
	_rd.free_rid(_image)
	_rd.free_rid(_shader) # its pipeline goes with it
