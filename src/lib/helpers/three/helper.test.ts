import { describe, expect, it } from 'vitest';
import { helperPrompt, helpers } from '#lib/helpers/registry.ts';
import './helper';

const three = () => helpers().find((h) => h.id === '3d')!;

describe('the 3D helper', () => {
	it('owns check_3d, and has settings', () => {
		expect(three().tools).toEqual(['check_3d']);
		expect(three().settings?.parse(undefined)).toEqual({
			backend: null,
			maxRounds: 80,
			maxCostUsd: null
		});
	});

	// delegate_3d waits on its port to haruspex-core: no turn offers it, so
	// the prompt doesn't name it, whatever model Settings names for it.
	it('adds no TOOLS line of its own', () => {
		expect(
			helperPrompt(three(), { '3d': { backend: { baseUrl: 'x', modelId: 'y' } } })
		).toBeUndefined();
	});
});
