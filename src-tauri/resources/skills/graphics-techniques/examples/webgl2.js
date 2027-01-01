// The parts of a small WebGL2 scene with no library: matrices, programs, textures, render
// targets, solid shapes, and a World that draws them with a sun, its shadows and a sky light.
//
//   const world = new World(document.querySelector('canvas'));
//   world.add(new Shape().box([2, 1, 2], [0, 0.5, 0], rgb(0xcc4422)).floor(60, rgb(0x667755)));
//   world.camera.position = [0, 2, 8]; world.camera.target = [0, 1, 0];
//   each frame:  world.shadows(); world.render();
//
// Units: metres. y is up. Vectors are arrays. Matrices are in columns, as WebGL wants them.
// Colours are linear: write them with rgb(0xrrggbb). Light strengths may be above 1.

export const add = (a, b, s = 1) => [a[0] + b[0] * s, a[1] + b[1] * s, a[2] + b[2] * s];
export const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
export const cross = (a, b) => [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
export const normalize = (a) => { const l = Math.hypot(...a) || 1; return a.map((x) => x / l); };

/** 0xrrggbb, as in CSS, to linear light. */
export const rgb = (hex) => [16, 8, 0].map((s) => { const c = ((hex >> s) & 255) / 255; return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4; });

export const mat4 = {
  multiply(a, b) {
    const m = new Float32Array(16);
    for (let c = 0; c < 4; c++) for (let r = 0; r < 4; r++) for (let k = 0; k < 4; k++) m[4 * c + r] += a[4 * k + r] * b[4 * c + k];
    return m;
  },
  perspective(fovDegrees, aspect, near, far) {
    const f = 1 / Math.tan((fovDegrees * Math.PI) / 360), d = near - far;
    return new Float32Array([f / aspect, 0, 0, 0, 0, f, 0, 0, 0, 0, (far + near) / d, -1, 0, 0, (2 * far * near) / d, 0]);
  },
  orthographic(half, near, far) {
    const d = near - far;
    return new Float32Array([1 / half, 0, 0, 0, 0, 1 / half, 0, 0, 0, 0, 2 / d, 0, 0, 0, (far + near) / d, 1]);
  },
  /** A view matrix. */
  lookAt(eye, target) {
    const z = normalize(add(eye, target, -1)), x = normalize(cross(Math.abs(z[1]) > 0.999 ? [0, 0, 1] : [0, 1, 0], z)), y = cross(z, x);
    return new Float32Array([x[0], y[0], z[0], 0, x[1], y[1], z[1], 0, x[2], y[2], z[2], 0, -dot(x, eye), -dot(y, eye), -dot(z, eye), 1]);
  },
  /** A model matrix from a position and the directions of the thing's own x, y and z. */
  place(at, x = [1, 0, 0], y = [0, 1, 0], z = [0, 0, 1]) { return new Float32Array([...x, 0, ...y, 0, ...z, 0, ...at, 1]); },
  invert(m) {
    // Gauss-Jordan, on rows of [m | 1].
    const a = [0, 1, 2, 3].map((r) => [0, 1, 2, 3, 4, 5, 6, 7].map((c) => (c < 4 ? m[4 * c + r] : c - 4 === r ? 1 : 0)));
    for (let i = 0; i < 4; i++) {
      let p = i;
      for (let r = i + 1; r < 4; r++) if (Math.abs(a[r][i]) > Math.abs(a[p][i])) p = r;
      [a[i], a[p]] = [a[p], a[i]];
      const d = a[i][i];
      for (let c = 0; c < 8; c++) a[i][c] /= d;
      for (let r = 0; r < 4; r++) if (r !== i) { const f = a[r][i]; for (let c = 0; c < 8; c++) a[r][c] -= f * a[i][c]; }
    }
    return new Float32Array(16).map((_, i) => a[i % 4][4 + (i >> 2)]);
  }
};

/** Compiles and links. `set({ uName: value })` takes numbers, arrays, matrices and textures. */
export function program(gl, vertex, fragment) {
  const id = gl.createProgram();
  for (const [type, source] of [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, fragment]]) {
    const s = gl.createShader(type);
    gl.shaderSource(s, `#version 300 es\nprecision highp float; precision highp int; precision highp sampler2D; precision highp sampler3D; precision highp sampler2DShadow;\n${source}`);
    gl.compileShader(s);
    if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error(`Shader: ${gl.getShaderInfoLog(s)}`);
    gl.attachShader(id, s);
  }
  ['position', 'normal', 'color'].forEach((name, i) => gl.bindAttribLocation(id, i, name));
  gl.linkProgram(id);
  if (!gl.getProgramParameter(id, gl.LINK_STATUS)) throw new Error(`Program: ${gl.getProgramInfoLog(id)}`);
  gl.useProgram(id);
  // Every sampler gets a texture unit of its own. Two kinds of sampler on one unit, as they
  // are at first, is an error at every draw, and nothing shows.
  const uniforms = new Map();
  let unit = 0;
  for (let i = 0; i < gl.getProgramParameter(id, gl.ACTIVE_UNIFORMS); i++) {
    const { name, type, size } = gl.getActiveUniform(id, i), at = gl.getUniformLocation(id, name);
    const sampler = [gl.SAMPLER_2D, gl.SAMPLER_3D, gl.SAMPLER_2D_SHADOW].includes(type);
    const units = sampler ? Array.from({ length: size }, () => unit++) : null;
    if (sampler) gl.uniform1iv(at, units);
    uniforms.set(name.replace('[0]', ''), { at, type, units });
  }
  const write = { [gl.FLOAT]: 'uniform1fv', [gl.FLOAT_VEC2]: 'uniform2fv', [gl.FLOAT_VEC3]: 'uniform3fv', [gl.FLOAT_VEC4]: 'uniform4fv',
    [gl.INT]: 'uniform1iv', [gl.BOOL]: 'uniform1iv', [gl.INT_VEC2]: 'uniform2iv' };
  return {
    id,
    set(values) {
      gl.useProgram(id);
      for (const [name, value] of Object.entries(values)) {
        const u = uniforms.get(name);
        if (!u) continue; // the compiler removes uniforms that the shader doesn't use
        if (u.units) [value].flat().forEach((t, i) => { gl.activeTexture(gl.TEXTURE0 + u.units[i]); gl.bindTexture(t.target, t.id); });
        else if (u.type === gl.FLOAT_MAT4) gl.uniformMatrix4fv(u.at, false, value);
        else gl[write[u.type]](u.at, typeof value === 'object' ? value : [Number(value)]);
      }
    }
  };
}

