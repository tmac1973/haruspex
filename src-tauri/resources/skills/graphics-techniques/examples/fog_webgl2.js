// Ray-marched volumetric fog with light shafts in plain WebGL2, with no library: only webgl2.js
// beside it. Lighting: Henyey-Greenstein scattering and Beer-Lambert absorption. The sum along
// the ray: Hillaire, "Physically Based and Unified Volumetric Rendering" (SIGGRAPH 2015). The
// same fog as fog.js.
//
//   const fog = new VolumetricFog(world, { density: 0.03 });
//   each frame, instead of world.render():  world.shadows(); fog.render(seconds);
//
// world.sun lights it, and the world's shadows cut the shafts. Lamps, up to 8, light the
// fog but not the things in it:
//   lamps: [{ position: [0, 3, 0], color: [20, 15, 9], range: 20 }]
//   with `towards: [0, -1, 0], angle: 0.5` (radians, half of the cone) it is a spot light.
//
// Units: metres. Density is per metre: 0.02 is a light haze, 0.1 is thick.
import { FINISH, PASS, mat4, normalize, pass, program, readLater, target, texture } from './webgl2.js';

const MAX_LIGHTS = 8;

const MARCH = `in vec2 vUv;
layout(location = 0) out vec4 outFog;        // light added, share of the scene left
layout(location = 1) out vec4 outDistance;
uniform sampler2D uDepth; uniform sampler3D uNoise; uniform sampler2DShadow uShadow;
uniform mat4 uInvViewProj, uShadowMatrix; uniform vec3 uCamera, uSunDir, uSunColor, uAmbient, uWind;
uniform float uDensity, uBase, uFalloff, uRange, uTime, uNoiseScale, uNoiseAmount, uAnisotropy;
uniform bool uHasSun; uniform int uSteps, uLights;
uniform vec4 uLightPos[${MAX_LIGHTS}];       // position, range
uniform vec4 uLightColor[${MAX_LIGHTS}];     // colour, cosine of the outer cone (-1 for a point light)
uniform vec4 uLightDir[${MAX_LIGHTS}];       // direction, cosine of the inner cone

// Shares of light scattered by angle; each adds up to 1 over the sphere.
float hg(float c, float g) { return 0.0795775 * (1.0 - g * g) / pow(1.0 + g * g - 2.0 * g * c, 1.5); }
float phase(float c) { return mix(hg(c, -0.2), hg(c, uAnisotropy), 0.75); }

float density(vec3 p) {
  float d = uDensity * exp(-max(p.y - uBase, 0.0) * uFalloff);
  vec3 q = (p - uWind * uTime) * uNoiseScale;
  float n = texture(uNoise, q).r * 0.65 + texture(uNoise, q * 2.7 + 0.37).r * 0.35;
  return d * mix(1.0, smoothstep(0.3, 0.7, n) * 2.0, uNoiseAmount);
}

float sunlight(vec3 p) {
  vec4 s = uShadowMatrix * vec4(p, 1.0);
  vec3 c = s.xyz / s.w;
  if (any(lessThan(c, vec3(0.0))) || any(greaterThan(c, vec3(1.0)))) return 1.0;
  return texture(uShadow, c);                // 1 lit, 0 in shadow
}

vec3 lamps(vec3 p, vec3 dir) {
  vec3 sum = vec3(0.0);
  for (int i = 0; i < uLights; i++) {
    vec3 l = uLightPos[i].xyz - p;
    float d2 = max(dot(l, l), 0.01), d = sqrt(d2), f = d / uLightPos[i].w;
    l /= d;
    float w = clamp(1.0 - f * f * f * f, 0.0, 1.0);
    float cone = uLightColor[i].w < -0.99 ? 1.0 : smoothstep(uLightColor[i].w, uLightDir[i].w, dot(-l, uLightDir[i].xyz));
    sum += uLightColor[i].rgb * (w * w * cone / d2) * phase(dot(dir, l));
  }
  return sum;
}

void main() {
  // The nearest full-size depth, never an average: an average of near and far is a
  // distance where nothing is, and draws a halo round every edge.
  ivec2 full = textureSize(uDepth, 0);
  float z = texelFetch(uDepth, min(ivec2(vUv * vec2(full)), full - 1), 0).r;
  vec4 far = uInvViewProj * vec4(vUv * 2.0 - 1.0, z * 2.0 - 1.0, 1.0);
  vec3 ray = far.xyz / far.w - uCamera;
  float dist = length(ray);
  vec3 dir = ray / dist;
  if (z >= 1.0) dist = 1e5;                  // sky
  float end = min(dist, uRange);

  // Each pixel starts at its own offset (interleaved gradient noise, Jimenez 2014), which
  // turns banding into fine grain that the blur takes out.
  float jitter = fract(52.9829189 * fract(dot(gl_FragCoord.xy, vec2(0.06711056, 0.00583715))));
  vec3 sun = uSunColor * phase(dot(dir, uSunDir));
  vec3 light = vec3(0.0); float through = 1.0, last = 0.0, reached = 0.0, all = 1e-6;
  for (int i = 0; i < uSteps; i++) {
    float u = float(i + 1) / float(uSteps);
    float t = end * u * sqrt(u);             // shorter steps near the camera
    float dt = t - last;
    vec3 p = uCamera + dir * (last + dt * jitter);
    last = t;
    float sigma = density(p);
    vec3 s = uAmbient + lamps(p, dir);
    float lit = uHasSun ? sunlight(p) : 0.0;
    s += sun * lit;
    // Light and loss inside the step together. Adding sigma * s * dt instead makes
    // the fog's brightness depend on the number of steps.
    float keep = exp(-sigma * dt);
    light += through * s * (1.0 - keep);
    reached += through * lit * (1.0 - keep); all += through * (1.0 - keep);
    through *= keep;
    if (through < 0.005) break;
  }
  // Past the range, height fog has an exact sum, lit as if nothing cast a shadow.
  if (dist > end && through >= 0.005) {
    float y = uCamera.y + dir.y * end - uBase, k = max(abs(dir.y), 1e-3) * uFalloff * sign(dir.y + 1e-6);
    float depth = y < 0.0 && dir.y <= 0.0 ? uDensity * (dist - end)
      : uDensity * exp(-max(y, 0.0) * uFalloff) * (1.0 - exp(-clamp(k * (dist - end), -20.0, 20.0))) / k;
    float keep = exp(-max(depth, 0.0));
    light += through * (uAmbient + (uHasSun ? sun : vec3(0.0))) * (1.0 - keep);
    through *= keep;
  }
  outFog = vec4(light, through);
  outDistance = vec4(min(dist, 1e4), reached / all, 0.0, 1.0);   // y: see #measure()
}`;

