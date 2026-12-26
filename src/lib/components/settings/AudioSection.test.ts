import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/svelte';
import { getSettings, updateSettings } from '#lib/stores/settings.ts';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore({}, () => [])
);
vi.mock('@tauri-apps/api/event', async () =>
	(await import('#lib/testing/event.ts')).mockTauriEvent()
);

const offered = vi.hoisted(() => ({ conversation: false }));
vi.mock('#lib/audio/conversation/controller.svelte.ts', async (actual) => ({
	...(await actual<typeof import('#lib/audio/conversation/controller.svelte.ts')>()),
	conversationOffered: () => offered.conversation
}));

import AudioSection from '#lib/components/settings/AudioSection.svelte';

const pick = (label: RegExp) => screen.getByLabelText<HTMLSelectElement>(label);

beforeEach(() => {
	updateSettings({ speechModel: 'nano', speechLanguage: 'en' });
	offered.conversation = false;
});

describe('Settings → Audio, beside each heading', () => {
	const headings = () =>
		screen
			.getAllByRole('heading', { level: 2 })
			.map((h) => h.textContent.replace(/\s+/g, ' ').trim());

	it('says where each voice is used', () => {
		offered.conversation = true;
		render(AudioSection);
		expect(headings()).toEqual([
			'Voice Reading answers aloud',
			'Conversation voice Conversations from the mic menu',
			'Speech engine Audio files and video narration',
			'Saved voices For conversations, audio files and narration',
			'Audio Devices'
		]);
		// The words beside the heading are no part of the menu's name.
		expect(screen.getByRole('combobox', { name: 'Conversation voice' })).toBeTruthy();
	});

	it("doesn't mention conversations where there are none", () => {
		render(AudioSection);
		expect(headings()).toEqual([
			'Voice Reading answers aloud',
			'Speech engine Audio files and video narration',
			'Saved voices For audio files and narration',
			'Audio Devices'
		]);
	});
});

describe('Settings → Audio → Speech model', () => {
	it('offers the spoken language with Nano, and saves it', async () => {
		render(AudioSection);
		const language = pick(/Spoken language/);
		expect(language.value).toBe('en');
		expect(language.title).toBe('Naming the language helps with short phrases.');
		expect(language.options).toHaveLength(15);
		await fireEvent.change(language, { target: { value: 'fr' } });
		expect(getSettings().speechLanguage).toBe('fr');
		await fireEvent.change(language, { target: { value: 'auto' } });
		expect(getSettings().speechLanguage).toBe('auto');
	});

	it('leaves the language to whisper large-v3-turbo, which finds it out', async () => {
		render(AudioSection);
		await fireEvent.change(pick(/Speech model/), { target: { value: 'large-v3-turbo' } });
		expect(getSettings().speechModel).toBe('large-v3-turbo');
		expect(screen.queryByLabelText(/Spoken language/)).toBeNull();
		await fireEvent.change(pick(/Speech model/), { target: { value: 'nano' } });
		expect(getSettings().speechModel).toBe('nano');
		expect(pick(/Spoken language/)).toBeTruthy();
	});
});