const LAYOUT = { RGBA32F: ['RGBA', 'FLOAT'], RGBA16F: ['RGBA', 'HALF_FLOAT'], R8: ['RED', 'UNSIGNED_BYTE'], DEPTH_COMPONENT32F: ['DEPTH_COMPONENT', 'FLOAT'] };

/** A 2D texture, or 3D with a `depth`. `compare` makes it one for a sampler2DShadow. */
export function texture(gl, format, width, height, { depth = 0, data = null, linear = false, repeat = false, mipmaps = false, compare = false } = {}) {
  const target = depth ? gl.TEXTURE_3D : gl.TEXTURE_2D, id = gl.createTexture(), [layout, type] = LAYOUT[format];
  gl.bindTexture(target, id);
  gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
  if (depth) gl.texImage3D(target, 0, gl[format], width, height, depth, 0, gl[layout], gl[type], data);
  else gl.texImage2D(target, 0, gl[format], width, height, 0, gl[layout], gl[type], data);
  const near = linear ? gl.LINEAR : gl.NEAREST, wrap = repeat ? gl.REPEAT : gl.CLAMP_TO_EDGE;
  gl.texParameteri(target, gl.TEXTURE_MIN_FILTER, mipmaps ? gl.LINEAR_MIPMAP_LINEAR : near);
  gl.texParameteri(target, gl.TEXTURE_MAG_FILTER, near);
  for (const side of ['S', 'T', 'R']) gl.texParameteri(target, gl[`TEXTURE_WRAP_${side}`], wrap);
  if (compare) { gl.texParameteri(target, gl.TEXTURE_COMPARE_MODE, gl.COMPARE_REF_TO_TEXTURE); gl.texParameteri(target, gl.TEXTURE_COMPARE_FUNC, gl.LEQUAL); }
  const sharp = mipmaps && gl.getExtension('EXT_texture_filter_anisotropic');
  if (sharp) gl.texParameteri(target, sharp.TEXTURE_MAX_ANISOTROPY_EXT, 8);
  return { id, target };
}

