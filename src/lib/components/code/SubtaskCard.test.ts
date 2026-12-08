import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/svelte';
import SubtaskCard from './SubtaskCard.svelte';
import type { SubtaskState } from '#lib/code/subtask.ts';
import type { SearchStep } from '#lib/agent/turnTypes.ts';

const base: SubtaskState = {
	id: 'd1',
	session: 's1#subtask-aaaaaaaaaaaa',
	label: 'foo callers',
	task: 'Find every caller of foo.',
	mode: 'read',
	status: 'queued',
	steps: [],
	report: null,
	error: null,
	startedAt: null,
	endedAt: null
};
const running: SubtaskState = { ...base, status: 'running', startedAt: 1_000 };
const child: SearchStep = { id: 'c1', toolName: 'code_grep', query: 'foo', status: 'done' };

function finished(over: Partial<SubtaskState>): SubtaskState {
	return { ...running, endedAt: 4_000, ...over };
}

describe('SubtaskCard', () => {
	it('shows a queued subtask and stops it by id', async () => {
		const onStop = vi.fn();
		render(SubtaskCard, { subtask: base, onStop });
		expect(screen.getByText('foo callers').getAttribute('title')).toBe('Find every caller of foo.');
		expect(screen.getByTestId('subtask-status').textContent).toBe('waiting for a slot');
		await fireEvent.click(screen.getByRole('button', { name: 'Stop' }));
		expect(onStop).toHaveBeenCalledWith('d1');
	});

	it('counts the child’s steps while it runs', () => {
		render(SubtaskCard, { subtask: { ...running, steps: [child] }, onStop: () => {} });
		expect(screen.getByTestId('subtask-status').textContent).toBe('running');
		screen.getByRole('button', { name: 'Hide 1 step' });
	});

	it('shows the report once done, with no stop button and its steps folded', () => {
		render(SubtaskCard, {
			subtask: finished({ status: 'done', report: 'bar.ts:3', steps: [child] }),
			onStop: () => {}
		});
		screen.getByText('bar.ts:3');
		screen.getByText('3.0 s');
		expect(screen.queryByRole('button', { name: 'Stop' })).toBeNull();
		screen.getByRole('button', { name: 'Show 1 step' });
	});

	it('renders the report’s markdown', () => {
		const { container } = render(SubtaskCard, {
			subtask: finished({ status: 'done', report: 'The file `index.js` has **9 lines**.' }),
			compact: true
		});
		expect(container.querySelector('.report-text code')?.textContent).toBe('index.js');
		expect(container.querySelector('.report-text strong')?.textContent).toBe('9 lines');
	});

	it('shows what a stopped subtask had, and why one failed', () => {
		const { unmount } = render(SubtaskCard, {
			subtask: finished({ status: 'stopped', report: 'half' })
		});
		screen.getByText('What it had so far');
		unmount();
		render(SubtaskCard, { subtask: finished({ status: 'failed', error: 'server went away' }) });
		screen.getByText('server went away');
	});

	it('is head and report only when compact', () => {
		render(SubtaskCard, {
			subtask: { ...running, steps: [child] },
			onStop: () => {},
			compact: true
		});
		expect(screen.queryByRole('button')).toBeNull();
	});

	it('names a writing subtask', () => {
		render(SubtaskCard, { subtask: { ...running, mode: 'write' } });
		screen.getByText('Writing subtask');
	});

	it('shows its tokens, its cost only when known, and no usage line before the first call', () => {
		let view = render(SubtaskCard, { subtask: { ...running, tokens: 12_300, costUsd: 0.42 } });
		expect(screen.getByTestId('subtask-usage').textContent).toBe('12K tokens · $0.42');
		view.unmount();
		view = render(SubtaskCard, { subtask: { ...running, tokens: 4200 } });
		expect(screen.getByTestId('subtask-usage').textContent).toBe('4.2K tokens');
		expect(screen.queryByText(/\$/)).toBeNull();
		view.unmount();
		render(SubtaskCard, { subtask: running });
		expect(screen.queryByTestId('subtask-usage')).toBeNull();
	});

	it('shows the newest step’s picture, but not when compact', () => {
		const steps: SearchStep[] = [
			{ ...child, id: 'a', thumbDataUrl: 'data:image/png;base64,A' },
			{ ...child, id: 'b', thumbDataUrl: 'data:image/png;base64,B' },
			{ ...child, id: 'c' }
		];
		const { unmount } = render(SubtaskCard, { subtask: { ...running, steps } });
		const img = screen.getByTestId('subtask-picture');
		expect(img.getAttribute('src')).toBe('data:image/png;base64,B');
		expect(img.getAttribute('alt')).toBe('foo callers');
		unmount();
		render(SubtaskCard, { subtask: { ...running, steps }, compact: true });
		expect(screen.queryByTestId('subtask-picture')).toBeNull();
	});
});
