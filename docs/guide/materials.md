---
title: Materials for 3D models
description: Smooth textures up to 1024 px for 3D models, with normal, roughness, metalness, AO, height and emissive maps — how to ask for them, the ready-made materials, and how a model uses them.
---

# Materials for 3D models

The tool that draws pixel tiles for 2D games also draws smooth textures for 3D models: soft edges, real height, and the extra pictures (maps) that make a surface catch the light like stone, metal or leather. They are drawn by code, so they tile, take about a second, and need no image model.

For tiles in a 2D game, see the `textures` page.

## Make a material

In the Code tab, or the Shell assistant with Full access, ask for something like "a rusty metal material for the crate, with normal, roughness and metalness maps, in textures/". The textures switch has to be on: see the `helpers` page.

You get one PNG for the colour and one for each map, all from the same recipe, so they line up. `rust.png` has `rust_normal.png`, `rust_roughness.png` and so on beside it.

The sizes are 128, 256, 512 and 1024 pixels; 512 is the default. A material looks the same at any of them, with finer detail at the larger ones.

## Ready-made materials

Made for 3D: bark, brushed metal, concrete, leather, marble, rusty metal and woven cloth. Every other preset on the `textures` page works too, such as cobbles, oak planks, red brick or grass, and any of them can be changed: "the leather preset, but black and more worn".

A material can hold more than one substance: bare metal under rust, glazed tiles with chalky grout, dark rock with glowing cracks.

## What each map does

- **normal**: which way each spot of the surface faces, so bumps and gaps catch the light. This does the most for how real a model looks.
- **roughness**: how shiny or dull each spot is.
- **metalness**: which spots are bare metal.
- **ao**: how much light reaches into the gaps.
- **emissive**: what gives off light, such as lava in the cracks of a rock. The recipe has to say which layer glows.
- **height**: how high each spot stands, for a game engine that moves the surface itself. A `.glb` can't hold it.

Ask only for the maps the surface needs. A flat painted wall needs none. Without a normal map, the light and shade are drawn into the colour instead, so the texture still looks raised in a game with simple lighting.

## Check how it looks

The assistant is shown the material laid 3×3 under a lamp, with a strip of its maps below, so it can tell wet stone from dry before it uses it. To change it, ask: "make the rust darker", or "less bumpy". The colour's PNG holds the recipe, so the rest stays as it was, and its maps are drawn again with it.

## Use it on a model

With the 3D helper on, the agent loads the files in the code that builds the model, and they end up inside the `.glb`. One model can have up to 16 pictures of 4 MB each. A material with all its maps is up to 7 of them, so a model with several materials needs to be sparing.

In a **3D models** job, turn on **Allow textures**: the creation model then draws its own materials, with maps where the surface isn't flat. See the `3d-models` page.

Any engine that reads PNG maps can use the files. The normal map has green pointing up, as Godot, Blender and Three.js expect; Unreal wants it flipped.

## What it doesn't do

- It draws materials that tile, not a picture painted to fit one model: no faces, labels or wear only on a model's own edges.
- A material with maps comes in 1 or 2 variants; without maps, up to 8.
- Transition sets and the check for sprites are for pixel tiles.
- The Asset generation job draws pixel tiles only.