/** A framebuffer that draws into these textures, all of one size. */
export function target(gl, width, height, textures, depth = null) {
  const id = gl.createFramebuffer();
  gl.bindFramebuffer(gl.FRAMEBUFFER, id);
  textures.forEach((t, i) => gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0 + i, gl.TEXTURE_2D, t.id, 0));
  if (depth) gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.TEXTURE_2D, depth.id, 0);
  gl.drawBuffers(textures.length ? textures.map((_, i) => gl.COLOR_ATTACHMENT0 + i) : [gl.NONE]);
  const state = gl.checkFramebufferStatus(gl.FRAMEBUFFER);
  if (state !== gl.FRAMEBUFFER_COMPLETE) throw new Error(`Framebuffer is incomplete: ${state}`);
  return { id, width, height, textures, depth };
}

/** Vertex shader for a pass over the whole target. */
export const PASS = `in vec3 position; out vec2 vUv;
void main() { vUv = position.xy * 0.5 + 0.5; gl_Position = vec4(position.xy, 0.0, 1.0); }`;

/** Runs a fragment shader over a whole target, or over the canvas (null). */
export function pass(gl, shader, into, values) {
  gl.bindFramebuffer(gl.FRAMEBUFFER, into?.id ?? null);
  gl.viewport(0, 0, into?.width ?? gl.drawingBufferWidth, into?.height ?? gl.drawingBufferHeight);
  gl.disable(gl.DEPTH_TEST);
  shader.set(values);
  gl.triangle ??= mesh(gl, { positions: [-1, -1, 0, 3, -1, 0, -1, 3, 0], indices: [0, 1, 2] }); // one that covers it all
  gl.triangle.draw();
  gl.enable(gl.DEPTH_TEST);
}

/** Reads a target's pixels a few frames late. Plain readPixels makes the whole GPU wait. */
export async function readLater(gl, from, attachment = 0) {
  const pixels = new Float32Array(from.width * from.height * 4), buffer = gl.createBuffer();
  gl.bindFramebuffer(gl.FRAMEBUFFER, from.id);
  gl.readBuffer(gl.COLOR_ATTACHMENT0 + attachment);
  gl.bindBuffer(gl.PIXEL_PACK_BUFFER, buffer);
  gl.bufferData(gl.PIXEL_PACK_BUFFER, pixels.byteLength, gl.STREAM_READ);
  gl.readPixels(0, 0, from.width, from.height, gl.RGBA, gl.FLOAT, 0);
  gl.bindBuffer(gl.PIXEL_PACK_BUFFER, null);
  const done = gl.fenceSync(gl.SYNC_GPU_COMMANDS_COMPLETE, 0);
  gl.flush();
  while (gl.clientWaitSync(done, 0, 0) === gl.TIMEOUT_EXPIRED) await new Promise((next) => setTimeout(next, 4));
  gl.deleteSync(done);
  gl.bindBuffer(gl.PIXEL_PACK_BUFFER, buffer);
  gl.getBufferSubData(gl.PIXEL_PACK_BUFFER, 0, pixels);
  gl.bindBuffer(gl.PIXEL_PACK_BUFFER, null);
  gl.deleteBuffer(buffer);
  return pixels;
}

