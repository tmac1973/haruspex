class_name Ocean
extends MeshInstance3D
## FFT ocean for Godot 4 (Forward+ or Mobile: it needs compute shaders, which the
## Compatibility renderer doesn't have). Method: Tessendorf, "Simulating Ocean Water"
## (2001); spectrum: JONSWAP (Hasselmann et al., 1973).
##
## Add a node with this script. Keep ocean_compute.glsl and ocean.gdshader beside it.
## Units are metres and seconds; the calm surface is at y = 0. Floating things:
## y = ocean.height_at(x, z).

@export var wind_speed := 12.0
@export var wind_angle := 0.4
@export var fetch := 100000.0 ## Metres of open water the wind has blown over.
@export var choppiness := 1.1
@export var foam_amount := 1.0
@export var sea_seed := 1
@export var radius := 8000.0

const N := 256
const LENGTHS: Array[float] = [397.0, 59.0, 9.7]
const SEGMENTS := 384
const G := 9.81

var significant_height := 0.0 ## Mean height of the highest third of the waves.
var _time := 0.0
var _rd: RenderingDevice
var _shader: RID
var _pipeline: RID
var _cascades: Array[Dictionary] = []
var _cpu: Array[PackedByteArray] = [PackedByteArray(), PackedByteArray()]
var _waiting := [false, false]


func _ready() -> void:
	_rd = RenderingServer.get_rendering_device()
	if _rd == null:
		push_error("Ocean needs the Forward+ or Mobile renderer.")
		set_process(false)
		return
	mesh = _rings()
	extra_cull_margin = 16384.0 # the shader moves it, so its bounds are wrong
	cast_shadow = GeometryInstance3D.SHADOW_CASTING_SETTING_OFF
	var white := minf(3.84e-6 * pow(wind_speed, 3.41) * foam_amount, 0.3) # Monahan, 1980
	var level := _normal_quantile(maxf(white / 3.0, 1e-9))
	var mat := ShaderMaterial.new()
	mat.shader = load(get_script().resource_path.get_base_dir().path_join("ocean.gdshader"))
	material_override = mat
	var total := 0.0
	var slope_var := Vector3.ZERO
	for c in LENGTHS.size():
		# Each wave belongs to one cascade, which starts where six of its longest fit.
		var lo := 0.0 if c == 0 else 6.0 * TAU / LENGTHS[c]
		var hi := INF if c == LENGTHS.size() - 1 else 6.0 * TAU / LENGTHS[c + 1]
		var s := _initial_spectrum(LENGTHS[c], lo, hi)
		total += s.variance
		slope_var[c] = s.slope_variance
		var spread: float = choppiness * sqrt(s.slope_variance)
		var d := Texture2DRD.new()
		var n := Texture2DRD.new()
		_cascades.append({ length = LENGTHS[c], h0 = s.data, foam_at = 1.0 - level * spread,
			foam_width = 0.5 * spread, disp = d, slope = n })
		mat.set_shader_parameter("disp%d" % c, d)
		mat.set_shader_parameter("slope%d" % c, n)
	significant_height = 4.0 * sqrt(total)
	mat.set_shader_parameter("patch_lengths", Vector3(LENGTHS[0], LENGTHS[1], LENGTHS[2]))
	mat.set_shader_parameter("slope_variance", slope_var)
	mat.set_shader_parameter("map_size", float(N))
	mat.set_shader_parameter("cell_angle", TAU / SEGMENTS)
	RenderingServer.call_on_render_thread(_setup_gpu)


func _process(delta: float) -> void:
	_time += delta
	var cam := get_viewport().get_camera_3d()
	if cam:
		global_position = Vector3(cam.global_position.x, 0.0, cam.global_position.z)
	RenderingServer.call_on_render_thread(_run.bind(_time, minf(delta, 0.1)))


func _exit_tree() -> void:
	if _rd:
		for c in _cascades:
			c.disp.texture_rd_rid = RID()
			c.slope.texture_rd_rid = RID()
		RenderingServer.call_on_render_thread(_free_gpu)


## Water height above a world position. Choppy waves also move sideways, so this
## looks for the point that ended up at (x, z). It is a few frames behind.
func height_at(x: float, z: float) -> float:
	if _cpu[0].is_empty() or _cpu[1].is_empty():
		return 0.0
	var q := Vector2(x, z)
	for i in 4:
		var d := _displacement(q)
		q = Vector2(x - d.x, z - d.z)
	return _displacement(q).y


