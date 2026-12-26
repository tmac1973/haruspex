import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import type { InvokeRoute } from '#lib/testing/invoke.ts';

const h = vi.hoisted(() => ({
	calls: [] as [string, unknown][],
	answers: {} as Record<string, unknown>,
	desktop: true,
	picked: null as string | null
}));

vi.mock('@tauri-apps/api/core', () => ({
	isTauri: () => true,
	invoke: async (cmd: string, args?: unknown) => {
		h.calls.push([cmd, args]);
		const answer = h.answers[cmd] as InvokeRoute;
		return typeof answer === 'function'
			? answer(args as Record<string, unknown>)
			: (answer ?? null);
	}
}));
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: async () => h.picked }));
vi.mock('#lib/ipc/transport.ts', async (importOriginal) => ({
	...(await importOriginal<object>()),
	isTauriRuntime: () => h.desktop
}));

import ConversationVoiceSection from '#lib/components/settings/ConversationVoiceSection.svelte';
import type { PocketStatus } from '#lib/ipc/gen/PocketStatus.ts';
import type { SavedVoice } from '#lib/ipc/gen/SavedVoice.ts';
import { getSettings, updateSettings } from '#lib/stores/settings.ts';

const voice = (id: string): SavedVoice => ({
	id,
	name: id.toUpperCase(),
	source: 'file',
	sourcePath: null,
	fromSecs: null,
	toSecs: null,
	refText: '',
	secs: 8,
	consentedAt: 1
});
const VOICES = [voice('ann'), voice('bob')];

let status: PocketStatus;
const setting = () => getSettings().conversationVoice;
const box = () => screen.getByLabelText<HTMLSelectElement>(/Conversation voice/);
const option = (name: string) => screen.getByRole<HTMLOptionElement>('option', { name });
const pick = (value: string) => fireEvent.change(box(), { target: { value } });
const click = (name: string) => fireEvent.click(screen.getByRole('button', { name }));
const asked = (cmd: string) => h.calls.filter(([c]) => c === cmd).map(([, args]) => args);

/** The section, once it knows what this computer can do. */
async function show(voices = VOICES) {
	const shown = render(ConversationVoiceSection, { voices });
	await waitFor(() => expect(asked('pocket_tts_status')).not.toEqual([]));
	await new Promise((r) => setTimeout(r));
	return shown;
}

beforeEach(() => {
	h.calls = [];
	h.desktop = true;
	h.picked = '/home/me/model.safetensors';
	status = { unavailable: null, canCopy: true, copied: ['ann'] };
	h.answers = {
		pocket_tts_status: () => ({ ...status }),
		pocket_tts_voice_copy: (args: { id: string }) => {
			status.copied = [...status.copied, args.id];
			return null;
		},
		pocket_tts_cloning_model_add: () => {
			status.canCopy = true;
			return null;
		}
	};
	updateSettings({ conversationVoice: 'pocket:alba', conversationReadAll: false });
});