/** Puts triangles on the GPU. `update(name, array)` replaces one of them later. */
export function mesh(gl, { positions, normals = null, colors = null, indices }) {
  const vao = gl.createVertexArray(), buffers = {};
  gl.bindVertexArray(vao);
  Object.entries({ positions, normals, colors }).forEach(([name, data], i) => {
    if (!data) return;
    buffers[name] = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, buffers[name]);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(data), gl.DYNAMIC_DRAW);
    gl.enableVertexAttribArray(i);
    gl.vertexAttribPointer(i, 3, gl.FLOAT, false, 0, 0);
  });
  gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, gl.createBuffer());
  gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, new Uint32Array(indices), gl.STATIC_DRAW);
  gl.bindVertexArray(null); // or the next buffer you bind changes this mesh
  return {
    model: mat4.place([0, 0, 0]),
    draw() { gl.bindVertexArray(vao); gl.drawElements(gl.TRIANGLES, indices.length, gl.UNSIGNED_INT, 0); gl.bindVertexArray(null); },
    update(name, data) { gl.bindBuffer(gl.ARRAY_BUFFER, buffers[name]); gl.bufferSubData(gl.ARRAY_BUFFER, 0, data); }
  };
}

/** Solid things in one mesh, so that a whole forest is a single draw. Each call adds one. */
export class Shape {
  positions = []; normals = []; colors = []; indices = [];

  #grid(columns, rows, color, point) {
    const first = this.positions.length / 3;
    for (let r = 0; r <= rows; r++) for (let c = 0; c <= columns; c++) {
      const [p, n] = point(c / columns, r / rows);
      this.positions.push(...p); this.normals.push(...normalize(n)); this.colors.push(...color);
    }
    for (let r = 0; r < rows; r++) for (let c = 0; c < columns; c++) {
      const a = first + r * (columns + 1) + c, b = a + columns + 1;
      this.indices.push(a, b, a + 1, a + 1, b, b + 1);
    }
    return this;
  }

  /** Size and centre. */
  box([w, h, d], at, color) {
    for (const [x, y] of [[[1, 0, 0], [0, 1, 0]], [[-1, 0, 0], [0, 1, 0]], [[0, 0, -1], [0, 1, 0]], [[0, 0, 1], [0, 1, 0]], [[1, 0, 0], [0, 0, -1]], [[1, 0, 0], [0, 0, 1]]]) {
      const n = cross(x, y), half = [w / 2, h / 2, d / 2];
      this.#grid(1, 1, color, (u, v) => [add(at, add(add(n, x, 2 * u - 1), y, 1 - 2 * v).map((e, i) => e * half[i])), n]);
    }
    return this;
  }

  sphere(radius, at, color, detail = 24) {
    return this.#grid(detail, detail / 2, color, (u, v) => {
      const a = u * 2 * Math.PI, b = v * Math.PI, n = [-Math.cos(a) * Math.sin(b), Math.cos(b), Math.sin(a) * Math.sin(b)];
      return [add(at, n, radius), n];
    });
  }

  /** Upright, with its centre at `at`. A top radius of 0 makes a cone. */
  cylinder(top, bottom, height, at, color, detail = 16) {
    const round = (u, r, y) => add(at, [Math.sin(u * 2 * Math.PI) * r, y, Math.cos(u * 2 * Math.PI) * r]);
    this.#grid(detail, 1, color, (u, v) => [round(u, v ? bottom : top, height * (0.5 - v)), [Math.sin(u * 2 * Math.PI), (bottom - top) / height, Math.cos(u * 2 * Math.PI)]]);
    this.#grid(detail, 1, color, (u, v) => [round(u, v ? top : 0, height / 2), [0, 1, 0]]);
    return this.#grid(detail, 1, color, (u, v) => [round(u, v ? 0 : bottom, -height / 2), [0, -1, 0]]);
  }

  /** A flat square at y = 0. */
  floor(size, color) { return this.#grid(1, 1, color, (u, v) => [[(u - 0.5) * size, 0, (v - 0.5) * size], [0, 1, 0]]); }
}

