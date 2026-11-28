import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/svelte';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);

import RemoteModelPicker from './RemoteModelPicker.svelte';

const profiles = {
	generic: {
		baseUrl: 'http://box:3000',
		modelId: 'qwen3.8-flash',
		apiKeyId: 'k1',
		contextSize: 131072
	},
	openrouter: {
		baseUrl: 'https://openrouter.ai/api',
		modelId: 'x/y',
		apiKeyId: 'k2',
		contextSize: null
	}
};

function session(list: unknown) {
	return {
		model: null,
		busy: false,
		peer: { name: 'desk' },
		view: { client: { op: vi.fn(async () => list) } },
		setModel: vi.fn(async () => {})
	};
}

async function openWith(list: unknown) {
	const s = session(list);
	render(RemoteModelPicker, { props: { session: s as never } });
	await fireEvent.click(screen.getByRole('button', { name: /^Model:/ }));
	// The header button reads it too, until the options load.
	await vi.waitFor(() => expect(screen.getAllByText('Its Settings model')).toHaveLength(2));
	return s;
}

describe('RemoteModelPicker', () => {
	it("offers each model on the other computer's saved servers, sent by server and id", async () => {
		const s = await openWith({
			settings: { model: 'qwen3.8-flash' },
			profiles,
			servers: [
				{
					url: 'http://box:3000',
					name: 'box:3000',
					apiKeyId: 'k1',
					models: [
						{ id: 'MiniMax-M3.1-Flash', contextSize: 196608, vision: null },
						{ id: 'qwen3.8-flash', contextSize: 131072, vision: true }
					]
				},
				{ url: 'http://rig:8080', name: 'Rig', apiKeyId: null, models: [{ id: 'gemma' }] }
			]
		});
		expect(screen.getByText('MiniMax-M3.1-Flash')).toBeTruthy();
		expect(screen.getByText('Rig · rig:8080')).toBeTruthy();
		expect(screen.getByText('x/y')).toBeTruthy();
		await fireEvent.click(screen.getByText('MiniMax-M3.1-Flash'));
		expect(s.setModel).toHaveBeenCalledWith({
			baseUrl: 'http://box:3000',
			modelId: 'MiniMax-M3.1-Flash'
		});
	});

	it('offers the saved remote options of an app that sends no servers', async () => {
		const s = await openWith({ settings: { model: 'local' }, profiles });
		expect(screen.getAllByRole('button').map((b) => b.textContent?.trim())).toEqual(
			expect.arrayContaining([
				expect.stringContaining('qwen3.8-flash'),
				expect.stringContaining('x/y')
			])
		);
		await fireEvent.click(screen.getByText('qwen3.8-flash'));
		expect(s.setModel).toHaveBeenCalledWith({
			baseUrl: 'http://box:3000',
			modelId: 'qwen3.8-flash',
			apiKeyId: 'k1',
			contextSize: 131072
		});
	});
});
