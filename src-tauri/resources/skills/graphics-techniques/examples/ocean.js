// FFT ocean for three.js WebGLRenderer (WebGL2). Method: Tessendorf, "Simulating
// Ocean Water" (SIGGRAPH course notes, 2001); spectrum: JONSWAP (Hasselmann et al., 1973).
//
//   const ocean = new Ocean(renderer, { windSpeed: 12 });
//   ocean.setSun(towardsTheSun);           // the sky and the light on the water follow it
//   scene.add(ocean.mesh, ocean.sky);
//   each frame, before renderer.render():  ocean.update(seconds, camera);
//   floating things:                       y = ocean.heightAt(x, z);
//
// Units: metres, seconds, radians. y is up; the calm surface is y = 0.
import * as THREE from 'three';

const G = 9.81;

const VERT = `precision highp float;
in vec3 position;
void main() { gl_Position = vec4(position.xy, 0.0, 1.0); }`;

// h(k,t) from h0, and the seven other fields derived from it. Each field is real
// in space, so two go in one complex number: (A + iB) comes back as (A, B).
const SPECTRUM = `precision highp float;
precision highp sampler2D;
uniform sampler2D uH0; uniform float uTime, uLength; uniform int uN;
layout(location = 0) out vec4 out0; layout(location = 1) out vec4 out1;
vec2 mul(vec2 a, vec2 b) { return vec2(a.x * b.x - a.y * b.y, a.x * b.y + a.y * b.x); }
vec2 muli(vec2 a) { return vec2(-a.y, a.x); }
void main() {
  ivec2 p = ivec2(gl_FragCoord.xy);
  // Texel i holds wave number i, or i - N in the upper half. With this order the
  // transform needs no checkerboard sign flip at the end.
  ivec2 n = ivec2(p.x < uN / 2 ? p.x : p.x - uN, p.y < uN / 2 ? p.y : p.y - uN);
  vec2 k = 6.283185307 * vec2(n) / uLength;
  float kl = max(length(k), 1e-6);
  vec4 h0 = texelFetch(uH0, p, 0);               // h0(k), conj(h0(-k))
  float w = sqrt(${G} * kl) * uTime;
  vec2 e = vec2(cos(w), sin(w));
  // exp(-iwt) on h0(k) makes waves travel along +k, the way the wind blows.
  vec2 h = mul(h0.xy, vec2(e.x, -e.y)) + mul(h0.zw, e);
  vec2 ih = muli(h);
  // D = +i k/|k| h pulls points towards the crests, which makes crests sharp.
  vec2 dx = ih * k.x / kl, dz = ih * k.y / kl;
  vec2 sx = ih * k.x, sz = ih * k.y;             // slopes
  vec2 dxx = -h * k.x * k.x / kl, dzz = -h * k.y * k.y / kl, dxz = -h * k.x * k.y / kl;
  out0 = vec4(h + muli(dx), dz + muli(dxz));
  out1 = vec4(sx + muli(sz), dxx + muli(dzz));
}`;

// One radix-2 Stockham pass of the inverse transform: log2(N) along x, then along z.
const FFT = `precision highp float;
precision highp sampler2D;
uniform sampler2D uA, uB; uniform int uN, uSize; uniform bool uAlongX;
layout(location = 0) out vec4 out0; layout(location = 1) out vec4 out1;
vec4 mul2(vec2 w, vec4 v) {
  return vec4(w.x * v.x - w.y * v.y, w.x * v.y + w.y * v.x, w.x * v.z - w.y * v.w, w.x * v.w + w.y * v.z);
}
void main() {
  ivec2 p = ivec2(gl_FragCoord.xy);
  int i = uAlongX ? p.x : p.y;
  int even = (i / uSize) * (uSize / 2) + i % (uSize / 2);
  ivec2 a = uAlongX ? ivec2(even, p.y) : ivec2(p.x, even);
  ivec2 b = uAlongX ? ivec2(even + uN / 2, p.y) : ivec2(p.x, even + uN / 2);
  float t = 6.283185307 * float(i % uSize) / float(uSize);
  vec2 w = vec2(cos(t), sin(t));
  out0 = texelFetch(uA, a, 0) + mul2(w, texelFetch(uA, b, 0));
  out1 = texelFetch(uB, a, 0) + mul2(w, texelFetch(uB, b, 0));
}`;