/** finish(linear colour) for the last pass: ACES tone mapping, then sRGB. Use it once. */
export const FINISH = `vec3 finish(vec3 c) {
  c = mat3(0.59719, 0.07600, 0.02840, 0.35458, 0.90834, 0.13383, 0.04823, 0.01566, 0.83777) * (c / 0.6);
  c = (c * (c + 0.0245786) - 0.000090537) / (c * (0.983729 * c + 0.4329510) + 0.238081);
  c = clamp(mat3(1.60475, -0.10208, -0.00327, -0.53108, 1.10813, -0.07276, -0.07367, -0.00605, 1.07602) * c, 0.0, 1.0);
  return mix(1.055 * pow(c, vec3(1.0 / 2.4)) - 0.055, c * 12.92, vec3(lessThan(c, vec3(0.0031308))));
}`;

const SOLID_VERT = `in vec3 position, normal, color; uniform mat4 uViewProj, uModel;
out vec3 vWorld, vNormal, vColor;
void main() {
  vec4 p = uModel * vec4(position, 1.0);
  vWorld = p.xyz; vNormal = mat3(uModel) * normal; vColor = color; gl_Position = uViewProj * p;
}`;

const SOLID_FRAG = `in vec3 vWorld, vNormal, vColor; out vec4 outColor;
uniform vec3 uSunDir, uSunColor, uSky, uGround; uniform mat4 uShadowMatrix; uniform sampler2DShadow uShadow;
uniform float uOffset; uniform bool uFinish;
${FINISH}
float sunlight(vec3 n) {
  // Look a little above the surface, or it casts a shadow on itself in stripes.
  vec3 s = (uShadowMatrix * vec4(vWorld + n * uOffset, 1.0)).xyz;
  if (any(lessThan(s, vec3(0.0))) || any(greaterThan(s, vec3(1.0)))) return 1.0;
  float sum = 0.0; vec2 px = 1.0 / vec2(textureSize(uShadow, 0));
  for (int x = -1; x <= 1; x++) for (int y = -1; y <= 1; y++) sum += texture(uShadow, s + vec3(vec2(x, y) * px, 0.0));
  return sum / 9.0;
}
void main() {
  vec3 n = normalize(gl_FrontFacing ? vNormal : -vNormal);
  float facing = dot(n, uSunDir);
  vec3 light = mix(uGround, uSky, n.y * 0.5 + 0.5);
  if (facing > 0.0) light += uSunColor * facing * sunlight(n);
  vec3 c = vColor * light / 3.14159;
  outColor = vec4(uFinish ? finish(c) : c, 1.0);
}`;

