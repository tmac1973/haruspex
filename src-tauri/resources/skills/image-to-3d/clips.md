# Clips for a rigged model

1. Copy `examples/clips.js` into the project with `copy_skill_files`. It has an
   `Idle`, a `Walk` and a `Wave`, and works with Godot and Mixamo bone names.
2. Write the poses with `kit.human`, as it does. Don't turn bones one by one.
   Always make an `Idle`: the clips that play once start and end on it.
3. Call `check_3d` with the rigged file as `path`, the module as `anim`, an
   `out`, and `clip` for each clip in turn.
4. Fix what it reports, then look at the sheet. A clean report only says that
   nothing is broken. Look for the pose itself: does the raised arm go up, does
   the hand reach the spot, and in front of the body?

Don't read or measure the `.glb` with a script. Guess a pose, look, and correct it.

## `const human = kit.human(object)`

- `human.clip(name, seconds, pose)`: a clip from `pose(u)`, with `u` from 0 to 1.
  One that plays once gets `{ from: idle(0) }` as a fourth argument, and then
  starts and ends on that pose. A loop has to end on its own first pose.
- `human.step(side, t, { stride, lift, planted })`: one foot of a walk or run in
  place. `stride` and `lift` are in leg lengths (0.62 and 0.1). `planted` is the
  share of time on the floor: 0.6, and under 0.5 for a run.
- `human.leg`, `human.arm`, `human.hand` (wrist to fingertips): lengths in metres.
  Use them for distances, so that a pose suits a short figure as well.

## A pose

A pose is a change from standing with the arms hanging, whatever the picture
showed. Every part is optional. Metres and radians; +x is the model's left, +y
up, +z its front.

- `hips: [x, y, z]` moves the hips. The feet stay planted and the knees bend, so
  lower the hips to crouch.
- `feet: { Left: { at: [x, y, z], pitch } }`: how far a foot moves from
  standing, and how far its toes tip down.
- `hands: { Right: { to: [x, y, z], by } }`: the point the wrist goes to, with
  the model standing on `[0, 0, 0]`, and how much of the way, from 0 to 1. To
  touch the floor, put the wrist `human.hand` above it. If the hand can't get
  there, the error says how far to move the hips.
- `turns: { Chest: [['x', 0.2]] }`: turns of other bones, in order: `Hips`,
  `Spine`, `Chest`, `UpperChest`, `Neck`, `Head`, and with `Left` or `Right` in
  front `Shoulder`, `UpperArm`, `LowerArm`, `Hand`. These names work on a Mixamo
  rig too.
  - **x**: negative swings an arm forward and bends an elbow (-1.5 is straight
    ahead, -2.7 overhead). Positive tips the back and head forward.
  - **y**: positive turns to the model's left.
  - **z**: lifts an arm out sideways, positive for the left, negative for the
    right.

## A figure that isn't human-like

`kit.human` refuses it. Its bones are `bone_0`, `bone_1` and so on, and
`check_3d` with `bend: true` shows which is which. They don't rest at zero and
their own axes point anywhere, so turn them about the model's axes:

```js
object.updateMatrixWorld(true);
const turned = (bone, axis, angle) => {
	const parent = bone.parent.getWorldQuaternion(new THREE.Quaternion());
	const turn = new THREE.Quaternion().setFromAxisAngle(new THREE.Vector3(...axis), angle);
	return parent.clone().invert().multiply(turn).multiply(parent).multiply(bone.quaternion);
};
```

Put `turned(bone, [1, 0, 0], angle).toArray()` for each time into a
`THREE.QuaternionKeyframeTrack` named `bone_3.quaternion`.
