# A rigged model in Godot

Rig with `bone_names: "godot"`. Save the `.glb` in the project, then import it:
`godot --headless --path . --import`.

Its own clips come with it, in an `AnimationPlayer`. Nothing else is needed for
them. Put a held item under a `BoneAttachment3D` on the skeleton, with
`bone_name = "RightHand"`, then set the item's position and turn.

## One clip on several characters

Each character needs a bone map, which gives all of them the same rest pose.
Without one, another model's clip twists the limbs.
Do this before placing held items: the map also turns the hand bone's axes, so an
item placed earlier points another way.

1. Make the map once, with a script run by
   `godot --headless --path . -s make_bone_map.gd`:

```gdscript
extends SceneTree

func _init():
	var map = BoneMap.new()
	map.profile = SkeletonProfileHumanoid.new()
	for bone in ["Hips", "Spine", "Chest", "UpperChest", "Neck", "Head"]:
		map.set_skeleton_bone_name(bone, bone)
	for side in ["Left", "Right"]:
		for part in ["Shoulder", "UpperArm", "LowerArm", "Hand",
				"UpperLeg", "LowerLeg", "Foot", "Toes"]:
			map.set_skeleton_bone_name(side + part, side + part)
	ResourceSaver.save(map, "res://bone_map.tres")
	quit()
```

2. In each model's `.glb.import`, replace the line `_subresources={}`:

```
_subresources={"nodes":{"PATH:Skeleton3D":{"retarget/bone_map":Resource("res://bone_map.tres")}}}
```

3. Import again. The skeleton is now called `GeneralSkeleton`. Give another
   character the clips with
   `player.add_animation_library("", other_player.get_animation_library(""))`,
   on an `AnimationPlayer` that is a child of its root.

**A model that stands with its arms down** puts them behind its back in a clip
made for a T-pose. Turn on Fix Silhouette for that model only, and leave out the
feet, toes, neck and head, or it tips them back:

```
_subresources={"nodes":{"PATH:Skeleton3D":{"retarget/bone_map":Resource("res://bone_map.tres"),"retarget/rest_fixer/fix_silhouette/enable":true,"retarget/rest_fixer/fix_silhouette/filter":Array[StringName]([&"LeftFoot",&"RightFoot",&"LeftToes",&"RightToes",&"Neck",&"Head"])}}}
```

Models all made from T-pose pictures shouldn't need that.

- **Mixamo names** work too. Godot turns the colon into an underscore, so map
  `LeftLowerArm` to `mixamorig_LeftForeArm`, and so on.
- Fingers are `bone_N`, which the humanoid profile doesn't know, so finger
  movement doesn't carry over to another character.