const BLUR = `in vec2 vUv; uniform sampler2D uFog, uDistance; uniform ivec2 uAxis;
layout(location = 0) out vec4 outFog; layout(location = 1) out vec4 outDistance;
void main() {
  ivec2 p = ivec2(gl_FragCoord.xy), last = textureSize(uFog, 0) - 1;
  float d = texelFetch(uDistance, p, 0).r, total = 0.0;
  vec4 sum = vec4(0.0);
  for (int i = -4; i <= 4; i++) {
    ivec2 q = clamp(p + uAxis * i, ivec2(0), last);
    float w = exp(-float(i * i) / 8.0 - 12.0 * abs(texelFetch(uDistance, q, 0).r - d) / d);
    sum += texelFetch(uFog, q, 0) * w; total += w;
  }
  outFog = sum / total; outDistance = vec4(d, 0.0, 0.0, 1.0);
}`;

const COMPOSITE = `in vec2 vUv; out vec4 outColor; uniform sampler2D uScene, uDepth, uFog, uDistance; uniform mat4 uInvViewProj; uniform vec3 uCamera;
${FINISH}
void main() {
  float z = texture(uDepth, vUv).r;
  vec4 far = uInvViewProj * vec4(vUv * 2.0 - 1.0, z * 2.0 - 1.0, 1.0);
  float d = z >= 1.0 ? 1e4 : min(length(far.xyz / far.w - uCamera), 1e4);
  // The four nearest small pixels, and of those the ones at this pixel's distance.
  ivec2 size = textureSize(uFog, 0);
  vec2 at = vUv * vec2(size) - 0.5, f = fract(at);
  vec4 sum = vec4(0.0); float total = 0.0;
  for (int i = 0; i < 4; i++) {
    ivec2 o = ivec2(i & 1, i >> 1), q = clamp(ivec2(floor(at)) + o, ivec2(0), size - 1);
    float b = (o.x == 1 ? f.x : 1.0 - f.x) * (o.y == 1 ? f.y : 1.0 - f.y);
    float w = (b + 0.01) * exp(-20.0 * abs(texelFetch(uDistance, q, 0).r - d) / d) + 1e-6;
    sum += texelFetch(uFog, q, 0) * w; total += w;
  }
  vec4 fog = sum / total;
  outColor = vec4(finish(texture(uScene, vUv).rgb * fog.a + fog.rgb), 1.0);
}`;

// Smooth noise that repeats without a seam: random values on a wrapped grid.
function noiseTexture(gl, size = 32) {
  const data = new Uint8Array(size ** 3);
  let a = 1;
  for (let i = 0; i < data.length; i++) { a = (Math.imul(a, 1664525) + 1013904223) | 0; data[i] = a >>> 24; }
  return texture(gl, 'R8', size, size, { depth: size, data, linear: true, repeat: true });
}

export class VolumetricFog {
  constructor(world, options = {}) {
    const gl = (this.gl = world.gl);
    this.world = world;
    /** Change these at any time. */
    this.options = { lamps: [], density: 0.03, baseHeight: 0, falloff: 0.12, range: 120, steps: 40, scale: 0.5, anisotropy: 0.7,
      ambient: [0.1, 0.13, 0.17], noiseScale: 0.006, noiseAmount: 0.5, wind: [0.6, 0, 0.25], ...options };
    this.march = program(gl, PASS, MARCH);
    this.blur = program(gl, PASS, BLUR);
    this.composite = program(gl, PASS, COMPOSITE);
    this.noise = noiseTexture(gl);
    this.frames = 0;
    /** Measured once, on frame 60: the share of the fog in view that the sun reaches. */
    this.sunlitShare = null;
  }

