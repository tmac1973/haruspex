// FFT ocean in plain WebGL2, with no library: only webgl2.js beside it. Method: Tessendorf,
// "Simulating Ocean Water" (SIGGRAPH course notes, 2001); spectrum: JONSWAP (Hasselmann et al.,
// 1973). The same waves as ocean.js.
//
//   const ocean = new Ocean(world, { windSpeed: 12 });
//   ocean.setSun(towardsTheSun);           // the sky and the light on the water follow it
//   each frame:  ocean.update(seconds);
//                world.render(null, (matrices) => ocean.draw(matrices));
//   floating things:  y = ocean.heightAt(x, z);
//
// Units: metres, seconds, radians. y is up; the calm surface is y = 0.
import { FINISH, PASS, mat4, mesh, normalize, pass, program, readLater, target, texture } from './webgl2.js';

const G = 9.81;

// h(k,t) from h0, and the seven other fields derived from it. Each field is real
// in space, so two go in one complex number: (A + iB) comes back as (A, B).
const SPECTRUM = `uniform sampler2D uH0; uniform float uTime, uLength; uniform int uN;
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
const FFT = `uniform sampler2D uA, uB; uniform int uN, uSize; uniform bool uAlongX;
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
const MAPS = `uniform sampler2D uA, uB, uLast; uniform float uChop, uDt, uFoamAt, uFoamWidth, uFoamFade;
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

const SURFACE_VERT = `in vec3 position; uniform mat4 uViewProj; uniform vec3 uCentre;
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
  gl_Position = uViewProj * vec4(p, 1.0);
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
const SKY_VERT = `in vec3 position; uniform mat4 uInvViewProj; uniform vec3 uCamera; out vec3 vDir;
void main() {
  vec4 far = uInvViewProj * vec4(position.xy, 1.0, 1.0);
  vDir = far.xyz / far.w - uCamera;
  gl_Position = vec4(position.xy, 1.0, 1.0);
}`;
const SKY_FRAG = `in vec3 vDir; out vec4 outColor; uniform vec3 uSun, uSunColor;
${SKY}
${FINISH}
void main() {
  vec3 d = normalize(vDir);
  outColor = vec4(finish(sky(d, uSun) + uSunColor * 6.0 * smoothstep(0.99985, 0.99995, dot(d, uSun))), 1.0);
}`;