// The maps the surface reads: displacement with foam, and slopes with stretch.
const MAPS = `precision highp float;
precision highp sampler2D;
uniform sampler2D uA, uB, uLast; uniform float uChop, uDt, uFoamAt, uFoamWidth, uFoamFade;
layout(location = 0) out vec4 out0; layout(location = 1) out vec4 out1;
void main() {
  ivec2 p = ivec2(gl_FragCoord.xy);
  vec4 a = texelFetch(uA, p, 0), b = texelFetch(uB, p, 0);
  // a = (height, Dx, Dz, Dxz)   b = (slope x, slope z, Dxx, Dzz)
  // The Jacobian falls below 1 where the surface bunches up, and below 0 where it folds.
  float j = (1.0 + uChop * b.z) * (1.0 + uChop * b.w) - uChop * uChop * a.w * a.w;
  float foam = max(texelFetch(uLast, p, 0).a * exp(-uDt * uFoamFade), clamp((uFoamAt - j) / uFoamWidth, 0.0, 1.0));
  out0 = vec4(uChop * a.y, a.x, uChop * a.z, foam);
  out1 = vec4(b.xy, uChop * b.z, uChop * b.w);
}`;

// These two go through ShaderMaterial, because three.js's tone mapping chunks write
// gl_FragColor, which a RawShaderMaterial in GLSL3 doesn't have.
const SURFACE_VERT = `uniform vec3 uCentre;
uniform sampler2D uDisp[3]; uniform vec3 uLength; uniform float uN, uCell;
out vec3 vWorld; out vec2 vXZ;
void main() {
  vec3 p = position + vec3(uCentre.x, 0.0, uCentre.z);
  vXZ = p.xz;
  // Far rings are coarse. Reading the mip level as wide as a grid cell keeps waves the
  // grid can't carry out of it, so the surface doesn't shimmer as the camera moves.
  vec3 lod = max(log2(length(position.xz) * uCell * uN / uLength), 0.0);
  p += textureLod(uDisp[0], vXZ / uLength.x, lod.x).xyz;
  p += textureLod(uDisp[1], vXZ / uLength.y, lod.y).xyz;
  p += textureLod(uDisp[2], vXZ / uLength.z, lod.z).xyz;
  vWorld = p;
  gl_Position = projectionMatrix * viewMatrix * vec4(p, 1.0);
}`;

// Colours are linear HDR. SKY must be the same function the background uses, or
// the horizon shows a seam; swap it for an environment map lookup if you have one.
// It follows the sun's height: blue by day, warm near the horizon, dark below it.
export const SKY = `
vec3 sky(vec3 d, vec3 sun) {
  float h = max(d.y, 0.0), s = max(dot(d, sun), 0.0);
  float day = smoothstep(0.05, 0.35, sun.y), light = smoothstep(-0.18, 0.08, sun.y);
  vec3 low = mix(vec3(0.66, 0.44, 0.30), vec3(0.62, 0.72, 0.82), day);
  vec3 high = mix(vec3(0.07, 0.13, 0.30), vec3(0.10, 0.25, 0.55), day);
  vec3 glow = mix(vec3(1.3, 0.55, 0.20), vec3(1.0, 0.72, 0.42), day);
  vec3 c = mix(low, high, pow(h, 0.45)) + glow * (0.25 * pow(s, 8.0) + 0.5 * pow(s, 64.0));
  return mix(vec3(0.004, 0.007, 0.016), c, light);
}`;

