# Cloth

Method: XPBD with small steps (Macklin and others, 2016 and 2019). Particles are
joined by links that are moved back to their right length. It can't explode, and
it looks the same at any frame rate.

## Is it the right one?

- **Flags, capes, curtains, sheets, sails, banners, tablecloths**: yes.
- **A flag far away, or dozens of them**: no. Bend the mesh with sine waves in
  the vertex shader, more towards the free end.
- **Tight clothes on a character**: mostly not. Skin them to the skeleton and
  simulate only the loose parts.
- **Godot, one or two small cloths that must touch physics bodies**: use the
  built-in `SoftBody3D`. The example here ignores the physics world.

Cost: three.js runs on the CPU, about 2 to 4 ms a frame for 48×48 particles, and
twice that with `selfCollision`. Stay under about 5000 particles for the whole
scene. Godot runs on the GPU, well under 1 ms for three cloths this size.

## Use it: three.js

`cloth_scene.html` is a complete page to start from. The core of it:

```js
import { Cloth } from './cloth.js';
const flag = new Cloth({ width: 2.4, height: 1.6, cols: 60, rows: 40 });
flag.place((u, v) => new THREE.Vector3(u * 2.4, 3 - v * 1.6, 0)); // u across, v down
for (let row = 0; row < flag.rows; row++) flag.pin(row * flag.cols); // the left edge
scene.add(flag.mesh);
// each frame:
flag.update(delta, { wind: new THREE.Vector3(9, 0, 2), spheres: [{ center, radius: 0.5 }], floor: 0 });
```

- `place` sets the starting shape in world space. Its distances must match
  `width` and `height`, or the cloth snaps to size on the first frame.
- Leave `cloth.mesh` at the origin. To move a cape or a curtain, move its pins:
  `cloth.pin(i, newPosition)` every frame.
- Keep the cells square: `cols / rows` close to `width / height`.
- Pass your own `material` for a texture. The mesh has UVs, v up.
- Shadow stripes on the cloth: set `light.shadow.normalBias` to about 0.02.
- Draw a ball a little smaller than its `radius`, or the cloth's flat triangles
  cut into it.
- A body is a few spheres. Boxes aren't supported: add a case beside `#sphere`
  that pushes the particle out of the nearest face.

## Use it: plain WebGL2, no library

`cloth_webgl2.html` is a complete page to start from. The solver and its options are the
same as above. `new Cloth(world, { width, height, cols, rows, color })` adds the cloth to
a `World` from `webgl2.js`. Vectors are arrays: `flag.place((u, v) => [x, y, z])`,
`wind: [9, 0, 2]`, `spheres: [{ center: [0, 1, 0], radius: 0.5 }]`. Each frame: `update`,
then `world.shadows()` and `world.render()`.

## Use it: Godot 4 (Forward+ or Mobile)

`cloth_scene.gd` is a complete scene to start from.

Put the three files in one folder. Set `size`, `cols`, `rows`, `place`, `pins`,
`wind`, `spheres` and `floor_y` before `add_child`; `wind`, `spheres` and
`pin(index, position)` also work later.

```gdscript
var flag := Cloth.new()
flag.size = Vector2(2.4, 1.6)
flag.cols = 60
flag.rows = 40
flag.place = func(u, v): return Vector3(u * 2.4, 3.0 - v * 1.6, 0.0)
flag.pins = range(0, 60 * 40, 60) # the left edge
flag.wind = Vector3(9, 0, 2)
add_child(flag)
```

Give a one-line `func` a line of its own. After a `;` the rest of the line belongs
to the lambda and never runs. Leave the node at the origin: positions are in world
space. GDScript is too slow to do this on the CPU.

## What to set

| Setting | Effect |
|---|---|
| density (kg/m²) | 0.1 silk, 0.2 cotton, 0.5 canvas. Lighter cloth flutters more |
| bend | 10 silk, 0.5 cotton, 0.01 canvas. Smaller is stiffer, but below 0.01 nothing changes |
| stretch | Leave at 1e-7. Stretchy cloth looks like rubber |
| substeps | 12. Raise it if heavy or large cloth sags |
| damping | 0.3 in air, 2 to settle quickly |

A flag droops below about 4 m/s. Give the wind a part across the flag too, about a
fifth: in wind exactly along it, it stays flat and still.

## Mistakes to avoid if you change the solver

- **Stiffness that changes with the frame rate**: simulate in fixed steps and
  keep the remainder. Never pass the frame's own delta to the solver.
- **Rubbery cloth**: take more substeps with one pass over the links each. More
  passes per step cost the same and do less.
- **Wind that only swings the cloth**: push each triangle along its normal by how
  much it faces the air. The same force on every particle makes no ripples.
- **Cloth that slides off everything**: collisions need friction.
- On the GPU, links that share a particle can't move in the same pass. Split them
  by colour: two passes for each of the six directions.
