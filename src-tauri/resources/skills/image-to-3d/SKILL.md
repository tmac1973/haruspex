---
name: image-to-3d
description: Make a textured 3D model (.glb) of a character, creature or prop with an image-to-3D model, from a picture the user has or one drawn first, then set its size, give it a skeleton, test how it bends and animate it if asked. Use when the user wants a detailed or realistic 3D model, or a picture turned into one. Simple low-poly shapes are quicker written as code with check_3d.
metadata:
  haruspex-mode: code
  haruspex-needs: 3d-gen
  haruspex-tools: generate_3d_model rig_3d_model
---

# From a picture to a 3D model

The order is: picture, model, clean up, skeleton, bend test, clips. Each step
builds on the one before, and a mistake is cheapest to fix in the picture, so
look at every result before the next call. Call each tool without `background`
and wait for it.

If a tool named here isn't offered, do the rest and say what was left out:
`generate_image` needs Settings → Image generation, `rig_3d_model` needs a
model under Settings → 3D generation → Rigging models, and `check_3d` needs
Settings → Code → Helpers → 3D.

## Look first

- **The engine**, and the folder it loads models from. Save there.
- **The size in metres.** Use the user's, or match the models already there.
  If nothing says, pick a sensible one and tell the user.
- **Whether it moves.** A character or creature gets a skeleton. A prop, a
  weapon or a building doesn't.

Never replace an existing file unless the user asked.

## 1. The picture

The model is made from this one picture, and what it doesn't show is guessed.
It must show:

- one object, all of it in view, seen from the front or slightly to one side;
- a plain, light background, with no ground, shadow or text;
- soft, even light, since shadows end up painted on the model.

For anything that will get a skeleton, also:

- standing straight and facing the viewer, legs apart;
- **arms stretched out level with the shoulders** (a T-pose) for anything with
  arms. Arms that hang, even at 45 degrees, get joined to the chest in the
  model, and the skin tears at the armpit when they lift;
- **empty hands**. Weapons, shields, bags and anything else held don't rig
  well. Make each as a model of its own;
- no long cloak, robe or loose hair over the limbs, unless the user wants it.

With no picture yet, draw one with `generate_image`, and save it beside the
project's art:

> Full-body character reference of <subject>, standing straight in a T-pose
> facing the viewer, both arms stretched out horizontally to the sides at
> shoulder height, empty open hands, legs apart, whole figure in frame, plain
> light grey background, soft even lighting, no shadow

Keep `shape` square, so the arms fit. Say what the character wears and what
it's made of. Don't mention a weapon at all, not even "no sword": naming it
tends to draw it.

Look at the picture and go through the list. If something is wrong, draw it
again with a clearer prompt, up to twice. For a user's own picture, say what
is likely to go wrong, and offer to fix it with `edit_image` (take the sword
out of the hand, a plain background). Don't change it without asking.

## 2. The model

Call `generate_3d_model` with the picture. `faces`: 15,000 for a character
(the default), 5,000 or less for a prop, 30,000 or more only for something seen
close up. Keep the other defaults.

It can take minutes. If the user only wants to see whether an idea works, use
`resolution: 512` first.

## 3. Clean it up

The model comes back about 1 m in its largest direction, centred on the origin
and unnamed. Call `check_3d` on it with `height`, `ground: true`, `name`, and
`out` for the clean copy. Then look at the sheet:

- Is anything missing, doubled or melted together? Is the back sensible?
- Are the arms apart from the body, and the legs from each other?
- Does it face +z, so that "front" shows its front?

If it's wrong, make it again with another `seed`, once. If it's wrong in the
same way, the picture is the cause: go back to step 1. Open and non-manifold
edges are normal for these models and need no fixing.

## 4. The skeleton

Only for something that moves. Call `rig_3d_model` on the **clean** copy, with
a new `path`. `bone_names: "godot"` for a Godot project, or else the default.

## 5. The bend test

Call `check_3d` on the rigged file with `bend: true` and look at the poses.

- A little red where clothes cross a joint is usual, and at the armpits of a
  model whose arms hang. Report it.
- Large sheets of red, a limb that doesn't move, or one that drags another
  part along: rig again with another `seed`, once. If it stays, the arms or
  legs are joined in the model, and the picture has to change.

## 6. Clips, if asked

Read `clips.md` in this skill with `read_skill_file` first. It has a tested
module to copy and the direction each turn goes. The bend test's report lists the
bones by name, so don't write a script to read them from the file.

## Held items

Make each weapon, shield or tool with steps 1 to 3, in a picture of its own,
and with no skeleton. Draw a long one upright, head at the top, so that its
height is its length. In the game, attach it to the hand bone: a
`BoneAttachment3D` in Godot, `handBone.add(item)` in three.js. Then set its
position and turn there.

For a Godot project, read `godot.md` in this skill with `read_skill_file` before
importing a rigged model, or to play one clip on several characters.

## Finish

List the files: the picture, the clean model and the rigged one, with the
height, the triangles and the bones. Say which seeds were used, what the bend
test showed, and what you'd change in the picture for a better one. Offer to
delete the files in between, but don't delete them yourself.
