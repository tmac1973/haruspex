---
title: The 3D helper
description: What check_3d does in detail — the modules it runs, its arguments, every check it makes, and the GLB, report, diff and sheets it returns.
---

# The 3D helper

The 3D helper gives the Code tab's agent `check_3d`: it runs, saves, measures and renders the code the agent writes to build a model. Turn it on in Settings → Code → Helpers → 3D. A delegate model there adds `delegate_3d` (see `3d-delegate`). See also `3d-models`. With the window closed it runs in an installed Chromium-family browser (see `tray`).

## What the agent writes

A **build module** is a `.js` or `.mjs` file. It can export `default function build(THREE, kit)`, or be a normal ES module importing `three`, the bundled addons and project files (`./...`). It returns an `Object3D`, `{ object, animations }` or `{ scene, animations }` (or exports an `Object3D`); pass `export` for another named export. Metres, y up, front +z, every mesh named.

`kit` adds `mergeGeometries`, `mergeVertices`, `RoundedBoxGeometry`, `ConvexGeometry`, `ParametricGeometry` (bundled, with `BufferGeometryUtils`), `createNoise(seed)` → `{ noise2, noise3 }`, `random(seed)` and `texture('textures/bark.png')`: a PNG, JPEG or WebP, up to 16 of 4 MB each, path written in full. Each is an sRGB `Texture`; a data map needs `colorSpace = THREE.NoColorSpace`. To draw maps, see `materials`.

An **animation module** keeps clips in its own file: `animate(THREE, object, kit)` returns clips on named pivots (`Hip_L > Knee_L`). Tracks for missing nodes are dropped and listed. On a human-like rig, `kit.human` makes clips from poses: where the hips, feet and hands go.

## Arguments

| Argument | What it does |
| --- | --- |
| `path` | `.js`/`.mjs` module, or `.glb`/`.gltf` to check (required); a `.gltf`'s buffers and images may sit beside it |
| `anim` | animation module to run on the module's model, or on a rigged `.glb` |
| `bend` | `true` tests how a rigged model bends (see `3d-generation`) |
| `out` | where to save the `.glb`; defaults to the module's stem |
| `glb` | `false` to inspect live Three.js (no `.glb`, no glTF check) |
| `export` | named function or `Object3D` export instead of `default`/`build` |
| `clip` | show that clip moving instead of the still views |
| `clips` | per clip `loop` and `airborne`, overriding the name |
| `view` | show one part close up: a mesh or pivot name, or `head` |
| `lighting` | `studio` (default), or `model` for only the model's own lights |
| `height` | scale to this many metres tall (`.glb` mode only) |
| `spec_height` | warn when over 10% off this height |
| `ground` | put feet on the floor, centred (`.glb` mode only) |
| `name` | name unnamed parts (`.glb` mode) |
| `max_triangles` | warn above this many triangles |

Checking a `.glb` writes nothing unless `height`, `ground`, `name` or `anim` makes a copy at `out`. `glb: false` (for Three.js games) writes nothing, skips glTF validation and unnamed-material warnings, and draws `ShaderMaterial`, `Points`, `InstancedMesh` and the like as they are.

## What it checks

Build errors and mismatched clip tracks stop the check with line and file. Otherwise:

- **Problems**: no geometry, zero size, NaN vertices.
- **Warnings**: missing normals, open one-sided or inward-facing meshes, textures over 2048 px, a data map left sRGB (`glb: false`), over `max_triangles`, off `spec_height`.
- **In a game**: over 32 draw calls when merging saves a quarter, unnamed materials (`.glb`), front not facing +z.
- **Parts**: floating, nearly touching (a gap under 1% of the model's size), buried inside another part, or tiny outliers.
- **Watertight**: each mesh's open (boundary) and non-manifold edges.
- **glTF validation** (`.glb` only): Khronos glTF Validator errors.

Vertex colours outside 0–1 are clamped in a `.glb`, and counted in the report.

Each clip is sampled at 16 frames. Idle, Walk, Run, Swim and flight (Fly, Hover, Glide, Soar) loop; runs, jumps and flight may leave the floor, unless `clips` says otherwise. A walk or run plays in place; its line gives the speed the game should move it. Each clip reports:

- going through the floor or the whole model leaving it, each over 1 cm;
- a clip that lasts 0 s, never moves, or has keys past its end;
- a part passing into another, or coming away from the body;
- a planted foot sliding over 3 cm;
- a loop that ends over 1 cm (or 2% of the height) from its start, changes speed at its loop point, or carries the body across the floor;
- a one-shot that doesn't start and end at the rest pose or Idle's first pose (a Die may end elsewhere);
- a walk or run whose planted feet don't move back together at one speed;
- a knee or elbow bending the wrong way by over 10° (not in a wing);
- a joint turning over 90° between keys, and tracks that never move;
- as notes: keys over 0.3 s apart and over 60 keys a second.

## What it returns

- The `.glb` with its clips, at `out`.
- The report: size in metres, where the feet sit, mesh, triangle and draw-call counts, heaviest parts, problems, warnings, materials and maps, and a line per clip. With `view`, it starts with that part's size and triangles.
- From a file's second check in a session or job run, what changed since its last passing check: parts, triangles, height and clips.
- The render sheet: 1200 × 800, front, right, back, left, top and three-quarter views over a labelled floor grid, height marked; "right" shows the model's left. With `view`, framed on that part.
- The motion sheet, with `clip`: 8 frames from the side, 8 from the front, then all overlaid.
- The bend sheet, with `bend`: up to eight poses.

Only a model that reads images sees the sheets.

## What it doesn't do

- It can't tell whether a model looks right.
- It forgets each file's last check at a restart.
- It finds knees and elbows by name only.
- It doesn't rig, skin, unwrap UVs or make lower-detail copies. To rig, see `3d-generation`.
- It can't decode GPU-compressed textures (KTX2, DDS, Basis).
