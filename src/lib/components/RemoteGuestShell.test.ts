import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/svelte';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);
const bridge = vi.hoisted(() => ({
	startCoreEventBridge: vi.fn(async () => {}),
	stopCoreEventBridge: vi.fn(),
	registerCoreEventListener: vi.fn(() => () => {}),
	registerResyncListener: vi.fn(() => () => {})
}));
vi.mock('#lib/stores/coreEventBridge.svelte.ts', () => bridge);

import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';
import RemoteGuestShell from './RemoteGuestShell.svelte';

const CONV = 'guest-abc-0';
const conversation = {
	id: CONV,
	title: 'Ana: what is a beetle',
	messages: [
		{ id: 1, role: 'user', content: 'what is a beetle' },
		{ id: 2, role: 'assistant', content: '', tool_calls: '[]' },
		{ id: 3, role: 'tool', content: '{"results":[]}' },
		{ id: 4, role: 'assistant', content: 'A **beetle** is an insect.' }
	]
};

/** Core's routes: each path answers from `answers`, and calls are kept. */
function serve(answers: Record<string, () => Response>) {
	const calls: { path: string; body: unknown }[] = [];
	vi.stubGlobal(
		'fetch',
		vi.fn(async (url: string, init?: RequestInit) => {
			calls.push({ path: url, body: init?.body ? JSON.parse(String(init.body)) : null });
			const answer = answers[url];
			return answer ? answer() : new Response('{}', { status: 200 });
		})
	);
	return calls;
}

const json =
	(body: unknown, status = 200) =>
	() =>
		new Response(JSON.stringify(body), { status });

beforeEach(() => {
	__setTransportRuntimeForTest('browser');
	localStorage.clear();
});

afterEach(() => {
	__setTransportRuntimeForTest(null);
	vi.unstubAllGlobals();
	vi.clearAllMocks();
});

describe('a guest chat in a browser', () => {
	it('shows what each side said, as markdown, and opens its own event stream', async () => {
		serve({ '/api/v1/rpc/db_get_conversation': json(conversation) });
		render(RemoteGuestShell, { conversationId: CONV, guestChat: true, name: 'Ana' });
		expect(await screen.findByText('what is a beetle')).toBeTruthy();
		const strong = await screen.findByText('beetle', { selector: 'strong' });
		expect(strong).toBeTruthy();
		expect(document.body.textContent).not.toContain('results');
		expect(bridge.stopCoreEventBridge).toHaveBeenCalled();
		expect(bridge.startCoreEventBridge).toHaveBeenCalled();
		// A guest with a name isn't asked again.
		expect(screen.queryByLabelText(/Your name/)).toBeNull();
	});

	it('asks a new guest for a name once, and keeps it', async () => {
		const calls = serve({
			'/api/v1/rpc/db_get_conversation': json({ ...conversation, messages: [] }),
			'/api/v1/guest/name': json({
				role: 'guest',
				conversation_id: CONV,
				guest_id: 'abc',
				name: 'Bo'
			})
		});
		render(RemoteGuestShell, { conversationId: CONV, guestChat: true });
		const input = await screen.findByLabelText(/Your name/);
		await fireEvent.input(input, { target: { value: 'Bo' } });
		await fireEvent.click(screen.getByRole('button', { name: 'OK' }));
		await vi.waitFor(() => expect(calls.some((c) => c.path === '/api/v1/guest/name')).toBe(true));
		expect(calls.find((c) => c.path === '/api/v1/guest/name')?.body).toEqual({ name: 'Bo' });
		expect(localStorage.getItem('haruspex.guestName')).toBe('Bo');
	});

	it('keeps a refused message in the box and says why', async () => {
		serve({
			'/api/v1/rpc/db_get_conversation': json({ ...conversation, messages: [] }),
			'/api/v1/rpc/chat_send_turn': json(
				{ error: 'Still answering. Wait for it, or stop it first.' },
				409
			)
		});
		localStorage.setItem('haruspex.guestName', '');
		render(RemoteGuestShell, { conversationId: CONV, guestChat: true });
		const box = await screen.findByLabelText('Message');
		await fireEvent.input(box, { target: { value: 'hello' } });
		await fireEvent.click(screen.getByRole('button', { name: 'Send' }));
		expect(await screen.findByRole('alert')).toHaveProperty(
			'textContent',
			'Still answering. Wait for it, or stop it first.'
		);
		expect((box as HTMLTextAreaElement).value).toBe('hello');
		// Not stuck answering: Send is back.
		expect(screen.getByRole('button', { name: 'Send' })).toBeTruthy();
	});

	it('starts the next chat', async () => {
		const calls = serve({
			'/api/v1/rpc/db_get_conversation': json(conversation),
			'/api/v1/guest/new-chat': json({
				role: 'guest',
				conversation_id: 'guest-abc-1',
				guest_id: 'abc'
			})
		});
		render(RemoteGuestShell, { conversationId: CONV, guestChat: true, name: 'Ana' });
		await fireEvent.click(await screen.findByRole('button', { name: 'New chat' }));
		await vi.waitFor(() =>
			expect(calls.some((c) => c.path === '/api/v1/guest/new-chat')).toBe(true)
		);
	});

	it('reads an answer aloud, without its markdown, and stops on a second tap', async () => {
		const calls = serve({
			'/api/v1/rpc/db_get_conversation': json(conversation),
			// Bytes, not a jsdom Blob: Node's Response reads its own kind only.
			'/api/v1/speak': () =>
				new Response(new TextEncoder().encode('RIFF'), {
					status: 200,
					headers: { 'Content-Type': 'audio/wav' }
				})
		});
		const played = { play: vi.fn(async () => {}), pause: vi.fn() };
		vi.stubGlobal(
			'Audio',
			vi.fn(function (this: Record<string, unknown>) {
				Object.assign(this, played);
			})
		);
		vi.stubGlobal('URL', { ...URL, createObjectURL: () => 'blob:wav', revokeObjectURL: vi.fn() });
		render(RemoteGuestShell, { conversationId: CONV, guestChat: true, name: 'Ana' });
		await fireEvent.click(await screen.findByRole('button', { name: 'Listen' }));
		await vi.waitFor(() => expect(played.play).toHaveBeenCalled(), { timeout: 5000 });
		expect(screen.queryByRole('alert')).toBeNull();
		const sent = calls.find((c) => c.path === '/api/v1/speak')?.body as { text: string };
		expect(sent.text).toContain('A beetle is an insect.');
		expect(sent.text).not.toContain('**');
		await fireEvent.click(screen.getByRole('button', { name: 'Stop' }));
		expect(played.pause).toHaveBeenCalled();
		expect(screen.getByRole('button', { name: 'Listen' })).toBeTruthy();
	});
});