export class World {
  /** `shadowArea`: metres from the middle to the edge of what gets shadows. Keep it small: they are sharper. */
  constructor(canvas, { shadowArea = 8, shadowSize = 2048 } = {}) {
    const gl = (this.gl = canvas.getContext('webgl2', { antialias: true }));
    if (!gl) throw new Error('This browser has no WebGL2');
    if (!gl.getExtension('EXT_color_buffer_float')) throw new Error('This GPU cannot draw into float textures');
    this.canvas = canvas;
    this.meshes = [];
    this.camera = { position: [0, 2, 8], target: [0, 1, 0], fov: 50, near: 0.1, far: 500 };
    this.sun = { towards: [0.4, 0.7, 0.5], color: [3, 2.85, 2.6] }; // the direction to the sun, and its colour times its strength
    this.sky = [0.75, 0.9, 1.2];       // light from above and from below
    this.ground = [0.16, 0.11, 0.07];
    this.background = [0.33, 0.46, 0.58];
    this.shadowArea = shadowArea;
    this.shadowCentre = [0, 0, 0];
    const depth = texture(gl, 'DEPTH_COMPONENT32F', shadowSize, shadowSize, { linear: true, compare: true });
    this.shadowMap = target(gl, shadowSize, shadowSize, [], depth);
    this.solid = program(gl, SOLID_VERT, SOLID_FRAG);
    this.depthOnly = program(gl, 'in vec3 position; uniform mat4 uViewProj, uModel; void main() { gl_Position = uViewProj * uModel * vec4(position, 1.0); }', 'void main() {}');
    gl.enable(gl.DEPTH_TEST);
    gl.depthFunc(gl.LEQUAL); // or a sky at the far plane never shows
    this.resize();
    addEventListener('resize', () => this.resize());
  }

  /** Adds a Shape, or anything mesh() takes. Move it later through the `model` of what this returns. */
  add(shape) {
    const m = mesh(this.gl, shape);
    this.meshes.push(m);
    return m;
  }

  resize() {
    const scale = Math.min(devicePixelRatio, 2);
    this.canvas.width = Math.round(innerWidth * scale);
    this.canvas.height = Math.round(innerHeight * scale);
  }

  /** Draws the shadow map. Call it each frame, before render(). */
  shadows() {
    const { gl, shadowArea: area, shadowMap: map } = this, towards = normalize(this.sun.towards);
    const view = mat4.lookAt(add(this.shadowCentre, towards, 2 * area), this.shadowCentre);
    const viewProj = mat4.multiply(mat4.orthographic(area, 0.1, 4 * area), view);
    this.shadowMatrix = mat4.multiply(new Float32Array([0.5, 0, 0, 0, 0, 0.5, 0, 0, 0, 0, 0.5, 0, 0.5, 0.5, 0.5, 1]), viewProj); // to 0..1
    gl.bindFramebuffer(gl.FRAMEBUFFER, map.id);
    gl.viewport(0, 0, map.width, map.height);
    gl.clear(gl.DEPTH_BUFFER_BIT);
    gl.enable(gl.POLYGON_OFFSET_FILL);
    gl.polygonOffset(1.5, 2);
    for (const m of this.meshes) { this.depthOnly.set({ uViewProj: viewProj, uModel: m.model }); m.draw(); }
    gl.disable(gl.POLYGON_OFFSET_FILL);
  }

  /** The camera's matrices for a picture of this shape. */
  matrices(aspect = this.canvas.width / this.canvas.height) {
    const c = this.camera, projection = mat4.perspective(c.fov, aspect, c.near, c.far), view = mat4.lookAt(c.position, c.target);
    return { projection, view, viewProj: mat4.multiply(projection, view) };
  }

  /** Draws the scene on the canvas, or in linear light into a target. `before` draws a sky or a sea first. */
  render(into = null, before = null) {
    const { gl, sun } = this, m = this.matrices();
    gl.bindFramebuffer(gl.FRAMEBUFFER, into?.id ?? null);
    gl.viewport(0, 0, this.canvas.width, this.canvas.height);
    gl.clearColor(...(into ? this.background : this.background.map((c) => 1.055 * c ** (1 / 2.4) - 0.055)), 1);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
    before?.(m);
    this.solid.set({ uViewProj: m.viewProj, uSunDir: normalize(sun.towards), uSunColor: sun.color, uSky: this.sky, uGround: this.ground,
      uShadowMatrix: this.shadowMatrix, uShadow: this.shadowMap.depth, uOffset: (3 * this.shadowArea) / this.shadowMap.width, uFinish: !into });
    for (const mesh of this.meshes) { this.solid.set({ uModel: mesh.model }); mesh.draw(); }
  }
}
