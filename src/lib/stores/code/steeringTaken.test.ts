import { describe, expect, it, vi } from 'vitest';

vi.mock('#lib/ipc/rpc.ts', () => ({ rpc: {} }));

import { steeringTaken } from '#lib/stores/code/coreDriver.ts';
import type { CodeSessionHost } from '#lib/stores/code/types.ts';

function host(sent: string[], steps: number): CodeSessionHost {
	return {
		steeringSent: sent.map((text) => ({ text })),
		steeringDelivered: [],
		searchSteps: Array.from({ length: steps }, (_, i) => ({ id: `s${i}` }))
	} as unknown as CodeSessionHost;
}

describe('steeringTaken', () => {
	it('marks the oldest sent messages delivered after the steps so far', () => {
		const h = host(['one', 'two', 'three'], 2);
		steeringTaken(h, 2);
		expect(h.steeringDelivered).toEqual([
			{ steer: { text: 'one' }, at: 2 },
			{ steer: { text: 'two' }, at: 2 }
		]);
		expect(h.steeringSent).toEqual([{ text: 'three' }]);
	});

	it('shows what another page sent, in the order the turn took them', () => {
		const h = host(['mine', 'later'], 1);
		steeringTaken(h, 2, ['theirs', 'mine']);
		expect(h.steeringDelivered.map((d) => d.steer.text)).toEqual(['theirs', 'mine']);
		expect(h.steeringSent).toEqual([{ text: 'later' }]);
	});

	it('ignores steering this window never sent, when core does not say what it was', () => {
		const h = host([], 1);
		steeringTaken(h, 1);
		expect(h.steeringDelivered).toEqual([]);
	});
});
