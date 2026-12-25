import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/svelte';
import { getSettings, updateSettings } from '#lib/stores/settings.ts';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore({}, () => [])
);
vi.mock('@tauri-apps/api/event', async () =>
	(await import('#lib/testing/event.ts')).mockTauriEvent()
);

import AudioSection from '#lib/components/settings/AudioSection.svelte';

const pick = (label: RegExp) => screen.getByLabelText<HTMLSelectElement>(label);

beforeEach(() => {
	updateSettings({ speechModel: 'nano', speechLanguage: 'en' });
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
