import { describe, expect, it } from 'vitest';
import { commandReasons } from '#lib/delegates/approvalRouter.ts';

describe('commandReasons', () => {
	it("lists core's reasons, naming a reach into the app apart from a risky command", () => {
		const request = {
			detail: 'rm -rf ~/.local/share/com.haruspex.app',
			payload: {
				command: 'rm -rf ~/.local/share/com.haruspex.app',
				reasons: ["touches Haruspex's data directory", 'looks destructive or hard to undo']
			}
		};
		expect(commandReasons(request)).toEqual([
			{ label: 'outside the project', description: "touches Haruspex's data directory" },
			{ label: 'risky command', description: 'looks destructive or hard to undo' }
		]);
	});

	it('gives none for a request without them', () => {
		expect(commandReasons({ detail: 'ls' })).toEqual([]);
		expect(commandReasons({ payload: { reasons: 'nope' } })).toEqual([]);
		expect(commandReasons({ payload: { reasons: [3, ''] } })).toEqual([]);
	});
});