// The same sky behind everything, with the sun's disc. Always at the far plane.
const SKY_VERT = `out vec3 vDir;
void main() {
  vDir = position;
  gl_Position = projectionMatrix * vec4(mat3(viewMatrix) * position, 1.0);
  gl_Position.z = gl_Position.w;
}`;
const SKY_FRAG = `in vec3 vDir; uniform vec3 uSun, uSunColor;
${SKY}
void main() {
  vec3 d = normalize(vDir);
  gl_FragColor = vec4(sky(d, uSun) + uSunColor * 6.0 * smoothstep(0.99985, 0.99995, dot(d, uSun)), 1.0);
  #include <tonemapping_fragment>
  #include <colorspace_fragment>
}`;

const SURFACE_FRAG = `in vec3 vWorld; in vec2 vXZ;
uniform vec3 uSun, uSunColor, uDeep, uScatter, uLength, uSlopeVar;
uniform sampler2D uDisp[3], uSlope[3]; uniform float uN, uRoughness;
${SKY}
float hash(vec2 p) { p = fract(p * vec2(123.34, 456.21)); p += dot(p, p + 45.32); return fract(p.x * p.y); }
float noise(vec2 p) {
  vec2 i = floor(p), f = fract(p); f = f * f * (3.0 - 2.0 * f);
  return mix(mix(hash(i), hash(i + vec2(1, 0)), f.x), mix(hash(i + vec2(0, 1)), hash(i + 1.0), f.x), f.y);
}
void main() {
  vec4 s = vec4(0.0); float foam = 0.0, cross = 0.0, lost = 0.0;
  for (int c = 0; c < 3; c++) {
    vec2 uv = vXZ / uLength[c];
    vec2 px = fwidth(uv) * uN;
    // What the mips average away comes back as roughness, or far water turns to glass.
    lost += uSlopeVar[c] * clamp(log2(max(max(px.x, px.y), 1.0)) / 6.0, 0.0, 1.0);
    if (c == 0) { s += texture(uSlope[0], uv); foam += texture(uDisp[0], uv).a; }
    if (c == 1) { s += texture(uSlope[1], uv); foam += texture(uDisp[1], uv).a; }
    if (c == 2) { s += texture(uSlope[2], uv); }
  }
  // The choppy surface is stretched, so the slopes are divided by the stretch.
  vec2 g = s.xy / max(1.0 + s.zw, 0.25);
  vec3 n = normalize(vec3(-g.x, 1.0, -g.y));
  vec3 v = normalize(cameraPosition - vWorld);
  n = normalize(n + v * max(0.02 - dot(n, v), 0.0));      // no normals facing away
  float nv = max(dot(n, v), 0.02), nl = max(dot(n, uSun), 0.0);
  float a2 = uRoughness * uRoughness + 2.0 * lost;
  float fresnel = 0.02 + 0.98 * pow(1.0 - nv, 5.0) / (1.0 + 8.0 * a2);
  vec3 r = reflect(-v, n); r.y = abs(r.y);
  vec3 reflected = sky(normalize(r + vec3(0.0, a2, 0.0)), uSun);
  vec3 hv = normalize(v + uSun);
  float nh = max(dot(n, hv), 0.0), d = nh * nh * (a2 - 1.0) + 1.0;
  float spec = a2 / (3.14159 * d * d) * nl / (4.0 * max(mix(nl * nv * 2.0, nl + nv, a2), 0.05));
  // Light through the back of a wave: strongest on raised water, looking at the sun.
  float back = pow(max(dot(v, -normalize(uSun + n * 0.3)), 0.0), 4.0) * max(vWorld.y, 0.0);
  vec3 body = (uDeep + uScatter * (0.25 * nl + 0.12 * max(vWorld.y + 1.0, 0.0) + 0.6 * back)) * mix(0.03, 1.0, smoothstep(-0.1, 0.3, uSun.y));
  vec3 col = mix(body, reflected, fresnel) + uSunColor * spec * (0.02 + 0.98 * pow(1.0 - max(dot(v, hv), 0.0), 5.0));
  // Thin foam is threads around holes, thick foam nearly solid: ridged noise, warped a
  // little by the slopes so the threads stretch with the water.
  vec2 q = vXZ + g * 0.6;
  float web = abs(noise(q * 1.3) + 0.5 * noise(q * 3.1 + 7.0) - 0.75) * 1.5 + abs(noise(q * 7.0) - 0.5) * 0.9
    + 0.35 * noise(q * 23.0);
  foam = clamp(foam, 0.0, 1.0);
  float cover = smoothstep(0.0, 0.45, foam * 1.25 - web) * (0.35 + 0.6 * foam);
  col = mix(col, (0.2 + 0.28 * nl) * uSunColor * 0.5 + 0.25 * sky(vec3(0, 1, 0), uSun), cover);
  float dist = length(cameraPosition.xz - vWorld.xz);
  vec3 level = normalize(vec3(-v.x, 0.0, -v.z));
  col = mix(col, sky(level, uSun), 1.0 - exp(-pow(dist / 6000.0, 2.0)));
  gl_FragColor = vec4(col, 1.0);
  #include <tonemapping_fragment>
  #include <colorspace_fragment>
}`;

