// An idle and a wave for a human-like figure rigged with Godot bone names, standing
// in a T-pose. Keep `turned` and `clip`; change the poses. See clips.md.
export default function animate(THREE, object) {
	object.updateMatrixWorld(true);
	const AXES = { x: [1, 0, 0], y: [0, 1, 0], z: [0, 0, 1] };
	const turned = (bone, turns) => {
		const parent = bone.parent.getWorldQuaternion(new THREE.Quaternion());
		const all = new THREE.Quaternion();
		for (const [axis, angle] of turns) {
			const axisVector = new THREE.Vector3(...AXES[axis]);
			all.premultiply(new THREE.Quaternion().setFromAxisAngle(axisVector, angle));
		}
		return parent.clone().invert().multiply(all).multiply(parent).multiply(bone.quaternion);
	};
	// pose(u), with u from 0 to 1, gives each bone its turns. Every pose of a
	// clip names the same bones.
	const clip = (name, seconds, pose) => {
		const steps = Math.ceil(seconds * 10);
		const at = Array.from({ length: steps + 1 }, (_, i) => i / steps);
		const tracks = Object.keys(pose(0)).map((boneName) => {
			const bone = object.getObjectByName(boneName);
			if (!bone) throw new Error(`No bone called ${boneName}`);
			const values = at.flatMap((u) => turned(bone, pose(u)[boneName]).toArray());
			const times = at.map((u) => u * seconds);
			return new THREE.QuaternionKeyframeTrack(`${boneName}.quaternion`, times, values);
		});
		return new THREE.AnimationClip(name, seconds, tracks);
	};

	// Arms down, and a slow breath that moves everything a little.
	const idle = (u) => {
		const breath = 0.03 * Math.sin(u * 2 * Math.PI);
		return {
			LeftUpperArm: [['z', -1.1 + breath]],
			RightUpperArm: [['z', 1.1 - breath]],
			Chest: [['x', breath]]
		};
	};
	const wave = (u) => {
		const up = THREE.MathUtils.smoothstep(Math.min(u, 1 - u), 0, 0.25);
		return {
			...idle(u),
			RightUpperArm: [
				['x', -1.3 * up],
				['z', 1.1 * (1 - up)]
			],
			RightLowerArm: [['y', up * (1.2 + 0.35 * Math.sin(u * 6 * Math.PI))]]
		};
	};
	return [clip('Idle', 3, idle), clip('Wave', 2.4, wave)];
}
