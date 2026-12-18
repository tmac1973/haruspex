---
title: The 3D helper
description: What check_3d does in detail — the build and animation modules it runs, its arguments, every check it makes, and the GLB, report, diff and render sheets it returns.
---

# The 3D helper

The 3D helper gives the Code tab's agent `check_3d`: the agent writes code that builds a model, and the helper runs, saves, measures and renders it. Turn it on in Settings → Code → Helpers → 3D. With a delegate model set there it also gets `delegate_3d` (see the `3d-delegate` page). See `helpers` for all helpers and `3d-models` for jobs. With the window closed it runs in a Chromium-family browser you have installed (see `tray`).

## What the agent writes

A **build module** is a `.js` or `.mjs` file. It can export `default function build(THREE, kit)`, or be a normal ES module using `import * as THREE from 'three'`, bundled Three.js addons (`RoundedBoxGeometry`, `ConvexGeometry`, `ParametricGeometry`, `BufferGeometryUtils`) and relative project imports (`./...`). It returns an `Object3D`, `{ object, animations }` or `{ scene, animations }` (or exports an `Object3D`); pass `export` for another named export. Units are metres, y is up, front faces +z, every mesh is named.

`kit` adds `mergeGeometries`, `mergeVertices`, `RoundedBoxGeometry`, `ConvexGeometry`, `ParametricGeometry`, `createNoise(seed)` → `{ noise2, noise3 }`, `random(seed)` and `texture('textures/bark.png')` (up to 8 PNGs of 4 MB each, path written in full).

An **animation module** keeps clips in its own file: `animate(THREE, object, kit)` returns an array of clips on named pivots (`Hip_L > Knee_L`). Missing-node tracks are dropped and listed.

## Arguments

| Argument | What it does |
| --- | --- |
| `path` | `.js`/`.mjs` module, or `.glb`/`.gltf` to check (required) |
| `anim` | animation module to run with the module |
| `out` | where to save the `.glb`; defaults to the module's stem |
| `glb` | `false` to inspect live Three.js directly (no `.glb`, no glTF check) |
| `export` | named function or `Object3D` export instead of `default`/`build` |
| `clip` | show that clip moving instead of the still views |
| `clips` | per clip `loop` and `airborne`, overriding the name |
| `view` | show one part close up: a mesh or pivot name, or `head` |
| `height` | scale to this many metres tall (`.glb` mode only) |
| `spec_height` | warn when over 10% off this height |
| `ground` | put feet on the floor, centred (`.glb` mode only) |
| `max_triangles` | warn above this many triangles |

Checking a `.glb` writes nothing unless `height` or `ground` asks for a copy at `out`. With `glb: false` (for Three.js games), nothing is written, glTF validation and unnamed-material warnings are skipped, and native Three.js features (`ShaderMaterial`, `Points`, `InstancedMesh` and so on) render directly.

## What it checks

Build errors and mismatched clip tracks stop the check with line and file. Otherwise:

- **Problems**: no geometry, zero size, NaN vertices.
- **Warnings**: missing normals, open one-sided or inward-facing meshes, textures over 2048 px, over `max_triangles`, off `spec_height`.
- **In a game**: over 32 draw calls when merging saves a quarter, unnamed materials (`.glb` only), front facing away from +z.
- **Parts**: floating, nearly touching (a gap under 1% of the model's size, so it looks attached), buried inside another part, or tiny outliers.
- **Watertight**: each mesh's open (boundary) and non-manifold edges.
- **glTF validation** (`.glb` only): Khronos glTF Validator errors, one line per kind.

Vertex colours outside 0–1 are clamped in a `.glb`, and counted in the report.

Each clip is sampled at 16 frames. Idle, Walk, Run, Swim and flight (Fly, Hover, Glide, Soar) loop; runs, jumps and flight may leave the floor, unless `clips` says otherwise. A walk or run plays in place, since the game moves the model; its line gives that speed. Each clip reports:

- going through the floor or the whole model leaving it, each over 1 cm;
- a clip that lasts 0 s, never moves, or has keys past its end;
- a part passing into another, or coming away from the body;
- a planted foot sliding over 3 cm;
- a looping clip that ends over 1 cm (or 2% of the height) from where it starts, changes speed at its loop point, or carries the body across the floor;
- a one-shot that doesn't start and end at the rest pose or Idle's first pose (a Die may end elsewhere);
- a walk or run whose planted feet don't move back together at one speed, like a treadmill;
- a knee or elbow bending the wrong way by over 10° (not in a wing);
- a joint turning over 90° between keys, and tracks that never move;
- as notes that never fail it: keys over 0.3 s apart (straight-line moves) and over 60 keys a second (bloat).

## What it returns

- The `.glb`, with its clips, saved at `out`.
- The report: size in metres, where the feet sit, mesh, triangle and draw-call counts, the heaviest parts, problems, warnings, materials and one line per clip. On a clean pass it is short: size, counts, warnings and clip names.
- From a file's second check in a session or job run, what changed since its last passing check: parts added, removed, moved or resized, triangles, height and clips.
- The render sheet: a 1200 × 800 image of front, right, back, left, top and three-quarter views over a labelled floor grid, height marked; "right" shows the model's left. With `view`, the same views framed on that part.
- The motion sheet, with `clip`: 8 frames from the side, 8 from the front, then all frames overlaid with trails of the parts that move most.

The agent sees the sheets only if its model reads images.

## What it doesn't do

- It can't tell whether a model looks right, only what is physically wrong.
- It doesn't decide when the agent is done.
- It remembers only each file's last check (64 files at most) until Haruspex restarts.
- It finds knees, elbows and walks by name only.
- It doesn't rig, skin, unwrap UVs or make lower-detail copies.
