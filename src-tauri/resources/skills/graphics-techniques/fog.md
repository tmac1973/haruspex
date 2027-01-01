# Volumetric fog and light shafts

Method: a ray per pixel is stepped through the fog. At each step the sun's shadow
map says whether light gets there, which is what draws the shafts. Lighting
follows Hillaire, "Physically Based and Unified Volumetric Rendering" (2015).

## Is it the right one?

- **God rays, beams through trees or windows, torch cones, mist on the ground**: yes.
- **Only "far things fade out"**: no. Use the engine's own fog (`THREE.FogExp2`,
  or Environment fog in Godot). It costs nothing.
- **Clouds seen from outside**: no, they need their own shape and lighting.

Cost in three.js: about 1 ms a frame at 1280×720 on a fast desktop GPU, at half
size with 40 steps. For a laptop use `steps: 20` and `scale: 0.33`: a third of that.

## Use it: three.js

`fog_scene.html` is a complete page to start from. The core of it:

```js
import { VolumetricFog } from './fog.js';
renderer.shadowMap.enabled = true;      // leave the type at PCFShadowMap
sun.castShadow = true;                  // a DirectionalLight
const fog = new VolumetricFog(renderer, { sun, lights: [lamp, torch] });
// each frame, INSTEAD of renderer.render(scene, camera):
fog.render(scene, camera, seconds);
// on resize, after renderer.setSize():
fog.setSize();
```

- **Shafts come from shadows.** Things must have `castShadow = true`, and the
  sun's shadow camera must cover what you see: `sun.shadow.camera.left`, `right`,
  `top`, `bottom`, `near` and `far`, with a map of 2048. Outside it, all is lit.
- **Beams are the gaps in a shadow, so block most of the sun, not some of it.**
  Clear beams need the sun to reach about 5 to 30% of the fog in view. A few
  trees or posts give a bright haze. After a second the fog measures this, puts
  it in `fog.sunlitShare`, and warns in the console when it is too little or too
  much. Fix that before you touch any other setting.
- **0% means the sun can't get in.** Look from the sun to see what is in the way:
  `renderer.render(scene, sun.shadow.camera)`. Often a ceiling is too low, or a
  window hole has a wall behind it.
- Settings that gave clear beams, with the camera at eye height facing the light,
  a dark background and ACES tone mapping:

| | sun intensity | density | falloff | ambient |
|---|---|---|---|---|
| Forest: crowns touch, one tree per 15 m², sun 35° up | 8 | 0.03 | 0.03 | 0.03 |
| Indoors: roof closed, light only through windows | 30 to 60 | 0.05 | 0.05 | 0.03 |

- Don't also set `scene.fog`. That fogs everything twice.
- `lights` takes up to 8 point and spot lights. They glow and make cones, but
  objects don't block their beams.
- It draws the scene into its own target and finishes the frame, so with an
  `EffectComposer` the fog must replace the `RenderPass`, or the `OutputPass`
  tone maps twice.
- Transparent things are drawn before the fog and get the fog of what is behind them.
- It needs the normal depth buffer: not `logarithmicDepthBuffer` or `reversedDepthBuffer`.

## Use it: plain WebGL2, no library

`fog_webgl2.html` is a complete page to start from. The fog, its options and the table
above are the same. `world.sun` lights it and `shadowArea` must cover what you see:

```js
const world = new World(canvas, { shadowArea: 45 }); // from webgl2.js
const fog = new VolumetricFog(world, { density: 0.03, falloff: 0.03, ambient: [0.03, 0.03, 0.03] });
// each frame, INSTEAD of world.render():
world.shadows();
fog.render(seconds);
```

## Use it: Godot 4

`fog_scene.gd` is a complete scene to start from.

**Forward+ has this built in. Don't write a ray marcher.** `fog.gd` holds good
settings:

```gdscript
VolumetricFogSetup.apply(world_environment.environment, 0.015)
VolumetricFogSetup.light(sun, 2.0)      # shadows on, and how much it adds
var mist := VolumetricFogSetup.ground_fog(Vector3(80, 6, 80))
mist.position = Vector3(0, 3, 0)        # the centre of the box
add_child(mist)
```

- Keep `fog_volume.gdshader` beside `fog.gd`.
- **Beams need most of the sun blocked**, as above: crowns that touch, or a closed
  roof with windows. Then these settings are enough, with a sun energy of 2 in a
  forest and 6 or more indoors, and ACES tone mapping.
- White all over: block more sun, don't add fog energy. No beams at all: look from
  the sun, with an orthogonal Camera3D that has the sun's rotation.
- Mobile and Compatibility ignore volumetric fog with no error. Check
  `rendering/renderer/rendering_method` in `project.godot` first.
- Spot and point lights work too, and cast shafts when their shadow is on.
- Fog looks blocky or flickers: raise the volume size, or shorten
  `volumetric_fog_length`.

## What to set

| Setting | Effect |
|---|---|
| density (per metre) | 0.01 haze, 0.03 mist, 0.1 thick. You see about 3 / density metres |
| anisotropy | 0 glows evenly, 0.7 glows towards the light. Above 0.85 only the sun's surroundings light up |
| falloff (per metre) | How fast it thins with height. 0.1 tall, 0.5 knee-deep |
| ambient | A colour: light from the sky inside the fog. 0 makes shaded fog black |
| noiseAmount | 0 even, 1 patchy |

## Mistakes to avoid if you change the shader

- **Brightness changes with the number of steps**: add `s * (1 - exp(-sigma * dt))`
  per step, not `s * sigma * dt`.
- **Bands**: each pixel needs its own starting offset, then a blur.
- **Halos round objects**: never average or smoothly enlarge across a depth edge.
  Shrink depth by picking one pixel, and blur and enlarge with depth weights.
- **Black picture, "mismatch between texture format and sampler type"**: three.js
  r188 reads shadow maps through `sampler2DShadow`. Code from older examples that
  unpacks depth from a colour texture doesn't work.
