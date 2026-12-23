import { invoke } from '@tauri-apps/api/core';
import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen, waitFor } from '@testing-library/svelte';

vi.mock('@tauri-apps/api/window', () => ({
	getCurrentWindow: () => ({ hide: async () => {}, show: async () => {}, setFocus: async () => {} })
}));

type DropEvent = { payload: { type: string; position: { x: number; y: number }; paths: string[] } };
const drag = vi.hoisted(() => ({ drop: null as ((e: DropEvent) => void) | null }));
vi.mock('@tauri-apps/api/webview', () => ({
	getCurrentWebview: () => ({
		onDragDropEvent: async (handler: (e: DropEvent) => void) => {
			drag.drop = handler;
			return () => {};
		}
	})
}));

import CodeComposer from './CodeComposer.svelte';
import type { CodeSession } from '#lib/stores/code.svelte.ts';
import { RemoteCodeSession } from '#lib/peers/remoteCodeSession.svelte.ts';
import type { PeerView } from '#lib/peers/store.svelte.ts';
import type { SlashHost } from '#lib/slash/slash.ts';
import { getToasts } from '#lib/stores/toasts.svelte.ts';
import { invokeRouter } from '#lib/testing/invoke.ts';

const host: SlashHost = {
	projectRoot: async () => null,
	codeMode: () => true,
	newConversation: vi.fn(),
	addNote: vi.fn()
};

function fakeSession(over: Partial<Record<string, unknown>> = {}): CodeSession {
	return {
		messages: [],
		busy: true,
		returnedSteering: [],
		returnedImages: [],
		takeReturnedSteering: vi.fn(() => []),
		takeReturnedImages: vi.fn(() => []),
		setDraftReader: vi.fn(() => () => {}),
		folderMissing: false,
		root: '/proj',
		send: vi.fn(async () => {}),
		stop: vi.fn(),
		...over
	} as unknown as CodeSession;
}

describe('CodeComposer steering', () => {
	it('queues Enter as a steering message while the agent works', async () => {
		const session = fakeSession();
		render(CodeComposer, { session, slashHost: host });
		const box = screen.getByRole('textbox', { name: 'Message' }) as HTMLTextAreaElement;
		expect(box.placeholder).toMatch(/Steer the agent/);
		await fireEvent.input(box, { target: { value: 'try the other file' } });
		await fireEvent.keyDown(box, { key: 'Enter' });
		expect(session.send).toHaveBeenCalledWith('try the other file', { images: [] });
		expect(box.value).toBe('');
		screen.getByRole('button', { name: 'Stop' });
	});

	it('sends attached images with a steering message and clears them', async () => {
		const session = fakeSession({
			returnedImages: ['data:image/png;base64,x'],
			takeReturnedImages: vi.fn(() => ['data:image/png;base64,x'])
		});
		render(CodeComposer, { session, slashHost: host });
		const box = screen.getByRole('textbox', { name: 'Message' }) as HTMLTextAreaElement;
		screen.getByAltText('attachment');
		await fireEvent.input(box, { target: { value: 'it looks like this' } });
		await fireEvent.keyDown(box, { key: 'Enter' });
		expect(session.send).toHaveBeenCalledWith('it looks like this', {
			images: ['data:image/png;base64,x']
		});
		expect(screen.queryByAltText('attachment')).toBeNull();
	});

	it('Esc stops the turn', async () => {
		const session = fakeSession();
		render(CodeComposer, { session, slashHost: host });
		await fireEvent.keyDown(screen.getByRole('textbox', { name: 'Message' }), { key: 'Escape' });
		expect(session.stop).toHaveBeenCalled();
	});

	it('puts steering the turn never delivered back in the box', () => {
		const session = fakeSession({
			busy: false,
			returnedSteering: ['one', 'two'],
			takeReturnedSteering: vi.fn(() => ['one', 'two'])
		});
		render(CodeComposer, { session, slashHost: host });
		const box = screen.getByRole('textbox', { name: 'Message' }) as HTMLTextAreaElement;
		expect(box.value).toBe('one\n\ntwo');
		expect(session.takeReturnedSteering).toHaveBeenCalled();
	});

	it('puts a message stopped in the queue back, images included', () => {
		const session = fakeSession({
			busy: false,
			returnedSteering: ['fix it'],
			returnedImages: ['data:image/png;base64,x'],
			takeReturnedSteering: vi.fn(() => ['fix it']),
			takeReturnedImages: vi.fn(() => ['data:image/png;base64,x'])
		});
		render(CodeComposer, { session, slashHost: host });
		const box = screen.getByRole('textbox', { name: 'Message' }) as HTMLTextAreaElement;
		expect(box.value).toBe('fix it');
		expect(screen.getByAltText('attachment').getAttribute('src')).toBe('data:image/png;base64,x');
	});
});

describe("CodeComposer on another computer's session", () => {
	async function sendWith(op: () => Promise<unknown>) {
		const view = {
			id: 'desk',
			config: { name: 'desk-pc' },
			client: { mirrors: {}, sessions: [], op },
			online: true
		} as unknown as PeerView;
		render(CodeComposer, { session: new RemoteCodeSession(view, 's1'), slashHost: host });
		const box = screen.getByRole('textbox', { name: 'Message' }) as HTMLTextAreaElement;
		await fireEvent.input(box, { target: { value: 'a long, careful request' } });
		await fireEvent.keyDown(box, { key: 'Enter' });
		return box;
	}

	it('puts a message that could not be sent back in the box', async () => {
		const box = await sendWith(async () => {
			throw new Error('the folder is missing');
		});
		await waitFor(() => expect(box.value).toBe('a long, careful request'));
	});

	it('leaves the box empty once it was sent', async () => {
		const box = await sendWith(async () => ({ started: true }));
		await new Promise((r) => setTimeout(r));
		expect(box.value).toBe('');
	});
});