// A seeded random number generator and a pair of normal deviates from it.
function gaussians(seed) {
  let a = seed >>> 0;
  const rand = () => {
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
  return () => {
    const r = Math.sqrt(-2 * Math.log(1 - rand())), t = 2 * Math.PI * rand();
    return [r * Math.cos(t), r * Math.sin(t)];
  };
}

// How many standard deviations above the mean leaves this share above it.
function normalQuantile(share) {
  const q = Math.sqrt(-2 * Math.log(share));
  return q - (2.515517 + q * (0.802853 + q * 0.010328)) / (1 + q * (1.432788 + q * (0.189269 + q * 0.001308)));
}

/** Energy per unit of wave-vector area, m^4: its sum times dk*dk is the height variance. */
export function spectrumDensity(kx, kz, { windSpeed: U, windAngle, fetch }) {
  const k = Math.hypot(kx, kz);
  if (k < 1e-6) return 0;
  const w = Math.sqrt(G * k);
  const wp = 22 * Math.cbrt((G * G) / (U * fetch));
  const alpha = 0.076 * Math.pow((U * U) / (fetch * G), 0.22);
  const sigma = w <= wp ? 0.07 : 0.09;
  const peak = Math.pow(3.3, Math.exp(-((w - wp) ** 2) / (2 * sigma * sigma * wp * wp)));
  const S = ((alpha * G * G) / w ** 5) * Math.exp(-1.25 * (wp / w) ** 4) * peak;
  const s = w <= wp ? 9.77 * (w / wp) ** 5 : 9.77 * (w / wp) ** -2.5;
  // Stands in for the gamma function ratio that makes D add up to 1 over all
  // directions. It is within 3%.
  const norm = Math.sqrt(s + 0.3) / (2 * Math.sqrt(Math.PI));
  const D = norm * Math.pow(Math.abs(Math.cos((Math.atan2(kz, kx) - windAngle) / 2)), 2 * s);
  return (S * D * (G / (2 * w))) / k; // dw/dk = g / 2w, and 1/k for polar to cartesian
}

/** h0(k) and conj(h0(-k)) for one cascade, which owns the waves with lo <= |k| < hi. */
export function initialSpectrum(N, L, lo, hi, sea) {
  const h0 = new Float32Array(N * N * 2), out = new Float32Array(N * N * 4);
  const gauss = gaussians(sea.seed + Math.round(L * 1000));
  const dk = (2 * Math.PI) / L;
  let variance = 0, slopeVariance = 0;
  for (let j = 0; j < N; j++)
    for (let i = 0; i < N; i++) {
      const [gr, gi] = gauss();
      const nx = i < N / 2 ? i : i - N, nz = j < N / 2 ? j : j - N;
      const k = Math.hypot(nx, nz) * dk;
      // The N/2 row and column have no partner at -k, so they stay empty.
      if (k < lo || k >= hi || nx === -N / 2 || nz === -N / 2) continue;
      const P = spectrumDensity(nx * dk, nz * dk, sea) * dk * dk;
      variance += P;
      slopeVariance += k * k * P;
      const a = 0.5 * Math.sqrt(P); // half: h0(k) and h0(-k) both add to h(k)
      h0[2 * (j * N + i)] = a * gr;
      h0[2 * (j * N + i) + 1] = a * gi;
    }
  for (let j = 0; j < N; j++)
    for (let i = 0; i < N; i++) {
      const p = j * N + i, m = ((N - j) % N) * N + ((N - i) % N);
      out.set([h0[2 * p], h0[2 * p + 1], h0[2 * m], -h0[2 * m + 1]], 4 * p);
    }
  return { data: out, variance, slopeVariance };
}

export class Ocean {
  constructor(renderer, options = {}) {
    const o = { size: 256, lengths: [397, 59, 9.7], windSpeed: 12, windAngle: 0.4, fetch: 1e5, seed: 1,
      choppiness: 1.1, foamFade: 0.4, foamAmount: 1.0, roughness: 0.08, radius: 8000, segments: 384, ...options };
    if (!renderer.extensions.has('EXT_color_buffer_float')) throw new Error('Ocean needs EXT_color_buffer_float');
    renderer.extensions.has('OES_texture_float_linear');
    this.renderer = renderer;
    this.options = o;
    this.last = null;
    const N = o.size;

    const pass = (frag, uniforms) => new THREE.RawShaderMaterial({
      glslVersion: THREE.GLSL3, vertexShader: VERT, fragmentShader: frag, uniforms, depthTest: false, depthWrite: false });
    const u = (value) => ({ value });
    this.spectrum = pass(SPECTRUM, { uH0: u(null), uTime: u(0), uLength: u(1), uN: u(N) });
    this.fft = pass(FFT, { uA: u(null), uB: u(null), uN: u(N), uSize: u(2), uAlongX: u(true) });
    this.maps = pass(MAPS, { uA: u(null), uB: u(null), uLast: u(null), uChop: u(o.choppiness), uDt: u(0),
      uFoamAt: u(0), uFoamWidth: u(1), uFoamFade: u(o.foamFade) });
    // The share of a real sea that is white grows with wind speed (Monahan and
    // O'Muircheartaigh, 1980). Foam starts where the surface bunches up more than it
    // does on all but that share of the area, so it needs no tuning per sea state.
    const white = Math.min(3.84e-6 * o.windSpeed ** 3.41 * o.foamAmount, 0.3);
    this.foamLevel = normalQuantile(Math.max(white / 3, 1e-9)); // foam lasts, so less is new
    const tri = new THREE.BufferGeometry();
    tri.setAttribute('position', new THREE.Float32BufferAttribute([-1, -1, 0, 3, -1, 0, -1, 3, 0], 3));
    this.quad = new THREE.Mesh(tri, this.spectrum);
    this.quad.frustumCulled = false;
    this.quadScene = new THREE.Scene().add(this.quad);
    this.quadCamera = new THREE.Camera();

    const work = () => new THREE.WebGLRenderTarget(N, N, { count: 2, type: THREE.FloatType,
      minFilter: THREE.NearestFilter, magFilter: THREE.NearestFilter, depthBuffer: false });
    this.ping = work();
    this.pong = work();
    const result = () => new THREE.WebGLRenderTarget(N, N, { count: 2, type: THREE.HalfFloatType,
      wrapS: THREE.RepeatWrapping, wrapT: THREE.RepeatWrapping, minFilter: THREE.LinearMipmapLinearFilter,
      magFilter: THREE.LinearFilter, generateMipmaps: true, anisotropy: 8, depthBuffer: false });

    // Each wave belongs to one cascade. A cascade starts where about six of its
    // longest waves fit in its patch, so no single repeating wave stands out.
    const split = o.lengths.map((L, c) => (c === 0 ? 0 : (6 * 2 * Math.PI) / L));
    this.cascades = o.lengths.map((L, c) => {
      const hi = c + 1 < o.lengths.length ? split[c + 1] : Infinity;
      const s = initialSpectrum(N, L, split[c], hi, o);
      const h0 = new THREE.DataTexture(s.data, N, N, THREE.RGBAFormat, THREE.FloatType);
      h0.needsUpdate = true;
      return { L, h0, variance: s.variance, slopeVariance: s.slopeVariance, out: [result(), result()], now: 0 };
    });
    /** Mean height of the highest third of the waves, from the spectrum. */
    this.significantHeight = 4 * Math.sqrt(this.cascades.reduce((a, c) => a + c.variance, 0));

    this.mesh = this.#surface(o);
    this.sky = this.#makeSky();
    this.cpu = null;
    this.reading = false;
  }

  #surface(o) {
    // Rings that grow with distance: every cell covers about the same angle on screen.
    const step = (2 * Math.PI) / o.segments, r0 = 0.3;
    const rings = Math.ceil(Math.log(o.radius / r0) / Math.log(1 + step));
    const pos = new Float32Array((rings + 1) * o.segments * 3), index = [];
    for (let r = 0; r <= rings; r++)
      for (let s = 0; s < o.segments; s++) {
        const radius = r === 0 ? 0 : r0 * (1 + step) ** (r - 1);
        const a = (s + (r % 2) * 0.5) * step;
        pos.set([Math.cos(a) * radius, 0, Math.sin(a) * radius], 3 * (r * o.segments + s));
        if (r < rings) {
          const s1 = (s + 1) % o.segments, a0 = r * o.segments, b0 = a0 + o.segments;
          index.push(a0 + s, a0 + s1, b0 + s, a0 + s1, b0 + s1, b0 + s);
        }
      }
    const g = new THREE.BufferGeometry();
    g.setAttribute('position', new THREE.BufferAttribute(pos, 3));
    g.setIndex(index);
    const u = (value) => ({ value });
    const mat = new THREE.ShaderMaterial({ vertexShader: SURFACE_VERT, fragmentShader: SURFACE_FRAG, side: THREE.DoubleSide, uniforms: {
        uCentre: u(new THREE.Vector3()), uDisp: u([]), uSlope: u([]), uN: u(o.size), uCell: u(step),
        uLength: u(new THREE.Vector3(...o.lengths)),
        uSlopeVar: u(new THREE.Vector3(...this.cascades.map((c) => c.slopeVariance))),
        uSun: u(new THREE.Vector3(0.5, 0.35, -0.8).normalize()), uSunColor: u(new THREE.Color(5, 4.4, 3.6)),
        uDeep: u(new THREE.Color(0.004, 0.022, 0.035)), uScatter: u(new THREE.Color(0.02, 0.11, 0.1)),
        uRoughness: u(o.roughness) } });
    const mesh = new THREE.Mesh(g, mat);
    mesh.frustumCulled = false; // the shader moves it, so its bounds are wrong
    return mesh;
  }

  #makeSky() {
    const { uSun, uSunColor } = this.mesh.material.uniforms;
    const mesh = new THREE.Mesh(new THREE.SphereGeometry(1, 32, 16), new THREE.ShaderMaterial({
      vertexShader: SKY_VERT, fragmentShader: SKY_FRAG, side: THREE.BackSide, depthWrite: false, uniforms: { uSun, uSunColor } }));
    mesh.frustumCulled = false;
    mesh.renderOrder = -1;
    return mesh;
  }

  // `direction` points towards the sun. Low is warm, below the horizon is night.
  setSun(direction) {
    const { uSun, uSunColor } = this.mesh.material.uniforms, step = THREE.MathUtils.smoothstep;
    uSun.value.copy(direction).normalize();
    const y = uSun.value.y;
    uSunColor.value.setRGB(4.5, 2.2, 0.9).lerp(new THREE.Color(5, 4.4, 3.6), step(y, 0.05, 0.35)).multiplyScalar(step(y, -0.05, 0.05));
  }

  #draw(material, target) {
    this.quad.material = material;
    this.renderer.setRenderTarget(target);
    this.renderer.render(this.quadScene, this.quadCamera);
  }

  update(time, camera) {
    const { renderer, options: o } = this;
    const before = renderer.getRenderTarget(), autoClear = renderer.autoClear;
    renderer.autoClear = false;
    const dt = this.last === null ? 0 : Math.min(Math.max(time - this.last, 0), 0.1);
    this.last = time;
    for (const c of this.cascades) {
      this.spectrum.uniforms.uH0.value = c.h0;
      this.spectrum.uniforms.uTime.value = time;
      this.spectrum.uniforms.uLength.value = c.L;
      this.#draw(this.spectrum, this.ping);
      for (const alongX of [true, false])
        for (let size = 2; size <= o.size; size *= 2) {
          this.fft.uniforms.uA.value = this.ping.textures[0];
          this.fft.uniforms.uB.value = this.ping.textures[1];
          this.fft.uniforms.uSize.value = size;
          this.fft.uniforms.uAlongX.value = alongX;
          this.#draw(this.fft, this.pong);
          [this.ping, this.pong] = [this.pong, this.ping];
        }
      const last = c.out[c.now];
      c.now = 1 - c.now;
      this.maps.uniforms.uA.value = this.ping.textures[0];
      this.maps.uniforms.uB.value = this.ping.textures[1];
      this.maps.uniforms.uLast.value = last.textures[0];
      this.maps.uniforms.uDt.value = dt;
      const spread = o.choppiness * Math.sqrt(c.slopeVariance); // standard deviation of the Jacobian
      this.maps.uniforms.uFoamAt.value = 1 - this.foamLevel * spread;
      this.maps.uniforms.uFoamWidth.value = 0.5 * spread;
      this.#draw(this.maps, c.out[c.now]);
    }
    const u = this.mesh.material.uniforms;
    u.uDisp.value = this.cascades.map((c) => c.out[c.now].textures[0]);
    u.uSlope.value = this.cascades.map((c) => c.out[c.now].textures[1]);
    u.uCentre.value.copy(camera.position);
    renderer.setRenderTarget(before);
    renderer.autoClear = autoClear;
    this.#readBack();
  }

  // The two longer cascades, a frame or two late, for heightAt. Never readPixels
  // without the Async: it stalls the GPU.
  #readBack() {
    if (this.reading) return;
    this.reading = true;
    const N = this.options.size;
    const read = (c) => this.renderer.readRenderTargetPixelsAsync(c.out[c.now], 0, 0, N, N, new Uint16Array(N * N * 4));
    Promise.all(this.cascades.slice(0, 2).map(read)).then((maps) => { this.cpu = maps; this.reading = false; },
      () => { this.reading = false; });
  }

  #displacement(x, z, out) {
    const N = this.options.size, half = THREE.DataUtils.fromHalfFloat;
    out[0] = out[1] = out[2] = 0;
    this.cpu.forEach((map, c) => {
      const fx = (x / this.cascades[c].L) * N - 0.5, fz = (z / this.cascades[c].L) * N - 0.5;
      const ix = Math.floor(fx), iz = Math.floor(fz);
      for (let b = 0; b < 4; b++) {
        const dx = b & 1, dz = b >> 1;
        const w = (dx ? fx - ix : 1 - fx + ix) * (dz ? fz - iz : 1 - fz + iz);
        const p = 4 * ((((iz + dz) % N + N) % N) * N + (((ix + dx) % N + N) % N));
        for (let a = 0; a < 3; a++) out[a] += w * half(map[p + a]);
      }
    });
  }

  /** Water height above a world position. The choppy waves also move sideways, so
   *  this looks for the point that ended up at (x, z). */
  heightAt(x, z) {
    if (!this.cpu) return 0;
    const d = [0, 0, 0];
    let px = x, pz = z;
    for (let i = 0; i < 4; i++) {
      this.#displacement(px, pz, d);
      px = x - d[0];
      pz = z - d[2];
    }
    this.#displacement(px, pz, d);
    return d[1];
  }

  dispose() {
    for (const c of this.cascades) { c.h0.dispose(); c.out.forEach((t) => t.dispose()); }
    for (const x of [this.ping, this.pong, this.spectrum, this.fft, this.maps, this.quad.geometry,
      this.mesh.geometry, this.mesh.material, this.sky.geometry, this.sky.material]) x.dispose();
  }
}
