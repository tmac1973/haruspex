import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/svelte';
import { tick } from 'svelte';

// ShellPicker asks for the shell catalog; an empty one hides it.
vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore({}, async () => [])
);
const store = vi.hoisted(() => ({
	getShellSessions: vi.fn(() =>
		Array.from({ length: 40 }, (_, i) => ({ id: `s${i}`, name: `Shell ${i}`, isSubmitting: false }))
	),
	getActiveShellId: vi.fn(() => 's39'),
	getActiveShellSession: vi.fn(),
	setActiveShell: vi.fn(),
	createShellSession: vi.fn(),
	closeShellSession: vi.fn()
}));
vi.mock('#lib/stores/shell.svelte.ts', () => store);
vi.mock('#lib/shell/windows.ts', () => ({ openDetachedShell: vi.fn() }));

import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import ShellTabStrip from './ShellTabStrip.svelte';

describe('ShellTabStrip', () => {
	it('offers a window of its own in the desktop app alone', () => {
		try {
			for (const [runtime, buttons] of [
				['tauri', 40],
				['browser', 0]
			] as const) {
				__setTransportRuntimeForTest(runtime);
				const { unmount } = render(ShellTabStrip);
				expect(screen.queryAllByRole('button', { name: /^Detach/ })).toHaveLength(buttons);
				unmount();
			}
		} finally {
			__setTransportRuntimeForTest(null);
		}
	});

	it('keeps the active tab of many in view, and walks them with the arrow keys', async () => {
		const scrolled: string[] = [];
		Element.prototype.scrollIntoView = vi.fn(function (this: Element) {
			scrolled.push(this.getAttribute('data-shell-id') ?? '');
		});

		render(ShellTabStrip);
		await tick();
		const tabs = screen.getAllByRole('tab');
		expect(tabs).toHaveLength(40);
		expect(scrolled.at(-1)).toBe('s39');
		// New shell sits outside the scrolling list, so it never scrolls away.
		const list = screen.getByRole('tablist', { name: 'Shell tabs' });
		expect(list.contains(screen.getByRole('button', { name: 'New shell' }))).toBe(false);

		tabs[0].focus();
		await fireEvent.keyDown(tabs[0], { key: 'ArrowRight' });
		expect(document.activeElement).toBe(tabs[1]);
		await fireEvent.keyDown(tabs[1], { key: 'End' });
		expect(document.activeElement).toBe(tabs[39]);
		await fireEvent.keyDown(tabs[39], { key: 'ArrowLeft' });
		expect(document.activeElement).toBe(tabs[38]);
		await fireEvent.keyDown(tabs[38], { key: 'Home' });
		expect(document.activeElement).toBe(tabs[0]);
		await fireEvent.keyDown(tabs[0], { key: 'Enter' });
		expect(store.setActiveShell).toHaveBeenCalledWith('s0');
	});
});
