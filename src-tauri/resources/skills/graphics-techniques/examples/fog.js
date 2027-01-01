// Ray-marched volumetric fog with light shafts for three.js WebGLRenderer (WebGL2).
// Lighting: Henyey-Greenstein scattering and Beer-Lambert absorption. The sum along the
// ray: Hillaire, "Physically Based and Unified Volumetric Rendering" (SIGGRAPH 2015).
//
//   renderer.shadowMap.enabled = true;            // PCFShadowMap, the default type
//   sun.castShadow = true;                        // a DirectionalLight: its shadows cut the shafts
//   const fog = new VolumetricFog(renderer, { sun, lights: [lamp, torch] });
//   each frame, instead of renderer.render():     fog.render(scene, camera, seconds);
//   on resize, after renderer.setSize():          fog.setSize();
//
// Units: metres. Density is per metre: 0.02 is a light haze, 0.1 is thick.
import * as THREE from 'three';

const MAX_LIGHTS = 8;

const VERT = `in vec3 position; out vec2 vUv;
void main() { vUv = position.xy * 0.5 + 0.5; gl_Position = vec4(position.xy, 0.0, 1.0); }`;

const MARCH = `precision highp float;
precision highp sampler2D; precision highp sampler3D; precision highp sampler2DShadow;
in vec2 vUv;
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

const BLUR = `precision highp float; precision highp sampler2D;
in vec2 vUv; uniform sampler2D uFog, uDistance; uniform ivec2 uAxis;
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

const COMPOSITE = `in vec2 vUv; uniform sampler2D uScene, uDepth, uFog, uDistance; uniform mat4 uInvViewProj; uniform vec3 uCamera;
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
  gl_FragColor = vec4(texture(uScene, vUv).rgb * fog.a + fog.rgb, 1.0);
  #include <tonemapping_fragment>
  #include <colorspace_fragment>
}`;

// Smooth noise that repeats without a seam: random values on a wrapped grid.
function noiseTexture(size = 32) {
  const data = new Uint8Array(size ** 3);
  let a = 1;
  for (let i = 0; i < data.length; i++) { a = (Math.imul(a, 1664525) + 1013904223) | 0; data[i] = a >>> 24; }
  const t = new THREE.Data3DTexture(data, size, size, size);
  t.format = THREE.RedFormat;
  t.minFilter = t.magFilter = THREE.LinearFilter;
  t.wrapS = t.wrapT = t.wrapR = THREE.RepeatWrapping;
  t.unpackAlignment = 1;
  t.needsUpdate = true;
  return t;
}