  // Everything follows the canvas's size.
  #targets(w, h) {
    const { gl } = this, s = this.options.scale, small = [Math.ceil(w * s), Math.ceil(h * s)];
    for (const t of [this.scene, ...(this.small ?? [])]) if (t) { gl.deleteFramebuffer(t.id); [...t.textures, t.depth].forEach((x) => x && gl.deleteTexture(x.id)); }
    if (this.smooth) { gl.deleteFramebuffer(this.smooth.id); this.smooth.buffers.forEach((b) => gl.deleteRenderbuffer(b)); }
    // Half floats: the scene stays linear and may be brighter than 1 until the end.
    this.scene = target(gl, w, h, [texture(gl, 'RGBA16F', w, h)], texture(gl, 'DEPTH_COMPONENT32F', w, h));
    this.small = [0, 1].map(() => target(gl, ...small, [texture(gl, 'RGBA16F', ...small), texture(gl, 'RGBA32F', ...small)]));
    // Textures can't be antialiased in WebGL2, so the scene goes into these and is then copied.
    const id = gl.createFramebuffer();
    gl.bindFramebuffer(gl.FRAMEBUFFER, id);
    const buffers = [['RGBA16F', gl.COLOR_ATTACHMENT0], ['DEPTH_COMPONENT32F', gl.DEPTH_ATTACHMENT]].map(([format, place]) => {
      const b = gl.createRenderbuffer();
      gl.bindRenderbuffer(gl.RENDERBUFFER, b);
      gl.renderbufferStorageMultisample(gl.RENDERBUFFER, 4, gl[format], w, h);
      gl.framebufferRenderbuffer(gl.FRAMEBUFFER, place, gl.RENDERBUFFER, b);
      return b;
    });
    this.smooth = { id, buffers };
  }

  render(time = 0) {
    const { gl, world, options: o } = this, { width: w, height: h } = world.canvas;
    if (this.scene?.width !== w || this.scene?.height !== h) this.#targets(w, h);
    world.render(this.smooth);
    gl.bindFramebuffer(gl.READ_FRAMEBUFFER, this.smooth.id);
    gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, this.scene.id);
    gl.blitFramebuffer(0, 0, w, h, 0, 0, w, h, gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT, gl.NEAREST);

    const lamps = o.lamps.slice(0, MAX_LIGHTS), fill = (f) => Array.from({ length: MAX_LIGHTS }, (_, i) => (lamps[i] ? f(lamps[i]) : [0, 0, 0, 0])).flat();
    const view = { uDepth: this.scene.depth, uInvViewProj: mat4.invert(world.matrices().viewProj), uCamera: world.camera.position };
    pass(gl, this.march, this.small[0], { ...view, uNoise: this.noise, uShadow: world.shadowMap.depth, uShadowMatrix: world.shadowMatrix,
      uHasSun: true, uSunDir: normalize(world.sun.towards), uSunColor: world.sun.color, uAmbient: o.ambient, uWind: o.wind, uDensity: o.density,
      uBase: o.baseHeight, uFalloff: Math.max(o.falloff, 1e-4), uRange: o.range, uTime: time, uNoiseScale: o.noiseScale, uNoiseAmount: o.noiseAmount,
      uAnisotropy: o.anisotropy, uSteps: o.steps, uLights: lamps.length,
      uLightPos: fill((l) => [...l.position, l.range ?? 50]), uLightColor: fill((l) => [...l.color, l.towards ? Math.cos(l.angle) : -1]),
      uLightDir: fill((l) => (l.towards ? [...normalize(l.towards), Math.cos(l.angle * 0.7) + 1e-4] : [0, 0, 0, 0])) });
    if (++this.frames === 60 && Math.max(...world.sun.color) > 0) this.#measure();
    for (const [axis, from, to] of [[[1, 0], 0, 1], [[0, 1], 1, 0]])
      pass(gl, this.blur, this.small[to], { uFog: this.small[from].textures[0], uDistance: this.small[from].textures[1], uAxis: axis });
    pass(gl, this.composite, null, { ...view, uScene: this.scene.textures[0], uFog: this.small[0].textures[0], uDistance: this.small[0].textures[1] });
  }

  // Beams need some lit fog and some dark fog. Read right after the march: the blur draws over it.
  async #measure() {
    const px = await readLater(this.gl, this.small[0], 1);
    let sum = 0;
    for (let i = 1; i < px.length; i += 4) sum += px[i];
    const share = (this.sunlitShare = sum / (px.length / 4));
    const why = share < 0.02 ? 'Something blocks the sun almost everywhere (a roof, a ceiling, a closed wall), so there are no beams.'
      : share > 0.5 ? 'That is an even haze with faint beams or none. Clear beams need about 5 to 30%: block more of the sun.' : '';
    if (why) console.warn(`VolumetricFog: the sun reaches ${(share * 100).toFixed(0)}% of the fog in view. ${why}`);
  }
}
