/**
 * The 3D helper: `check_3d` (`#lib/agent/tools/check-3d.ts`). Its settings
 * also hold the model `delegate_3d` hands 3D work to (`delegateConfig.ts`).
 * Core runs `delegate_3d` and offers it while a model is set
 * (`code/delegate_3d.rs`).
 */
import { registerHelper } from '#lib/helpers/registry.ts';
import { parseDelegate3dConfig } from '#lib/helpers/three/delegateConfig.ts';

registerHelper({
	id: '3d',
	label: '3D',
	summary: 'Builds and renders 3D models and Three.js modules the agent writes.',
	tooltip:
		'Runs a Three.js module (exporting a .glb or inspecting native Three.js directly) or checks a .glb file, then shows the agent a six-view render, a size and parts report and checks on each animation clip, or one clip moving. That needs no model and no network; with a model under Delegate to, the agent can also hand 3D work to it.',
	tools: ['check_3d'],
	writes: true,
	settings: {
		parse: parseDelegate3dConfig,
		component: () => import('#lib/helpers/three/ThreeSettings.svelte')
	}
});