describe('Settings → Audio → Conversation voice', () => {
	it('offers the preset voices, the saved ones and the text-to-speech voice', async () => {
		await show();
		expect(box().value).toBe('pocket:alba');
		expect(Array.from(box().options, (o) => o.value)).toEqual([
			'pocket:alba',
			'pocket:anna',
			'pocket:azelma',
			'pocket:caro',
			'pocket:eponine',
			'pocket:bill',
			'pocket:charles',
			'saved:ann',
			'saved:bob',
			'kokoro'
		]);
		await pick('pocket:bill');
		expect(setting()).toBe('pocket:bill');
		await pick('kokoro');
		expect(setting()).toBe('kokoro');
		await pick('saved:ann');
		expect(setting()).toBe('saved:ann');
		expect(asked('pocket_tts_voice_copy')).toEqual([]);
	});

	it('copies a saved voice, and changes the setting only then', async () => {
		let done!: () => void;
		h.answers.pocket_tts_voice_copy = () =>
			new Promise<void>((resolve) => {
				done = () => {
					status.copied.push('bob');
					resolve();
				};
			});
		await show();
		await pick('saved:bob');
		expect(screen.getByRole('status').textContent).toContain('Copying the voice…');
		expect(setting()).toBe('pocket:alba');
		done();
		await waitFor(() => expect(setting()).toBe('saved:bob'));
		expect(box().value).toBe('saved:bob');
		expect(screen.getByRole('status').textContent).toBe('');
		expect(asked('pocket_tts_voice_copy')).toEqual([{ id: 'bob' }]);
	});

	it('sets the last voice that was chosen, however long an earlier one takes to copy', async () => {
		const done: (() => void)[] = [];
		h.answers.pocket_tts_voice_copy = ({ id }: { id: string }) =>
			new Promise<void>((resolve) => {
				done.push(() => {
					status.copied.push(id);
					resolve();
				});
			});
		status.copied = [];
		// The page is left while it copies, and shown again.
		const { unmount } = await show();
		await pick('saved:bob');
		unmount();
		await show();
		await pick('pocket:bill');
		done[0]();
		await new Promise((r) => setTimeout(r));
		expect(setting()).toBe('pocket:bill');
		expect(box().value).toBe('pocket:bill');

		// One is copied after the other, and only the last one is set.
		status.copied = [];
		await pick('saved:ann');
		await pick('saved:bob');
		expect(asked('pocket_tts_voice_copy')).toHaveLength(2);
		done[1]();
		await waitFor(() => expect(done).toHaveLength(3));
		expect(screen.getByRole('status').textContent).toContain('Copying the voice…');
		expect(setting()).toBe('pocket:bill');
		done[2]();
		await waitFor(() => expect(setting()).toBe('saved:bob'));
		expect(box().value).toBe('saved:bob');
	});

	it('sets a copied voice after the page was left, and shows it', async () => {
		let done!: () => void;
		h.answers.pocket_tts_voice_copy = () => new Promise<void>((resolve) => (done = resolve));
		const { unmount } = await show();
		await pick('saved:bob');
		unmount();
		await show();
		expect(box().value).toBe('pocket:alba');
		status.copied.push('bob');
		done();
		await waitFor(() => expect(setting()).toBe('saved:bob'));
		await waitFor(() => expect(box().value).toBe('saved:bob'));
	});

	it('forgets the voice that waits for the file when it is deleted', async () => {
		status.canCopy = false;
		const { rerender } = await show();
		await pick('saved:bob');
		expect(screen.getAllByRole('button')).toHaveLength(2);
		await rerender({ voices: [voice('ann')] });
		expect(screen.queryByRole('button')).toBeNull();
		expect(box().value).toBe('pocket:alba');
	});

	it('keeps the voice when a copy fails, and says why', async () => {
		h.answers.pocket_tts_voice_copy = () => Promise.reject('out of memory');
		await show();
		await pick('saved:bob');
		expect((await screen.findByRole('alert')).textContent).toBe('out of memory');
		expect(setting()).toBe('pocket:alba');
		expect(box().value).toBe('pocket:alba');
	});

	it('asks for Kyutai’s file first, and copies by itself once it is added', async () => {
		status.canCopy = false;
		await show();
		expect(screen.queryByRole('button')).toBeNull();
		await pick('saved:bob');
		expect(setting()).toBe('pocket:alba');
		await click('Get the file…');
		expect(asked('open_url')).toEqual([{ url: 'https://huggingface.co/kyutai/pocket-tts' }]);

		// A click on Cancel in the file dialog changes nothing.
		const path = h.picked;
		h.picked = null;
		await click('Add file…');
		h.picked = path;
		h.answers.pocket_tts_cloning_model_add = () => Promise.reject("This isn't the file.");
		await click('Add file…');
		expect((await screen.findByRole('alert')).textContent).toBe("This isn't the file.");
		expect(asked('pocket_tts_voice_copy')).toEqual([]);

		h.answers.pocket_tts_cloning_model_add = () => {
			status.canCopy = true;
			return null;
		};
		await click('Add file…');
		await waitFor(() => expect(setting()).toBe('saved:bob'));
		expect(asked('pocket_tts_cloning_model_add')).toEqual([{ path }, { path }]);
		expect(screen.queryByRole('button')).toBeNull();
		expect(screen.queryByRole('alert')).toBeNull();
	});

	it('forgets the voice that waits for the file when another one is chosen', async () => {
		status.canCopy = false;
		await show();
		await pick('saved:bob');
		await pick('pocket:anna');
		expect(setting()).toBe('pocket:anna');
		expect(screen.queryByRole('button')).toBeNull();
	});

	it('shows the default for a saved voice that is gone', async () => {
		updateSettings({ conversationVoice: 'saved:ann' });
		const { rerender } = await show();
		expect(box().value).toBe('saved:ann');
		status.copied = [];
		await rerender({ voices: [voice('bob')] });
		await waitFor(() => expect(box().value).toBe('pocket:alba'));
	});

	it('leaves only Kokoro where Pocket TTS can’t run, with the reason', async () => {
		status.unavailable = 'No AVX2.';
		await show();
		await waitFor(() => expect(box().value).toBe('kokoro'));
		expect(box().title).toBe('No AVX2.');
		for (const name of ['Alba (low voice)', 'ANN (saved voice)']) {
			expect(option(name).disabled).toBe(true);
			expect(option(name).title).toBe('No AVX2.');
		}
		expect(option('Text-to-speech voice (Kokoro)').disabled).toBe(false);
		expect(setting()).toBe('pocket:alba');
	});

	it('can’t copy in a browser without the file, and says why', async () => {
		h.desktop = false;
		status.canCopy = false;
		await show();
		expect(option('BOB (saved voice)').disabled).toBe(true);
		expect(option('BOB (saved voice)').title).toContain('in the desktop app');
		expect(option('ANN (saved voice)').disabled).toBe(false);
	});
});

it('“Read whole replies aloud” says its name, what it reads and whether it is on', async () => {
	await show();
	const all = screen.getByRole<HTMLInputElement>('checkbox', { name: 'Read whole replies aloud' });
	expect(all.checked).toBe(false);
	expect(all.title).toBe(
		"Reads tables, lists and all of what you approve, for when you can't see the screen."
	);
	await fireEvent.click(all);
	expect(all.checked).toBe(true);
	expect(getSettings().conversationReadAll).toBe(true);
});
