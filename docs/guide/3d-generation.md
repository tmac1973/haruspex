---
title: 3D models from pictures
description: Make a textured 3D model from a picture with TRELLIS.2, rig it with SkinTokens, test how it bends and animate it (Settings → 3D generation), and what makes a good picture.
---

# 3D models from pictures

In the Code tab, Haruspex can have a llama-toolchest server turn a picture into a textured 3D model (`generate_3d_model`) and give a model a skeleton (`rig_3d_model`). Both are off until you add a model in Settings → 3D generation.

To have the agent write a model as code instead, see the `3d-helper` page.

## Turn it on

You need a llama-toolchest server with a 3D instance, such as TRELLIS.2, and for skeletons a rigging instance, such as SkinTokens. Instances are added in llama-toolchest.

Open Settings → 3D generation. It has two lists: **3D models** and **Rigging models**. Press **Add model** under one. If your chat model comes from a toolchest, its address and key are filled in; otherwise enter the **Server address** (`http://host:3000`) and an **API key** from Settings → API keys. Press **Probe**, then choose the **Model**. With only one, it is chosen for you. A stopped instance starts on first use.

With two or more models in a list, the first whose server answers is used. The agent can also name one.

Turn on Settings → Code → Helpers → 3D as well, so the agent can look at each model and set its size (see `3d-helper`).

## Make a model

Ask in a Code session: "turn art/orc.png into a 3D model in assets/models/orc.glb". The picture can be a file in the project, one you attach, or one the agent makes first with an image model (see `images`).

You can ask for:

- **A triangle limit**: 1,000 to 500,000. The default is 15,000, for a game character. Small props need 5,000 or less.
- **More or less detail**: resolution 512, 1024 (the default) or 1536. 512 is several times faster, for a first try.
- **A texture size**: 512 to 4096 px, 1024 by default. Larger ones make much larger files.
- **No normal map**: one is added by default, for bumps the triangles can't show.
- **Another seed**, for another version from the same picture.

It takes from half a minute to half an hour, depending on the graphics card, the resolution and the object. The step shows your place in the queue, then what is being done. Stopping the turn cancels it.

## Go from words to a moving character: image-to-3d

With no picture yet, describe what you want: "make an ogre blacksmith with a big hammer for this game, with a wave". The `image-to-3d` skill takes the agent through the whole way: it draws the picture (with an image model, see `images`), makes the model, sets its size, rigs it, tests how it bends and, if you ask, adds clips. It makes the hammer as a model of its own.

It loads when a request matches or the agent first uses one of the 3D tools, as Settings → Skills → When the model uses skills allows. Type `/image-to-3d` to run it yourself. It is offered in the Code tab once a model is on under **3D models**.

## Choose a good picture

- One object, all of it in view, on a plain background.
- For a character: standing straight in a T-pose, arms level with the shoulders, legs apart. Hanging arms get joined to the chest.
- No weapons or other held items on a character. They don't rig well. Make each one as a model of its own.

## Check the model

The model comes back about 1 m in its largest direction, with its middle at the origin. Ask the agent to check it with `check_3d`, which can set the height in metres, put the feet on the floor and name the parts. Do this before rigging. To look at it yourself, open the `.glb` (see `viewers`).

## Give it a skeleton

Ask: "rig assets/models/orc.glb for Godot". The agent writes a new file with bones and skin weights, and leaves the old one. It takes under a minute.

On a human-like figure the main bones get **Mixamo** names, or **Godot** names if you ask; finger bones are numbered. Any other figure's bones are `bone_0`, `bone_1` and so on. If the skeleton is wrong, ask for another seed. For Godot, the `image-to-3d` skill also knows the import settings that let several characters share a clip.

## See how it bends

Ask: "check how orc-rigged.glb bends". With `bend: true`, `check_3d` draws a human-like model in eight poses, such as arms raised (or lowered, for a T-pose), sitting and twisted, and marks skin that stretches too far in red. The report names the bones on each side of it, and lists all the model's bones. Any other skeleton has its biggest joints turned one at a time. It also says when left and right are swapped, or when some of the model follows no bone.

Skin that pulls at the armpits usually means the arms hung in the picture. Use one with the arms level with the shoulders. For anything else, try another seed.

## Animate it

Ask for a clip: "make the orc wave, in orc-waving.glb". The agent writes an animation module, a `.js` file, and `check_3d` adds its clips to a copy of the `.glb` and checks how they move. The mesh and textures stay as they are.

## Work in the background

Ask for it "in the background" and the agent carries on. The job gets a card with its progress and **Cancel**, and the agent hears when the file is written. If Haruspex closes first, the task fails; ask again.

## What it doesn't do

- It works only in the Code tab, and not in sessions that only read, or in subtasks.
- It makes no model from text alone: it needs a picture.
- `rig_3d_model` adds no animations: a rigged model stands still until a clip moves its bones.
- It works only on llama-toolchest. The finished job is deleted from the server; the file in your project is the only copy.
- It doesn't rig a model that already has a skeleton or animations, or one that is compressed (Draco, meshopt, KTX2).
- The 3D models job doesn't use it (see `3d-models`).
