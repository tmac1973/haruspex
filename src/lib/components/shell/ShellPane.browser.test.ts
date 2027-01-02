import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';
import { invoke } from '@tauri-apps/api/core';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import type { ShellSession } from '#lib/stores/shell.svelte.ts';

const term = vi.hoisted(() => ({ paste: vi.fn(), focus: vi.fn() }));
// A Svelte component is a function of its anchor and props.
vi.mock('#lib/components/shell/Terminal.svelte', () => ({
	default: (_: unknown, props: { onReady: (h: unknown) => void }) =>
		props.onReady({ sessionId: 1, getSelection: () => '', ...term })
}));
vi.mock('#lib/components/shell/ChatSidebar.svelte', () => ({ default: () => {} }));

import ShellPane from './ShellPane.svelte';

const session = {
	id: 1,
	sidebarOpen: false,
	bindSession: vi.fn(),
	unbindSession: vi.fn()
} as unknown as ShellSession;

const readText = vi.fn();

beforeEach(() => {
	__setTransportRuntimeForTest('browser');
	vi.mocked(invoke).mockReset();
	term.paste.mockReset();
	readText.mockReset();
	Object.defineProperty(navigator, 'clipboard', { value: { readText }, configurable: true });
});
afterEach(() => __setTransportRuntimeForTest(null));

async function pasteFromMenu() {
	const { container } = render(ShellPane, { session, standalone: true });
	await fireEvent.contextMenu(container.querySelector('.terminal-pane')!);
	await fireEvent.click(screen.getByRole('button', { name: /^Paste/ }));
}

describe('pasting into a shell in a browser', () => {
	it("pastes the browser's own clipboard from the menu", async () => {
		readText.mockResolvedValue('ls -la');
		await pasteFromMenu();
		await waitFor(() => expect(term.paste).toHaveBeenCalledWith('ls -la'));
		expect(invoke).not.toHaveBeenCalled();
	});

	it('says which keys paste when the browser refuses', async () => {
		readText.mockRejectedValue(new Error('NotAllowedError'));
		await pasteFromMenu();
		await screen.findByText('Press Ctrl+Shift+V to paste');
		expect(term.paste).not.toHaveBeenCalled();
	});

	it('leaves Ctrl+Shift+V and a middle click to the browser', async () => {
		const { container } = render(ShellPane, { session, standalone: true });
		// fireEvent is false when the event's default was prevented.
		const key = { code: 'KeyV', key: 'V', ctrlKey: true, shiftKey: true };
		expect(await fireEvent.keyDown(window, key)).toBe(true);
		const pane = container.querySelector('.terminal-pane')!;
		expect(await fireEvent.mouseDown(pane, { button: 1 })).toBe(true);
		expect(readText).not.toHaveBeenCalled();
		expect(invoke).not.toHaveBeenCalled();
	});
});
