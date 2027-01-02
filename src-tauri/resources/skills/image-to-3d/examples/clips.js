// An idle, a walk and a wave for a human-like figure, rigged with Godot or Mixamo
// bone names. Change the poses and add clips; see clips.md.
export default function animate(THREE, object, kit) {
	const human = kit.human(object);
	const { leg } = human;
	const wave = (u) => Math.sin(u * 2 * Math.PI);

	const idle = (u) => ({
		hips: [0, -0.005 * leg, 0],
		turns: { Chest: [['x', 0.025 * wave(u)]], Head: [['y', 0.03 * wave(u)]] }
	});
	const walk = (u) => {
		const swing = 0.4 * Math.cos(2 * Math.PI * u);
		return {
			// A stride needs the hips lower than standing; they rise twice per loop.
			hips: [0, -0.05 * leg + 0.015 * leg * Math.cos(4 * Math.PI * (u - 0.3)), 0],
			feet: { Left: human.step('Left', u), Right: human.step('Right', u + 0.5) },
			turns: {
				LeftUpperArm: [['x', swing]],
				RightUpperArm: [['x', -swing]],
				Hips: [['y', -0.08 * Math.cos(2 * Math.PI * u)]],
				Chest: [
					['x', 0.04],
					['y', 0.14 * Math.cos(2 * Math.PI * u)]
				]
			}
		};
	};
	const waving = (u) => ({
		...idle(0),
		turns: {
			RightUpperArm: [['x', -2.4]],
			RightLowerArm: [['x', -0.5 - 0.3 * wave(3 * u)]]
		}
	});
	return [
		human.clip('Idle', 3, idle),
		human.clip('Walk', 1.1, walk),
		human.clip('Wave', 2, waving, { from: idle(0) })
	];
}
