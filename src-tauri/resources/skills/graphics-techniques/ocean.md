# Ocean: FFT waves

Method: Tessendorf, "Simulating Ocean Water" (2001). Thousands of waves, with
heights taken from measured sea spectra (JONSWAP), are added up by an inverse
Fourier transform on the GPU each frame.

## Is it the right one?

- **Open sea, big lake, anything seen to the horizon**: yes.
- **Pond, pool, puddle, stylised or low-poly water**: no. Add up 4 to 8 Gerstner
  waves in the vertex shader; it is 30 lines and looks fine small.
- **Waves that react to objects, or break on a beach**: not this alone. It knows
  nothing about the shore or boats. Fade its height out near land, and add foam
  there by depth.
- Godot's Compatibility renderer has no compute shaders: use Gerstner waves.

Cost: about 1 ms a frame on a fast desktop GPU at 1280×720 with the defaults
(three 256×256 patches). For a laptop or phone use `size: 128`, `segments: 192`.

## Use it: three.js

`ocean_scene.html` is a complete page to start from. The core of it:

```js
import { Ocean } from './ocean.js';
const ocean = new Ocean(renderer, { windSpeed: 12 });
ocean.setSun(sunLight.position);        // the direction towards the sun
scene.add(ocean.mesh, ocean.sky);
// each frame, before renderer.render(scene, camera):
ocean.update(seconds, camera);
buoy.position.y = ocean.heightAt(buoy.position.x, buoy.position.z);
```

- The camera's far plane must reach the horizon: 10000 or more.
- **The sky and the light follow the sun's height**: blue at 20° or more, warm at
  5 to 12°, night below the horizon. Give your DirectionalLight a matching colour.
- The water reflects the `SKY` function in `ocean.js`, and `ocean.sky` draws it.
  With another background there is a line at the horizon: change `SKY` instead.
- Use `ACESFilmicToneMapping`. The colours are brighter than 1.
- Put the sun in front of the camera but off to one side, for the bright path on
  the water. Things between the two are dark: add a `HemisphereLight`.
- **Seen from a cliff, a beach or a deck, the ground easily hides the sea.** Put its
  edge no further in front of the camera than about twice the eye height above it
  (eyes at 1.7 m: 3 m). Use light rock, and more sky light: against a low sun you
  see its shaded side, which turns black. Look at the sea alone first, then add it.
- To tilt a boat, use `floatOnSea` from the `_scene` file (`float_on_sea` in Godot).
  A boat is small in a storm seen from far away: bring the camera near.

## Use it: plain WebGL2, no library

`ocean_webgl2.html` is a complete page to start from. The sea and its options are the
same as above, with vectors as arrays:

```js
const world = new World(canvas, { shadowArea: 4 }); // from webgl2.js
const ocean = new Ocean(world, { windSpeed: 12 });
ocean.setSun(world.sun.towards);
// each frame:
ocean.update(seconds);
world.shadows();
world.render(null, (matrices) => ocean.draw(matrices)); // sky and sea, then the things
```

## Use it: Godot 4 (Forward+ or Mobile)

`ocean_scene.gd` is a complete scene to start from.

Put the three files in one folder and add a node with `ocean.gd`. Set
`wind_speed` before it enters the tree. `ocean.height_at(x, z)` is for floating
things. It uses the scene's own sky and sun, so give it a WorldEnvironment with a
sky, and a DirectionalLight3D. Set the camera's `far` to 10000 or more.

## What to set

| Setting | Effect |
|---|---|
| wind speed (m/s) | 5 calm, 12 fresh, 22 storm. Changes height, length and foam together, as a real sea does |
| fetch (m) | Open water upwind. 1e4 for a bay, 1e5 for a sea, 5e5 for an ocean swell |
| choppiness | 0 round waves, 1.1 sharp crests. Above 1.3 they fold into loops |
| foam amount | 1 is what real seas have at that wind |

To make a calmer or wilder sea, change the wind. Don't multiply the height:
steep short waves with tall heights look like jelly.

## Mistakes to avoid if you change the shader

- **Round crests and pointed troughs**: the sideways movement has the wrong sign.
- **A checkerboard of spikes**: the wave numbers are centred but the transform
  expects them wrapped. Texel i is wave i, or i - N in the upper half.
- **Waves that run backwards, or stand still**: h(k) must use both h0(k) turning
  one way and conj(h0(-k)) turning the other.
- **A visible repeating pattern**: patch sizes must not be multiples of each
  other, and each wave must be in one patch only.
- **Glittering noise far away**: detail smaller than a pixel must fade out and
  come back as roughness.
- Half floats aren't precise enough for the transform. Use them only for the
  finished maps.