const SURFACE_FRAG = `in vec3 vWorld; in vec2 vXZ; out vec4 outColor; uniform vec3 uCamera;
uniform vec3 uSun, uSunColor, uDeep, uScatter, uLength, uSlopeVar;
uniform sampler2D uDisp[3], uSlope[3]; uniform float uN, uRoughness;
${SKY}
${FINISH}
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
  vec3 v = normalize(uCamera - vWorld);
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
  float dist = length(uCamera.xz - vWorld.xz);
  vec3 level = normalize(vec3(-v.x, 0.0, -v.z));
  col = mix(col, sky(level, uSun), 1.0 - exp(-pow(dist / 6000.0, 2.0)));
  outColor = vec4(finish(col), 1.0);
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
function spectrumDensity(kx, kz, { windSpeed: U, windAngle, fetch }) {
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
function initialSpectrum(N, L, lo, hi, sea) {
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
  constructor(world, options = {}) {
    const o = { size: 256, lengths: [397, 59, 9.7], windSpeed: 12, windAngle: 0.4, fetch: 1e5, seed: 1,
      choppiness: 1.1, foamFade: 0.4, foamAmount: 1.0, roughness: 0.08, radius: 8000, segments: 384, ...options };
    const gl = (this.gl = world.gl), N = o.size;
    this.world = world;
    this.options = o;
    this.last = null;
    this.spectrum = program(gl, PASS, SPECTRUM);
    this.fft = program(gl, PASS, FFT);
    this.maps = program(gl, PASS, MAPS);
    this.surface = program(gl, SURFACE_VERT, SURFACE_FRAG);
    this.sky = program(gl, SKY_VERT, SKY_FRAG);
    // The share of a real sea that is white grows with wind speed (Monahan and
    // O'Muircheartaigh, 1980). Foam starts where the surface bunches up more than it
    // does on all but that share of the area, so it needs no tuning per sea state.
    const white = Math.min(3.84e-6 * o.windSpeed ** 3.41 * o.foamAmount, 0.3);
    this.foamLevel = normalQuantile(Math.max(white / 3, 1e-9)); // foam lasts, so less is new

    const work = () => target(gl, N, N, [0, 1].map(() => texture(gl, 'RGBA32F', N, N)));
    this.ping = work();
    this.pong = work();
    const result = () => target(gl, N, N, [0, 1].map(() => texture(gl, 'RGBA16F', N, N, { linear: true, repeat: true, mipmaps: true })));
    // Each wave belongs to one cascade. A cascade starts where about six of its
    // longest waves fit in its patch, so no single repeating wave stands out.
    const split = o.lengths.map((L, c) => (c === 0 ? 0 : (6 * 2 * Math.PI) / L));
    this.cascades = o.lengths.map((L, c) => {
      const s = initialSpectrum(N, L, split[c], split[c + 1] ?? Infinity, o);
      const out = [result(), result()];
      return { L, h0: texture(gl, 'RGBA32F', N, N, { data: s.data }), variance: s.variance, slopeVariance: s.slopeVariance, out, now: 0 };
    });
    /** Mean height of the highest third of the waves, from the spectrum. */
    this.significantHeight = 4 * Math.sqrt(this.cascades.reduce((a, c) => a + c.variance, 0));
    this.cpu = null;
    this.reading = false;
    this.#rings(o);
    this.setSun([0.5, 0.35, -0.8]);
  }

  // Rings that grow with distance: every cell covers about the same angle on screen.
  #rings(o) {
    const step = (this.step = (2 * Math.PI) / o.segments), r0 = 0.3;
    const rings = Math.ceil(Math.log(o.radius / r0) / Math.log(1 + step));
    const positions = new Float32Array((rings + 1) * o.segments * 3), indices = [];
    for (let r = 0; r <= rings; r++)
      for (let s = 0; s < o.segments; s++) {
        const radius = r === 0 ? 0 : r0 * (1 + step) ** (r - 1), a = (s + (r % 2) * 0.5) * step;
        positions.set([Math.cos(a) * radius, 0, Math.sin(a) * radius], 3 * (r * o.segments + s));
        if (r < rings) {
          const s1 = (s + 1) % o.segments, a0 = r * o.segments, b0 = a0 + o.segments;
          indices.push(a0 + s, a0 + s1, b0 + s, a0 + s1, b0 + s1, b0 + s);
        }
      }
    this.mesh = mesh(this.gl, { positions, indices });
  }

  // `direction` points towards the sun. Low is warm, below the horizon is night.
  setSun(direction) {
    const sun = normalize(direction), step = (a, b) => { const t = Math.min(Math.max((sun[1] - a) / (b - a), 0), 1); return t * t * (3 - 2 * t); };
    const day = step(0.05, 0.35), light = step(-0.05, 0.05);
    this.light = { uSun: sun, uSunColor: [[4.5, 5], [2.2, 4.4], [0.9, 3.6]].map(([low, high]) => (low + (high - low) * day) * light) };
  }

  /** Moves the waves on. Call it each frame, before draw(). */
  update(time) {
    const { gl, options: o } = this, N = o.size;
    const dt = this.last === null ? 0 : Math.min(Math.max(time - this.last, 0), 0.1);
    this.last = time;
    for (const c of this.cascades) {
      pass(gl, this.spectrum, this.ping, { uH0: c.h0, uTime: time, uLength: c.L, uN: N });
      for (const alongX of [true, false])
        for (let size = 2; size <= N; size *= 2) {
          pass(gl, this.fft, this.pong, { uA: this.ping.textures[0], uB: this.ping.textures[1], uN: N, uSize: size, uAlongX: alongX });
          [this.ping, this.pong] = [this.pong, this.ping];
        }
      const last = c.out[c.now], spread = o.choppiness * Math.sqrt(c.slopeVariance); // standard deviation of the Jacobian
      c.now = 1 - c.now;
      pass(gl, this.maps, c.out[c.now], { uA: this.ping.textures[0], uB: this.ping.textures[1], uLast: last.textures[0], uChop: o.choppiness,
        uDt: dt, uFoamAt: 1 - this.foamLevel * spread, uFoamWidth: 0.5 * spread, uFoamFade: o.foamFade });
      for (const t of c.out[c.now].textures) { gl.bindTexture(t.target, t.id); gl.generateMipmap(t.target); }
    }
    this.#readBack();
  }

  /** Draws the sky and the sea, in the middle of world.render(). */
  draw({ viewProj }) {
    const { gl, options: o, cascades } = this, at = this.world.camera.position, maps = (i) => cascades.map((c) => c.out[c.now].textures[i]);
    gl.depthMask(false);
    this.sky.set({ ...this.light, uInvViewProj: mat4.invert(viewProj), uCamera: at });
    gl.triangle.draw();
    gl.depthMask(true);
    this.surface.set({ ...this.light, uViewProj: viewProj, uCamera: at, uCentre: at, uDisp: maps(0), uSlope: maps(1), uN: o.size, uCell: this.step,
      uLength: o.lengths, uSlopeVar: cascades.map((c) => c.slopeVariance), uRoughness: o.roughness, uDeep: [0.004, 0.022, 0.035], uScatter: [0.02, 0.11, 0.1] });
    this.mesh.draw();
  }

  // The two longer cascades, a frame or two late, for heightAt.
  #readBack() {
    if (this.reading) return;
    this.reading = true;
    Promise.all(this.cascades.slice(0, 2).map((c) => readLater(this.gl, c.out[c.now]))).then((maps) => { this.cpu = maps; this.reading = false; });
  }

  #displacement(x, z, out) {
    const N = this.options.size;
    out[0] = out[1] = out[2] = 0;
    this.cpu.forEach((map, c) => {
      const fx = (x / this.cascades[c].L) * N - 0.5, fz = (z / this.cascades[c].L) * N - 0.5;
      const ix = Math.floor(fx), iz = Math.floor(fz);
      for (let b = 0; b < 4; b++) {
        const dx = b & 1, dz = b >> 1;
        const w = (dx ? fx - ix : 1 - fx + ix) * (dz ? fz - iz : 1 - fz + iz);
        const p = 4 * ((((iz + dz) % N + N) % N) * N + (((ix + dx) % N + N) % N));
        for (let a = 0; a < 3; a++) out[a] += w * map[p + a];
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
}