func _displacement(q: Vector2) -> Vector3:
	var out := Vector3.ZERO
	for c in 2:
		var f := q / LENGTHS[c] * N - Vector2(0.5, 0.5)
		var i := Vector2i(f.floor())
		var t := f - f.floor()
		for b in 4:
			var o := Vector2i(b & 1, b >> 1)
			var w := (t.x if o.x else 1.0 - t.x) * (t.y if o.y else 1.0 - t.y)
			var at := 8 * (posmod(i.y + o.y, N) * N + posmod(i.x + o.x, N))
			out += w * Vector3(_cpu[c].decode_half(at), _cpu[c].decode_half(at + 2), _cpu[c].decode_half(at + 4))
	return out


# ---- On the render thread ----

func _setup_gpu() -> void:
	var file: RDShaderFile = load(get_script().resource_path.get_base_dir().path_join("ocean_compute.glsl"))
	_shader = _rd.shader_create_from_spirv(file.get_spirv())
	_pipeline = _rd.compute_pipeline_create(_shader)
	for c in _cascades:
		var work := RenderingDevice.DATA_FORMAT_R32G32B32A32_SFLOAT
		var final := RenderingDevice.DATA_FORMAT_R16G16B16A16_SFLOAT
		c.textures = [_texture(work, c.h0), _texture(work), _texture(work), _texture(work), _texture(work),
			_texture(final), _texture(final)]
		var uniforms: Array[RDUniform] = []
		for b in c.textures.size():
			var u := RDUniform.new()
			u.uniform_type = RenderingDevice.UNIFORM_TYPE_IMAGE
			u.binding = b
			u.add_id(c.textures[b])
			uniforms.append(u)
		c.set = _rd.uniform_set_create(uniforms, _shader, 0)
		c.disp.texture_rd_rid = c.textures[5]
		c.slope.texture_rd_rid = c.textures[6]


func _texture(format: int, data := PackedByteArray()) -> RID:
	var f := RDTextureFormat.new()
	f.width = N
	f.height = N
	f.format = format
	f.usage_bits = RenderingDevice.TEXTURE_USAGE_STORAGE_BIT | RenderingDevice.TEXTURE_USAGE_SAMPLING_BIT \
		| RenderingDevice.TEXTURE_USAGE_CAN_UPDATE_BIT | RenderingDevice.TEXTURE_USAGE_CAN_COPY_FROM_BIT \
		| RenderingDevice.TEXTURE_USAGE_CAN_COPY_TO_BIT
	var rid := _rd.texture_create(f, RDTextureView.new(), [data] if data else [])
	if data.is_empty():
		_rd.texture_clear(rid, Color(0, 0, 0, 0), 0, 1, 0, 1)
	return rid


func _run(time: float, dt: float) -> void:
	if not _pipeline.is_valid():
		return
	var list := _rd.compute_list_begin()
	_rd.compute_list_bind_compute_pipeline(list, _pipeline)
	for c in _cascades:
		_rd.compute_list_bind_uniform_set(list, c.set, 0)
		_pass(list, c, 0, 0, 0, 0, time, dt)
		var from := 0
		for along_x in [1, 0]:
			var size := 2
			while size <= N:
				_pass(list, c, 1, size, along_x, from, time, dt)
				from = 1 - from
				size *= 2
		_pass(list, c, 2, 0, 0, 0, time, dt)
	_rd.compute_list_end()
	for i in 2:
		if not _waiting[i]:
			_waiting[i] = true
			_rd.texture_get_data_async(_cascades[i].textures[5], 0, _got.bind(i))


func _pass(list: int, c: Dictionary, id: int, size: int, along_x: int, from: int, time: float, dt: float) -> void:
	var push := PackedInt32Array([id, N, size, along_x, from]).to_byte_array()
	push.append_array(PackedFloat32Array([time, c.length, choppiness, dt, c.foam_at, c.foam_width, 0.4]).to_byte_array())
	_rd.compute_list_set_push_constant(list, push, push.size())
	_rd.compute_list_dispatch(list, N / 8, N / 8, 1)
	_rd.compute_list_add_barrier(list) # each pass reads what the one before wrote


