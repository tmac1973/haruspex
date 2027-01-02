# Clips for a rigged model

1. Copy `examples/clips.js` into the project with `copy_skill_files`. It has an
   `Idle` and a `Wave`, for Godot bone names. Change the names for Mixamo ones.
2. Write the poses. Keep its `turned` and `clip` as they are: bones don't rest
   at zero and their own axes point anywhere, so these turn them about the
   model's axes, from the pose the model stands in.
3. Call `check_3d` with the rigged file as `path`, the module as `anim`, and an
   `out`. Then call it on that file with `clip` for each clip, and look.
4. Correct the angles by what you see, two or three times at most.

Don't read or measure the `.glb` with a script, in Python or anything else. Guess
the angles for a pose, look at the sheet, and correct them: that is quicker than
working them out. If you do need a number, such as where a hand is, have the
module `throw new Error(...)` with it, and `check_3d` shows the text.

`check_3d` with `bend: true` lists the model's bones, on the line that starts with
`Bones:`. Use those names. What they are called:

- **Godot names**: `Hips`, `Spine`, `Chest`, `UpperChest`, `Neck`, `Head`, and
  with `Left` or `Right` in front: `Shoulder`, `UpperArm`, `LowerArm`, `Hand`,
  `UpperLeg`, `LowerLeg`, `Foot`, `Toes`.
- **Mixamo names**: `Hips`, `Spine`, `Spine1`, `Spine2`, `Neck`, `Head`, and
  with `Left` or `Right` in front: `Shoulder`, `Arm`, `ForeArm`, `Hand`,
  `UpLeg`, `Leg`, `Foot`, `ToeBase`. Put `mixamorig` before each one, with no
  colon in a module: `mixamorigLeftForeArm`.
- Fingers, and every bone of a figure that isn't human-like, are `bone_0`,
  `bone_1` and so on.

## Poses

A pose gives each bone a list of turns, `['x', 0.3]`, in radians.

- **The model stands with its arms out**, so every clip has to bring them down,
  as `idle` does. If the picture had hanging arms, lower them less or not at all.
- +x is the model's left, +y up and +z its front. Think of each bone as it
  is in the T-pose: its parent's turns carry it along.
- **x**: positive tips the head and back forward, bends a knee and swings a leg
  back; negative swings a leg forward. On an upper arm it twists it.
- **y**: bends an elbow, positive for the right arm and negative for the left.
- **z**: negative lowers the left arm and positive the right one.
- A bone's turns happen in order. To raise a forearm, twist the upper arm first,
  as `wave` does, so that the elbow still bends the right way.
- Build every clip on `...idle(u)`, as `wave` does. Then the arms stay down, the
  body keeps breathing, and the clip starts and ends on the idle's pose.