export class VolumetricFog {
  constructor(renderer, options = {}) {
    this.renderer = renderer;
    /** Change these at any time. */
    this.options = { sun: null, lights: [], density: 0.03, baseHeight: 0, falloff: 0.12, range: 120, steps: 40,
      scale: 0.5, anisotropy: 0.7, ambient: new THREE.Color(0.10, 0.13, 0.17), noiseScale: 0.006, noiseAmount: 0.5,
      wind: new THREE.Vector3(0.6, 0, 0.25), ...options };
    const u = (value) => ({ value }), M = THREE.Matrix4, V = THREE.Vector3;
    const list = () => Array.from({ length: MAX_LIGHTS }, () => new THREE.Vector4());
    const raw = (fragmentShader, uniforms) => new THREE.RawShaderMaterial({ glslVersion: THREE.GLSL3, vertexShader: VERT,
      fragmentShader, uniforms, depthTest: false, depthWrite: false });
    this.march = raw(MARCH, { uDepth: u(null), uNoise: u(noiseTexture()), uShadow: u(null), uInvViewProj: u(new M()),
      uShadowMatrix: u(new M()), uCamera: u(new V()), uSunDir: u(new V()), uSunColor: u(new V()), uAmbient: u(null),
      uWind: u(null), uDensity: u(0), uBase: u(0), uFalloff: u(0), uRange: u(0), uTime: u(0), uNoiseScale: u(0),
      uNoiseAmount: u(0), uAnisotropy: u(0), uHasSun: u(false), uSteps: u(0), uLights: u(0),
      uLightPos: u(list()), uLightColor: u(list()), uLightDir: u(list()) });
    this.blur = raw(BLUR, { uFog: u(null), uDistance: u(null), uAxis: u(new THREE.Vector2()) });
    // ShaderMaterial, because the tone mapping chunks write gl_FragColor.
    this.composite = new THREE.ShaderMaterial({ vertexShader: VERT.replace('in vec3 position; ', ''), fragmentShader: COMPOSITE,
      depthTest: false, depthWrite: false, uniforms: { uScene: u(null), uDepth: u(null), uFog: u(null), uDistance: u(null),
        uInvViewProj: this.march.uniforms.uInvViewProj, uCamera: this.march.uniforms.uCamera } });
    // A shadow sampler needs a depth texture with a comparison even while there is no sun.
    this.noShadow = new THREE.DepthTexture(1, 1);
    this.noShadow.compareFunction = THREE.LessEqualCompare;
    this.noShadow.needsUpdate = true; // or it is never made, and nothing draws at all
    const tri = new THREE.BufferGeometry();
    tri.setAttribute('position', new THREE.Float32BufferAttribute([-1, -1, 0, 3, -1, 0, -1, 3, 0], 3));
    this.quad = new THREE.Mesh(tri, this.march);
    this.quad.frustumCulled = false;
    this.quadScene = new THREE.Scene().add(this.quad);
    this.quadCamera = new THREE.Camera();
    this.frames = 0;
    /** Measured once, on frame 60. */
    this.sunlitShare = null;
    this.setSize();
  }

  /** Match the renderer's size. Call it after renderer.setSize(). */
  setSize() {
    this.target?.dispose(); this.target?.depthTexture.dispose(); this.small?.forEach((t) => t.dispose());
    const { x: w, y: h } = this.renderer.getDrawingBufferSize(new THREE.Vector2());
    // Half floats: the scene stays linear and may be brighter than 1 until the end.
    this.target = new THREE.WebGLRenderTarget(w, h, { type: THREE.HalfFloatType, samples: 4 });
    this.target.depthTexture = new THREE.DepthTexture(w, h, THREE.FloatType);
    const s = this.options.scale;
    this.small = [0, 1].map(() => {
      const t = new THREE.WebGLRenderTarget(Math.ceil(w * s), Math.ceil(h * s), { count: 2, type: THREE.HalfFloatType,
        minFilter: THREE.NearestFilter, magFilter: THREE.NearestFilter, depthBuffer: false });
      t.textures[1].type = THREE.FloatType;
      return t;
    });
  }