func _got(data: PackedByteArray, i: int) -> void:
	_cpu[i] = data
	_waiting[i] = false


func _free_gpu() -> void:
	for c in _cascades:
		for t in c.get("textures", []):
			_rd.free_rid(t)
	if _shader.is_valid():
		_rd.free_rid(_shader) # its pipeline goes with it


# ---- Setting up ----

func _rings() -> ArrayMesh:
	var step := TAU / SEGMENTS
	var rings := ceili(log(radius / 0.3) / log(1.0 + step))
	var pos := PackedVector3Array()
	var index := PackedInt32Array()
	for r in rings + 1:
		var d := 0.0 if r == 0 else 0.3 * pow(1.0 + step, r - 1)
		for s in SEGMENTS:
			var a := (s + (r % 2) * 0.5) * step
			pos.append(Vector3(cos(a) * d, 0.0, sin(a) * d))
			if r < rings:
				var a0 := r * SEGMENTS + s
				var a1 := r * SEGMENTS + (s + 1) % SEGMENTS
				index.append_array([a0, a1, a0 + SEGMENTS, a1, a1 + SEGMENTS, a0 + SEGMENTS])
	var arrays := []
	arrays.resize(Mesh.ARRAY_MAX)
	arrays[Mesh.ARRAY_VERTEX] = pos
	arrays[Mesh.ARRAY_INDEX] = index
	var m := ArrayMesh.new()
	m.add_surface_from_arrays(Mesh.PRIMITIVE_TRIANGLES, arrays)
	return m


func _initial_spectrum(length: float, lo: float, hi: float) -> Dictionary:
	var rng := RandomNumberGenerator.new()
	rng.seed = sea_seed * 1000 + int(length * 10.0)
	var dk := TAU / length
	var h0 := PackedVector2Array()
	h0.resize(N * N)
	var variance := 0.0
	var slope_variance := 0.0
	for j in N:
		var nz := j if j < N / 2 else j - N
		for i in N:
			var nx := i if i < N / 2 else i - N
			var k := Vector2(nx, nz).length() * dk
			if k < lo or k >= hi or k == 0.0 or nx == -N / 2 or nz == -N / 2:
				continue
			var p := _density(nx * dk, nz * dk, k) * dk * dk
			variance += p
			slope_variance += k * k * p
			h0[j * N + i] = 0.5 * sqrt(p) * Vector2(rng.randfn(), rng.randfn())
	var data := PackedFloat32Array()
	data.resize(N * N * 4)
	for j in N:
		for i in N:
			var a := h0[j * N + i]
			var b := h0[((N - j) % N) * N + (N - i) % N]
			var at := 4 * (j * N + i)
			data[at] = a.x
			data[at + 1] = a.y
			data[at + 2] = b.x
			data[at + 3] = -b.y
	return { data = data.to_byte_array(), variance = variance, slope_variance = slope_variance }


## Energy per unit of wave-vector area: JONSWAP times a directional spread.
func _density(kx: float, kz: float, k: float) -> float:
	var w := sqrt(G * k)
	var wp := 22.0 * pow(G * G / (wind_speed * fetch), 1.0 / 3.0)
	var alpha := 0.076 * pow(wind_speed * wind_speed / (fetch * G), 0.22)
	var sigma := 0.07 if w <= wp else 0.09
	var peak := pow(3.3, exp(-pow(w - wp, 2.0) / (2.0 * sigma * sigma * wp * wp)))
	var energy := alpha * G * G / pow(w, 5.0) * exp(-1.25 * pow(wp / w, 4.0)) * peak
	var s := 9.77 * pow(w / wp, 5.0 if w <= wp else -2.5)
	# sqrt(s + 0.3) / (2 sqrt(pi)) stands in for the gamma function ratio that makes the
	# spread add up to 1 over all directions. It is within 3%.
	var spread := sqrt(s + 0.3) / (2.0 * sqrt(PI)) * pow(absf(cos((atan2(kz, kx) - wind_angle) / 2.0)), 2.0 * s)
	return energy * spread * G / (2.0 * w) / k


func _normal_quantile(share: float) -> float:
	var q := sqrt(-2.0 * log(share))
	return q - (2.515517 + q * (0.802853 + q * 0.010328)) / (1.0 + q * (1.432788 + q * (0.189269 + q * 0.001308)))
