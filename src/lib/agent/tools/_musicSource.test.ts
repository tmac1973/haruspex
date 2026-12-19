import { invoke } from '@tauri-apps/api/core';
import { describe, it, expect, vi, beforeEach } from 'vitest';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore({})
);

import { resolveScore } from './_musicSource';
import { invokeRouter } from '#lib/testing/invoke.ts';
import { makeToolContext } from '#lib/testing/toolContext.ts';

const WITH = 'a'.repeat(64);
const WITHOUT = 'b'.repeat(64);
const ABC = 'X:1\nK:C\nCDEF|';

beforeEach(() => {
	vi.mocked(invoke)
		.mockReset()
		.mockImplementation(
			invokeRouter({
				fs_read_bytes: (args) =>
					Array.from(
						new TextEncoder().encode(
							(args as { relPath: string }).relPath === 'tune.abc' ? ABC : ' '
						)
					),
				audio_score: (args) => ((args as { hash: string }).hash === WITH ? ABC : null),
				audio_read_bytes: () => new Uint8Array([1]).buffer
			})
		);
});

describe('resolveScore', () => {
	const folder = makeToolContext({ interactive: true, conversationId: 'c', workingDir: '/music' });

	it('reads an .abc file from the working folder', async () => {
		expect(await resolveScore('tune.abc', folder)).toEqual({ text: ABC });
		expect(await resolveScore('blank.abc', folder)).toBe('blank.abc is empty.');
		const none = makeToolContext({ interactive: true, conversationId: 'c' });
		expect(await resolveScore('tune.abc', none)).toMatch(/no working folder/);
	});

	it('takes the score kept with a song, and its length', async () => {
		const got = await resolveScore(`haruspex-audio://localhost/${WITH}`, folder, async () => 182.4);
		expect(got).toEqual({ text: ABC, seconds: 182.4 });
		expect(await resolveScore(`haruspex-audio://localhost/${WITHOUT}`, folder)).toMatch(
			/^That song has no score/
		);
	});

	it('refuses anything else', async () => {
		expect(await resolveScore('song.mp3', folder)).toMatch(/^score must be an \.abc file/);
	});
});