  #draw(material, target) {
    this.quad.material = material;
    this.renderer.setRenderTarget(target);
    this.renderer.render(this.quadScene, this.quadCamera);
  }

  // The share of the fog in view that the sun reaches, 0 to 1: beams need some of both.
  // Read right after the march, because the blur then draws over it.
  async #measure() {
    const t = this.small[0], px = new Float32Array(t.width * t.height * 4);
    await this.renderer.readRenderTargetPixelsAsync(t, 0, 0, t.width, t.height, px, undefined, 1);
    let sum = 0;
    for (let i = 1; i < px.length; i += 4) sum += px[i];
    return sum / (px.length / 4);
  }

  render(scene, camera, time = 0) {
    const { renderer, options: o } = this, m = this.march.uniforms;
    const out = renderer.getRenderTarget();
    renderer.setRenderTarget(this.target);
    renderer.render(scene, camera);          // also draws the sun's shadow map

    m.uDepth.value = this.target.depthTexture;
    m.uCamera.value.setFromMatrixPosition(camera.matrixWorld);
    m.uInvViewProj.value.multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse).invert();
    for (const [name, value] of [['uDensity', o.density], ['uBase', o.baseHeight], ['uFalloff', Math.max(o.falloff, 1e-4)],
      ['uRange', o.range], ['uTime', time], ['uNoiseScale', o.noiseScale], ['uNoiseAmount', o.noiseAmount], ['uSteps', o.steps],
      ['uAnisotropy', o.anisotropy], ['uAmbient', o.ambient], ['uWind', o.wind]]) m[name].value = value;

    const sun = o.sun?.visible ? o.sun : null;
    m.uHasSun.value = !!sun;
    m.uShadow.value = this.noShadow;
    m.uShadowMatrix.value.makeTranslation(9, 9, 9); // outside the map, so lit
    if (sun) {
      const a = new THREE.Vector3().setFromMatrixPosition(sun.matrixWorld);
      m.uSunDir.value.copy(a).sub(new THREE.Vector3().setFromMatrixPosition(sun.target.matrixWorld)).normalize();
      m.uSunColor.value.set(sun.color.r, sun.color.g, sun.color.b).multiplyScalar(sun.intensity);
      // three.js r188 keeps shadows in a depth texture that compares as it is read
      // (sampler2DShadow). Older releases packed the depth into a colour texture.
      const depth = sun.castShadow && sun.shadow.map?.depthTexture;
      if (depth?.compareFunction) {
        m.uShadow.value = depth;
        m.uShadowMatrix.value.copy(sun.shadow.matrix);
      } else if (depth) throw new Error('VolumetricFog needs renderer.shadowMap.type = THREE.PCFShadowMap');
    }
    const lights = o.lights.filter((l) => l.visible).slice(0, MAX_LIGHTS);
    m.uLights.value = lights.length;
    lights.forEach((l, i) => {
      const p = new THREE.Vector3().setFromMatrixPosition(l.matrixWorld);
      m.uLightPos.value[i].set(p.x, p.y, p.z, l.distance || 50);
      m.uLightColor.value[i].set(l.color.r * l.intensity, l.color.g * l.intensity, l.color.b * l.intensity,
        l.isSpotLight ? Math.cos(l.angle) : -1);
      if (l.isSpotLight) {
        const d = new THREE.Vector3().setFromMatrixPosition(l.target.matrixWorld).sub(p).normalize();
        m.uLightDir.value[i].set(d.x, d.y, d.z, Math.cos(l.angle * (1 - l.penumbra)) + 1e-4);
      }
    });

    this.#draw(this.march, this.small[0]);
    if (++this.frames === 60 && sun?.castShadow) this.#measure().then((share) => {
      this.sunlitShare = share;
      const why = share < 0.02 ? 'Something blocks the sun almost everywhere (a roof, a ceiling, a closed wall), so there are no beams. Draw the scene with sun.shadow.camera to see what.'
        : share > 0.5 ? 'That is an even haze with faint beams or none. Clear beams need about 5 to 30%: block more of the sun.' : '';
      if (why) console.warn(`VolumetricFog: the sun reaches ${(share * 100).toFixed(0)}% of the fog in view. ${why}`);
    });
    for (const [x, y, from, to] of [[1, 0, 0, 1], [0, 1, 1, 0]]) {
      this.blur.uniforms.uFog.value = this.small[from].textures[0];
      this.blur.uniforms.uDistance.value = this.small[from].textures[1];
      this.blur.uniforms.uAxis.value.set(x, y);
      this.#draw(this.blur, this.small[to]);
    }
    const c = this.composite.uniforms;
    c.uScene.value = this.target.texture;
    c.uDepth.value = this.target.depthTexture;
    c.uFog.value = this.small[0].textures[0];
    c.uDistance.value = this.small[0].textures[1];
    this.#draw(this.composite, out);
  }

  dispose() {
    this.target.depthTexture.dispose();
    for (const x of [this.target, ...this.small, this.march, this.march.uniforms.uNoise.value, this.blur, this.composite,
      this.noShadow, this.quad.geometry]) x.dispose();
  }
}
