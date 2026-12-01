import { invoke } from '@tauri-apps/api/core';
import { afterEach, describe, it, expect, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import SearchStep from './SearchStep.svelte';
import type { SearchStep as Step } from '#lib/agent/loop.ts';
import type { Artifact } from '#lib/sandbox/protocol.ts';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore({}, async (cmd: string) => {
		if (cmd === 'artifact_register') return 'artifact-1';
		if (cmd === 'audio_read_bytes') return new Uint8Array([0xff, 0xfb]).buffer;
		return null;
	})
);

const origCreateObjectURL = URL.createObjectURL;
afterEach(() => {
	URL.createObjectURL = origCreateObjectURL;
});

function makeStep(artifacts: Artifact[], overrides: Partial<Step> = {}): Step {
	return {
		id: 'step-1',
		toolName: 'run_python',
		query: 'print("hi")',
		status: 'done',
		result: 'ok',
		artifacts,
		...overrides
	};
}

describe('SearchStep artifacts', () => {
	it('shows a task card for a task artifact, and for one saved as videoTask', async () => {
		render(SearchStep, {
			steps: [
				makeStep(
					[
						{ kind: 'task', taskId: 'render-new', label: 'Rendering ep2' },
						{ kind: 'videoTask', taskId: 'render-old', label: 'Rendering ep1' }
					],
					{ toolName: 'video_render' }
				)
			]
		});
		await fireEvent.click(screen.getByTitle('Show log'));
		screen.getByText('Rendering ep2');
		screen.getByText('Rendering ep1');
	});

	it('plays a generated-audio artifact on the step card once it is opened', async () => {
		URL.createObjectURL = vi.fn(() => 'blob:step-song');
		const src = `haruspex-audio://localhost/${'a'.repeat(64)}`;
		const { container } = render(SearchStep, {
			steps: [
				makeStep([{ kind: 'audio', mime: 'audio/mpeg', src, title: 'Rain' }], {
					toolName: 'generate_music'
				})
			]
		});
		// Closed, the answer's player is the one to use.
		expect(container.querySelector('audio')).toBeNull();
		await fireEvent.click(screen.getByTitle('Show log'));
		const audio = container.querySelector('audio') as HTMLAudioElement;
		expect(audio).toBeTruthy();
		// The webview can't play the cache's scheme, so not that URL.
		await waitFor(() => expect(audio.getAttribute('src')).toBe('blob:step-song'));
		expect(invoke).toHaveBeenCalledWith('audio_read_bytes', { hash: 'a'.repeat(64) });
		screen.getByText('Rain');
	});

	it('sanitization regression: strips onerror/onload handlers from plain HTML artifacts', () => {
		const { container } = render(SearchStep, {
			steps: [
				makeStep([
					{
						kind: 'html',
						html: '<div><img src="x" onerror="window.__pwned = true"><svg onload="window.__pwned = true"></svg><p>safe text</p></div>'
					}
				])
			]
		});
		const safeText = screen.getByText('safe text');
		expect(safeText).toBeTruthy();
		expect(container.innerHTML).not.toContain('onerror');
		expect(container.innerHTML).not.toContain('onload');
		expect((window as unknown as Record<string, unknown>).__pwned).toBeUndefined();
	});

	it('removes <script> tags from plain HTML artifacts', () => {
		const { container } = render(SearchStep, {
			steps: [
				makeStep([{ kind: 'html', html: '<p>before</p><script>window.__pwned = true</script>' }])
			]
		});
		expect(screen.getByText('before')).toBeTruthy();
		expect(container.querySelector('script')).toBeNull();
		expect((window as unknown as Record<string, unknown>).__pwned).toBeUndefined();
	});

	it('renders interactive artifacts in a sandboxed iframe from their own scheme', async () => {
		const chartHtml = '<html><body><script>plot()</script></body></html>';
		const { container } = render(SearchStep, {
			steps: [makeStep([{ kind: 'html', html: chartHtml, interactive: true }])]
		});
		const iframe = await waitFor(() => {
			const f = container.querySelector<HTMLIFrameElement>('iframe');
			if (!f) throw new Error('no iframe yet');
			return f;
		});
		// Served by Rust with a CSP of its own, never inlined with srcdoc: a
		// srcdoc document would inherit (and so loosen) the app's own policy.
		expect(invoke).toHaveBeenCalledWith('artifact_register', { html: chartHtml });
		expect(iframe.getAttribute('src')).toMatch(/haruspex-artifact.*\/artifact-1$/);
		expect(iframe.hasAttribute('srcdoc')).toBe(false);
		const sandbox = iframe.getAttribute('sandbox')!;
		expect(sandbox).toBe('allow-scripts');
		expect(sandbox).not.toContain('allow-same-origin');
		// The interactive branch must not also render the {@html} branch
		expect(container.querySelector('script')).toBeNull();
	});

	it('renders image artifacts as an <img> with the dataUrl', () => {
		const dataUrl = 'data:image/png;base64,iVBORw0KGgo=';
		render(SearchStep, {
			steps: [makeStep([{ kind: 'image', mime: 'image/png', dataUrl, alt: 'a plot' }])]
		});
		const img = screen.getByAltText('a plot') as HTMLImageElement;
		expect(img.getAttribute('src')).toBe(dataUrl);
	});

	it('keeps legitimate table markup intact through sanitization', () => {
		const tableHtml =
			'<table><thead><tr><th>col</th></tr></thead><tbody><tr><td>42</td></tr></tbody></table>';
		render(SearchStep, {
			steps: [makeStep([{ kind: 'html', html: tableHtml, truncated: { shown: 1, total: 100 } }])]
		});
		expect(screen.getByRole('table')).toBeTruthy();
		expect(screen.getByRole('columnheader', { name: 'col' })).toBeTruthy();
		expect(screen.getByRole('cell', { name: '42' })).toBeTruthy();
		// Truncation note renders alongside the table
		screen.getByText('Showing 1 of 100 rows');
	});

	it('renders nothing for an empty steps array', () => {
		const { container } = render(SearchStep, { steps: [] });
		expect(container.firstElementChild).toBeNull();
	});
});

describe('SearchStep subtasks', () => {
	it('draws a subtask card for any tool that carries one', async () => {
		const { finishedSubtask, newSubtaskState } = await import('#lib/code/subtask.ts');
		for (const toolName of ['delegate', 'delegate_3d']) {
			const subtask = finishedSubtask(newSubtaskState('s1', 'Spaceship', 'Make it.', 'write'), {
				status: 'done',
				report: `report from ${toolName}`,
				steps: []
			});
			const { unmount } = render(SearchStep, {
				steps: [makeStep([], { id: 's1', toolName, query: 'Spaceship', subtask })]
			});
			screen.getByTestId('subtask-card');
			screen.getByText(`report from ${toolName}`);
			unmount();
		}
	});
});