describe('CodeComposer dropped audio', () => {
	const HASH = 'a'.repeat(64);
	const dropSong = () =>
		drag.drop!({
			payload: { type: 'drop', position: { x: 0, y: 0 }, paths: ['/music/song.mp3'] }
		});

	it('goes with the message to a session on this computer', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter({ audio_store_dropped: { hash: HASH } }, null)
		);
		const session = fakeSession({ busy: false });
		render(CodeComposer, { session, slashHost: host });
		dropSong();
		await screen.findByText('song.mp3');
		await fireEvent.click(screen.getByRole('button', { name: 'Send' }));
		await waitFor(() =>
			expect(session.send).toHaveBeenCalledWith(
				`Attached audio: ![song.mp3](haruspex-audio://localhost/${HASH})`,
				{ images: [], skill: undefined }
			)
		);
	});

	it.each([false, true])(
		"is refused for another computer's session, and a typed command still goes as typed (busy: %s)",
		async (busy) => {
			vi.mocked(invoke).mockClear();
			const session = fakeSession({ busy, peer: { id: 'desk', name: 'desk-pc' } });
			render(CodeComposer, { session, slashHost: host });
			dropSong();
			expect(getToasts().at(-1)?.message).toBe("Audio can't be sent to desk-pc.");
			expect(invoke).not.toHaveBeenCalledWith('audio_store_dropped', expect.anything());
			expect(screen.queryByText('song.mp3')).toBeNull();

			const box = screen.getByRole('textbox', { name: 'Message' });
			await fireEvent.input(box, { target: { value: '/review the parser' } });
			await fireEvent.keyDown(box, { key: 'Enter' });
			expect(session.send).toHaveBeenCalledWith('/review the parser', { images: [] });
		}
	);
});

describe('CodeComposer unsent input', () => {
	it('lets the session read what is typed and attached', async () => {
		let read: (() => { text: string; images: string[] }) | null = null;
		const session = fakeSession({
			busy: false,
			setDraftReader: vi.fn((fn: () => { text: string; images: string[] }) => {
				read = fn;
				return () => {};
			})
		});
		render(CodeComposer, { session, slashHost: host });
		const box = screen.getByRole('textbox', { name: 'Message' });
		await fireEvent.input(box, { target: { value: 'half a thought' } });
		expect(read!()).toEqual({ text: 'half a thought', images: [] });
	});
});

describe('CodeComposer with the folder gone', () => {
	it('is disabled and says why', async () => {
		const session = fakeSession({ busy: false, folderMissing: true, root: '/gone' });
		render(CodeComposer, { session, slashHost: host });
		const box = screen.getByRole('textbox', { name: 'Message' }) as HTMLTextAreaElement;
		expect(box.disabled).toBe(true);
		expect(box.placeholder).toBe('Folder not found: /gone');
		const send = screen.getByRole('button', { name: 'Send' }) as HTMLButtonElement;
		expect(send.disabled).toBe(true);
		expect(send.title).toBe('Folder not found: /gone');
		await fireEvent.keyDown(box, { key: 'Enter' });
		expect(session.send).not.toHaveBeenCalled();
	});
});

describe('CodeComposer camera button', () => {
	it('attaches the captured window to the next message without sending it', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter(
				{ capture_windows_list: [] },
				{ kind: 'captured', capture: { dataUrl: 'data:image/jpeg;base64,AA' } }
			)
		);
		const session = fakeSession({ busy: false });
		render(CodeComposer, { session, slashHost: host });
		await fireEvent.click(screen.getByRole('button', { name: 'Attach a screenshot' }));
		await fireEvent.click(screen.getByRole('menuitem', { name: 'Window…' }));
		await waitFor(() =>
			expect(screen.getByAltText('attachment').getAttribute('src')).toBe(
				'data:image/jpeg;base64,AA'
			)
		);
		expect(invoke).toHaveBeenCalledWith('capture_window_click');
		expect(session.send).not.toHaveBeenCalled();

		await fireEvent.click(screen.getByRole('button', { name: 'Send' }));
		expect(session.send).toHaveBeenCalledWith('', {
			images: ['data:image/jpeg;base64,AA'],
			skill: undefined
		});
	});

	it('lists the windows to pick from where the platform has no picker', async () => {
		vi.mocked(invoke).mockImplementation(
			invokeRouter(
				{ capture_windows_list: [{ id: 7, title: 'Dark Times', app: 'darktimes' }] },
				{ dataUrl: 'data:x' }
			)
		);
		render(CodeComposer, { session: fakeSession({ busy: false }), slashHost: host });
		await fireEvent.click(screen.getByRole('button', { name: 'Attach a screenshot' }));
		await fireEvent.click(screen.getByRole('menuitem', { name: 'Window…' }));
		await fireEvent.click(await screen.findByRole('option', { name: 'Dark Times — darktimes' }));
		expect(invoke).toHaveBeenCalledWith('capture_window', { id: 7 });
		await waitFor(() => screen.getByAltText('attachment'));
	});
});
