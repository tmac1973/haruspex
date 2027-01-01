---
name: graphics-techniques
description: Tested code to copy for the hard parts of real-time 3D scenes in three.js, WebGL2 and Godot 4. Water with waves (sea, lake, harbour, anything that floats), light you can see in the air (fog, mist, haze, dust, smoke, sunbeams, god rays, the beam of a lamp) and cloth that moves (flags, capes, curtains, towels, sails, sheets). Load it before you write a scene, game or demo that has any of these, even as a small part of it, and use its files instead of writing your own.
metadata:
  haruspex-mode: code
---

# Graphics techniques

Each technique here has a card and a working example for each engine. The
examples ran on a real GPU and their numbers were checked, so start from them.
Writing one of these from memory usually gives something that looks close and is
wrong in ways that are hard to find.

| The user wants | Card | Files in `examples/` |
|---|---|---|
| Sea, ocean, waves, something floating | `ocean.md` | `ocean*` |
| Fog, mist, haze, dust, god rays, light beams | `fog.md` | `fog*` |
| Cloth, flag, cape, curtain, sheet | `cloth.md` | `cloth*` |

Each technique X comes three times, each with **a complete scene**: background, sun,
camera, objects and the technique, with values that work.

| | Technique | Complete scene |
|---|---|---|
| three.js | `X.js` | `X_scene.html` |
| Plain WebGL2, no library | `X_webgl2.js`, `webgl2.js` | `X_webgl2.html` |
| Godot 4 | `X.gd`, `.gdshader`, `.glsl` | `X_scene.gd` |

## Steps

1. **Look at the project**: the engine, how the scene is set up, and whether
   something already draws the frame (a post-processing chain, a render loop).
2. **Read the card** with `read_skill_file`. It says when the technique is the
   wrong one, what to set, and which mistakes to avoid.
3. **Copy the files with `copy_skill_files`**, in one call. Don't write them out
   again: a long shader copied by hand picks up mistakes. For the ocean, `files` is:
   - three.js: `["examples/ocean.js", "examples/ocean_scene.html"]`
   - Plain WebGL2: `["examples/webgl2.js", "examples/ocean_webgl2.js", "examples/ocean_webgl2.html"]`
   - Godot: `["examples/ocean.gd", "examples/ocean.gdshader", "examples/ocean_compute.glsl", "examples/ocean_scene.gd"]`
   - Fog and cloth: the files that start with that name. Godot needs every one of its
     `.gd`, `.gdshader` and `.glsl` files. The list at the end of this skill has them.
4. **New or empty project: run the scene file unchanged first.** You then have a
   picture that works, and its code shows the property names, so you don't have to
   look them up.
   - three.js: `mv ocean_scene.html index.html`, and fix the path in its import map.
   - Plain WebGL2: `mv ocean_webgl2.html index.html`. `webgl2.js` has the shapes,
     camera, sun and shadows: its top comment shows how to add things.
   - Godot: attach `ocean_scene.gd` to the root node in the main `.tscn`, then run
     `godot --headless --path . --import` once, or the new classes aren't known.

   Then edit that file into what the user asked, one thing at a time: first the
   camera and the objects, then the light. Look at a picture after each.

   **Existing project**: call the technique from the project's own code, as the
   comment at the top of the example shows, and take the values from the scene file.

   Set the options the card lists rather than editing the shader. Change the
   example only for what the user asked and the options don't cover.
5. **Check it runs**, then tune how it looks:
   - Web: no errors in the console. A shader that fails to compile leaves a
     black or empty picture and one error there. Look at a screenshot if you can.
   - Godot: `godot --headless --path . --import` reports script and shader
     errors. It has no GPU, so compute shaders don't run in it.
   - Look at two moments in time. Something that should move must move.
6. **Tell the user** which technique it is, what it costs, and which two or
   three settings change the look most.

If the technique the user wants has no card, say so, then do it your own way.

## Rules for all of them

- Work in metres, seconds and linear colour. Tone mapping and the conversion to
  sRGB happen once, at the very end.
- Drive motion with elapsed time, never with a frame count.
- Web: serve the page over HTTP. Modules don't load from `file://`.
- three.js: a pass that draws into its own target must put the renderer's target
  back. The examples do.
- Keep the credits at the top of the example files. They name the papers.
