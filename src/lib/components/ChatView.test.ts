import { describe, it, expect, vi, beforeEach } from 'vitest';
import { invoke } from '@tauri-apps/api/core';
import { render, screen, fireEvent } from '@testing-library/svelte';
import ChatView from './ChatView.svelte';
import {
	getActiveConversation,
	getConversations,
	getErrorMessage,
	getErrorTurnId,
	getIsGenerating,
	getLastTurnFailed,
	hasConversationDraft,
	retryLastTurn,
	rewindConversation,
	sendMessage,
	takeConversationDraft
} from '#lib/stores/chat.svelte.ts';
import { getToasts } from '#lib/stores/toasts.svelte.ts';
import { chatComposer } from '#lib/chat/composer.svelte.ts';
import { invokeRouter } from '#lib/testing/invoke.ts';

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

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore({}, () => {
		throw new Error('not available');
	})
);
vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn() }));

// The real chat store pulls in Tauri IPC + the server store; ChatView (and
// its children ConversationSidebar / WorkingDirButton) only need the
// functions they import, so mock the whole module.
vi.mock('#lib/stores/chat.svelte.ts', async () => {
	const m = {
		addLocalNote: vi.fn(),
		getActiveConversation: vi.fn(),
		getIsGenerating: vi.fn(() => false),
		getIsWaitingForSlot: vi.fn(() => false),
		getIsCompacting: vi.fn(() => false),
		getContextNotice: vi.fn(() => null),
		getStreamingContent: vi.fn(() => ''),
		getErrorMessage: vi.fn(() => null),
		getErrorTurnId: vi.fn(() => null),
		getLastTurnFailed: vi.fn(() => false),
		getQueuedForStartup: vi.fn(() => false),
		getSearchSteps: vi.fn(() => []),
		getSourceUrls: vi.fn(() => []),
		getExhaustiveResearch: vi.fn(() => false),
		renderStreamingHtml: vi.fn(() => ''),
		setExhaustiveResearch: vi.fn(),
		createConversation: vi.fn(),
		sendMessage: vi.fn(),
		continueTurn: vi.fn(),
		cancelGeneration: vi.fn(),
		retryLastTurn: vi.fn(),
		rewindConversation: vi.fn(async () => true),
		isActiveConversationRemembered: vi.fn(() => true),
		isActiveConversationRemote: vi.fn(() => false),
		setConversationMemoryEnabled: vi.fn(),
		getActiveRun: vi.fn(() => ({
			steering: [],
			steeringDelivered: [],
			returnedText: [],
			returnedImages: [],
			takeReturned: () => ({ text: [], images: [] })
		})),
		hasConversationDraft: vi.fn(() => false),
		takeConversationDraft: vi.fn(() => null),
		// ConversationSidebar
		getRun: vi.fn(() => ({ generating: false, waitingForSlot: false, queuedForStartup: false })),
		clearAllConversations: vi.fn(),
		deleteConversation: vi.fn(),
		getActiveConversationId: vi.fn(() => 'c1'),
		getConversations: vi.fn(() => []),
		renameConversation: vi.fn(),
		setActiveConversation: vi.fn(),
		// WorkingDirButton
		getWorkingDir: vi.fn(() => null),
		setWorkingDir: vi.fn()
	};
	// ChatView reads them through the local source, as the real store builds it.
	const { ALL_CHAT_CAPABILITIES } = await import('#lib/chat/source.ts');
	const localChatSource = {
		capabilities: ALL_CHAT_CAPABILITIES,
		get conversation() {
			return m.getActiveConversation();
		},
		get isGenerating() {
			return m.getIsGenerating();
		},
		get isWaitingForSlot() {
			return m.getIsWaitingForSlot();
		},
		get isCompacting() {
			return m.getIsCompacting();
		},
		get contextNotice() {
			return m.getContextNotice();
		},
		get streamingContent() {
			return m.getStreamingContent();
		},
		get errorMessage() {
			return m.getErrorMessage();
		},
		get errorTurnId() {
			return m.getErrorTurnId();
		},
		get searchSteps() {
			return m.getSearchSteps();
		},
		get sourceUrls() {
			return m.getSourceUrls();
		},
		get exhaustiveResearch() {
			return m.getExhaustiveResearch();
		},
		get lastTurnFailed() {
			return m.getLastTurnFailed();
		},
		get queuedForStartup() {
			return m.getQueuedForStartup();
		},
		get activeRun() {
			return m.getActiveRun();
		},
		get remembered() {
			return m.isActiveConversationRemembered();
		},
		get isRemote() {
			return m.isActiveConversationRemote();
		},
		renderStreamingHtml: () => m.renderStreamingHtml(),
		setExhaustiveResearch: (v: boolean) => m.setExhaustiveResearch(v),
		createConversation: () => m.createConversation(),
		sendMessage: (...a: unknown[]) => (m.sendMessage as (...a: unknown[]) => unknown)(...a),
		continueTurn: () => m.continueTurn(),
		cancelGeneration: () => m.cancelGeneration(),
		retryLastTurn: () => m.retryLastTurn(),
		rewind: (keep: number) => (m.rewindConversation as (k: number) => Promise<boolean>)(keep),
		setMemoryEnabled: (...a: unknown[]) =>
			(m.setConversationMemoryEnabled as (...a: unknown[]) => unknown)(...a),
		addLocalNote: (t: string) => m.addLocalNote(t),
		hasDraft: (id: string) => (m.hasConversationDraft as (id: string) => boolean)(id),
		takeDraft: (id: string) => (m.takeConversationDraft as (id: string) => string | null)(id)
	};
	return { ...m, localChatSource };
});

// The handoff pulls in the shell registry + the activeTab store; here we only
// care that the button wires to it with the conversation.
const openShellFromChat = vi.hoisted(() => vi.fn());
vi.mock('#lib/shell/fromChat.ts', () => ({ openShellFromChat }));

const conversation = {
	id: 'c1',
	title: 'Chat',
	messages: [{ role: 'user', content: 'hi' }],
	createdAt: 0,
	updatedAt: 0,
	contextUsage: null,
	searchSteps: [],
	messageSteps: {},
	messageStats: {},
	messageStops: {},
	sourceUrls: [],
	isRestoringSession: false,
	sessionRestoreSkipped: false
} as unknown as ReturnType<typeof getActiveConversation>;

// What the box holds outlives the view, and so a test.
beforeEach(() => {
	chatComposer.text = '';
	chatComposer.editing = null;
	chatComposer.images.clear();
	chatComposer.audioFor().clear();
});

describe('ChatView error banner', () => {
	beforeEach(() => {
		vi.clearAllMocks();
		vi.mocked(getActiveConversation).mockReturnValue(conversation);
		vi.mocked(getConversations).mockReturnValue([conversation] as unknown as ReturnType<
			typeof getConversations
		>);
		vi.mocked(getErrorMessage).mockReturnValue('An unexpected error occurred.');
		vi.mocked(getErrorTurnId).mockReturnValue(7);
		vi.mocked(getLastTurnFailed).mockReturnValue(true);
		vi.mocked(getIsGenerating).mockReturnValue(false);
	});

	it('renders Retry next to Copy debug log and invokes the store', async () => {
		render(ChatView);
		screen.getByText('An unexpected error occurred.');
		screen.getByText('Copy debug log');

		const retry = screen.getByRole('button', { name: 'Retry' });
		await fireEvent.click(retry);

		expect(retryLastTurn).toHaveBeenCalledTimes(1);
	});

	it('disables Retry while a generation is in flight', () => {
		vi.mocked(getIsGenerating).mockReturnValue(true);
		render(ChatView);
		const retry = screen.getByRole('button', { name: 'Retry' }) as HTMLButtonElement;
		expect(retry.disabled).toBe(true);
	});

	it('omits Retry for non-retryable errors (lastTurnFailed false)', () => {
		vi.mocked(getLastTurnFailed).mockReturnValue(false);
		render(ChatView);
		screen.getByText('An unexpected error occurred.');
		expect(screen.queryByRole('button', { name: 'Retry' })).toBeNull();
	});
});

describe('ChatView "Open in shell"', () => {
	beforeEach(() => {
		vi.clearAllMocks();
		vi.mocked(getActiveConversation).mockReturnValue(conversation);
		vi.mocked(getConversations).mockReturnValue([conversation] as unknown as ReturnType<
			typeof getConversations
		>);
		vi.mocked(getErrorMessage).mockReturnValue(null);
		vi.mocked(getIsGenerating).mockReturnValue(false);
	});

	it('hands the active conversation to a shell session', async () => {
		render(ChatView);
		await fireEvent.click(screen.getByRole('button', { name: 'Open in shell' }));
		expect(openShellFromChat).toHaveBeenCalledWith({
			title: 'Chat',
			messages: conversation!.messages
		});
	});

	it('is disabled mid-generation, so a streaming answer is not carried half-written', () => {
		vi.mocked(getIsGenerating).mockReturnValue(true);
		render(ChatView);
		const btn = screen.getByRole('button', { name: 'Open in shell' }) as HTMLButtonElement;
		expect(btn.disabled).toBe(true);
	});

	it('is disabled with no conversation open', () => {
		vi.mocked(getActiveConversation).mockReturnValue(undefined);
		render(ChatView);
		const btn = screen.getByRole('button', { name: 'Open in shell' }) as HTMLButtonElement;
		expect(btn.disabled).toBe(true);
	});
});

describe('ChatView input history', () => {
	beforeEach(() => {
		vi.clearAllMocks();
		vi.mocked(getActiveConversation).mockReturnValue({
			...conversation!,
			messages: [
				{ role: 'user', content: 'first question' },
				{ role: 'assistant', content: 'an answer' },
				{ role: 'user', content: 'second question' }
			]
		} as unknown as ReturnType<typeof getActiveConversation>);
		vi.mocked(getConversations).mockReturnValue([]);
		vi.mocked(getErrorMessage).mockReturnValue(null as unknown as string);
		vi.mocked(getIsGenerating).mockReturnValue(false);
	});

	it('steps back through what was sent with Up, and forward to the draft with Down', async () => {
		render(ChatView);
		const box = screen.getByRole('textbox') as HTMLTextAreaElement;
		await fireEvent.input(box, { target: { value: 'draft' } });
		await fireEvent.keyDown(box, { key: 'ArrowUp' });
		expect(box.value).toBe('second question');
		box.setSelectionRange(0, 0);
		await fireEvent.keyDown(box, { key: 'ArrowUp' });
		expect(box.value).toBe('first question');
		box.setSelectionRange(box.value.length, box.value.length);
		await fireEvent.keyDown(box, { key: 'ArrowDown' });
		await fireEvent.keyDown(box, { key: 'ArrowDown' });
		expect(box.value).toBe('draft');
	});
});

describe('ChatView Edit and Retry', () => {
	beforeEach(() => {
		vi.clearAllMocks();
		vi.mocked(getActiveConversation).mockReturnValue({
			...conversation!,
			messages: [
				{ role: 'user', content: 'first question' },
				{ role: 'assistant', content: 'first answer' },
				{ role: 'user', content: 'second question' },
				{ role: 'assistant', content: 'second answer' }
			]
		} as unknown as ReturnType<typeof getActiveConversation>);
		vi.mocked(getConversations).mockReturnValue([]);
		vi.mocked(getErrorMessage).mockReturnValue(null as unknown as string);
		vi.mocked(getIsGenerating).mockReturnValue(false);
		vi.mocked(sendMessage).mockResolvedValue(true);
	});

	it('offers Retry on the last answer only, and runs it again after cutting it', async () => {
		render(ChatView);
		const retries = screen.getAllByRole('button', { name: 'Retry this answer' });
		expect(retries).toHaveLength(1);
		await fireEvent.click(retries[0]);
		await vi.waitFor(() => expect(retryLastTurn).toHaveBeenCalledTimes(1));
		expect(rewindConversation).toHaveBeenCalledWith(3);
	});

	it('puts a message back in the box, and cuts there only when it is sent', async () => {
		render(ChatView);
		const box = screen.getByRole('textbox') as HTMLTextAreaElement;
		await fireEvent.input(box, { target: { value: 'half typed' } });
		await fireEvent.click(screen.getAllByRole('button', { name: 'Edit this message' })[0]);
		expect(box.value).toBe('first question');
		screen.getByTestId('chat-editing');
		expect(rewindConversation).not.toHaveBeenCalled();

		await fireEvent.input(box, { target: { value: 'first question, better' } });
		await fireEvent.keyDown(box, { key: 'Enter' });
		await vi.waitFor(() => expect(sendMessage).toHaveBeenCalled());
		expect(rewindConversation).toHaveBeenCalledWith(0);
		expect(vi.mocked(sendMessage).mock.calls[0][0]).toBe('first question, better');
		expect(screen.queryByTestId('chat-editing')).toBeNull();
	});

	it('gives back what the box held on Cancel', async () => {
		render(ChatView);
		const box = screen.getByRole('textbox') as HTMLTextAreaElement;
		await fireEvent.input(box, { target: { value: 'half typed' } });
		await fireEvent.click(screen.getAllByRole('button', { name: 'Edit this message' })[1]);
		expect(box.value).toBe('second question');
		await fireEvent.keyDown(box, { key: 'Escape' });
		expect(box.value).toBe('half typed');
		expect(screen.queryByTestId('chat-editing')).toBeNull();
	});

	it('hides both while a turn runs', () => {
		vi.mocked(getIsGenerating).mockReturnValue(true);
		render(ChatView);
		expect(screen.queryByRole('button', { name: 'Retry this answer' })).toBeNull();
		expect(screen.queryByRole('button', { name: 'Edit this message' })).toBeNull();
	});
});

describe('ChatView left for another tab', () => {
	const chat = (id: string) =>
		vi.mocked(getActiveConversation).mockReturnValue({
			...conversation!,
			id
		} as unknown as ReturnType<typeof getActiveConversation>);
	const box = () => screen.getByRole('textbox') as HTMLTextAreaElement;

	beforeEach(() => {
		vi.clearAllMocks();
		chat('c1');
		vi.mocked(getConversations).mockReturnValue([]);
		vi.mocked(getErrorMessage).mockReturnValue(null as unknown as string);
		vi.mocked(getIsGenerating).mockReturnValue(false);
		vi.mocked(hasConversationDraft).mockReturnValue(false);
		vi.mocked(sendMessage).mockResolvedValue(true);
	});

	it('keeps what was typed and attached, until it is sent', async () => {
		const first = render(ChatView);
		await fireEvent.input(box(), { target: { value: 'half typed' } });
		chatComposer.images.addUrls(['data:image/png;base64,AAAA']);
		first.unmount();

		const second = render(ChatView);
		expect(box().value).toBe('half typed');
		expect(screen.getAllByAltText('attachment')).toHaveLength(1);
		await fireEvent.keyDown(box(), { key: 'Enter' });
		await vi.waitFor(() => expect(sendMessage).toHaveBeenCalled());
		expect(vi.mocked(sendMessage).mock.calls[0].slice(0, 2)).toEqual([
			'half typed',
			['data:image/png;base64,AAAA']
		]);
		second.unmount();

		render(ChatView);
		expect(box().value).toBe('');
		expect(screen.queryByAltText('attachment')).toBeNull();
	});

	it('still edits the same message, and gives back what the box held', async () => {
		const first = render(ChatView);
		await fireEvent.input(box(), { target: { value: 'half typed' } });
		await fireEvent.click(screen.getByRole('button', { name: 'Edit this message' }));
		await fireEvent.input(box(), { target: { value: 'hi there' } });
		first.unmount();

		render(ChatView);
		expect(box().value).toBe('hi there');
		await fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
		expect(box().value).toBe('half typed');
	});

	it('no longer edits once another conversation is open', async () => {
		const first = render(ChatView);
		await fireEvent.click(screen.getByRole('button', { name: 'Edit this message' }));
		screen.getByTestId('chat-editing');
		first.unmount();

		chat('c2');
		render(ChatView);
		await vi.waitFor(() => expect(screen.queryByTestId('chat-editing')).toBeNull());
		await fireEvent.keyDown(box(), { key: 'Enter' });
		await vi.waitFor(() => expect(sendMessage).toHaveBeenCalled());
		expect(rewindConversation).not.toHaveBeenCalled();
	});

	it('puts an item from Home after what was typed', async () => {
		const first = render(ChatView);
		await fireEvent.input(box(), { target: { value: 'half typed' } });
		first.unmount();

		vi.mocked(hasConversationDraft).mockReturnValue(true);
		vi.mocked(takeConversationDraft).mockReturnValue('> Launch\n\n');
		render(ChatView);
		await vi.waitFor(() => expect(box().value).toBe('half typed\n\n> Launch\n\n'));
	});
});

describe('ChatView task notices', () => {
	beforeEach(() => {
		vi.clearAllMocks();
		vi.mocked(getActiveConversation).mockReturnValue({
			...conversation!,
			messages: [
				{ role: 'user', content: 'make a fox' },
				{ role: 'assistant', content: 'started' },
				{ role: 'user', content: 'Background task "Fox" finished: a clip.' },
				{ role: 'assistant', content: 'here it is' }
			]
		} as unknown as ReturnType<typeof getActiveConversation>);
		vi.mocked(getConversations).mockReturnValue([]);
		vi.mocked(getErrorMessage).mockReturnValue(null as unknown as string);
		vi.mocked(getIsGenerating).mockReturnValue(false);
	});

	it('shows one as a folded note from Haruspex, not as something the user sent', async () => {
		render(ChatView);
		const notice = screen.getByTestId('task-notice');
		expect(notice.querySelector('summary')?.textContent).toBe('Background task "Fox" finished');
		expect(screen.getAllByText('You')).toHaveLength(1);
		const box = screen.getByRole('textbox') as HTMLTextAreaElement;
		await fireEvent.keyDown(box, { key: 'ArrowUp' });
		expect(box.value).not.toContain('Background task');
	});
});

describe('ChatView — a chat started from Home', () => {
	it('opens with the draft in the box, unsent', async () => {
		vi.clearAllMocks();
		vi.mocked(getActiveConversation).mockReturnValue(conversation);
		vi.mocked(getConversations).mockReturnValue([]);
		vi.mocked(getErrorMessage).mockReturnValue(null as unknown as string);
		vi.mocked(getIsGenerating).mockReturnValue(false);
		vi.mocked(hasConversationDraft).mockReturnValue(true);
		vi.mocked(takeConversationDraft).mockReturnValue('From my News card on Home:\n\n> Launch\n\n');

		render(ChatView);
		const box = screen.getByRole('textbox') as HTMLTextAreaElement;
		await vi.waitFor(() => expect(box.value).toContain('> Launch'));
		expect(takeConversationDraft).toHaveBeenCalledWith(conversation!.id);
		expect(sendMessage).not.toHaveBeenCalled();
	});
});

describe('ChatView with another source', () => {
	/** A conversation that isn't this computer's: none of its controls apply. */
	function remoteSource(sendMessage = vi.fn(async () => true)) {
		return {
			capabilities: {
				deepResearch: false,
				workingFolder: false,
				incognito: false,
				screenCapture: false,
				mic: false,
				localServer: false,
				openInShell: false
			},
			conversation,
			isGenerating: false,
			isWaitingForSlot: false,
			isCompacting: false,
			contextNotice: null,
			streamingContent: '',
			errorMessage: null,
			errorTurnId: null,
			searchSteps: [],
			sourceUrls: [],
			exhaustiveResearch: false,
			lastTurnFailed: false,
			queuedForStartup: false,
			activeRun: {
				steering: [],
				steeringDelivered: [],
				returnedText: [],
				returnedImages: [],
				takeReturned: () => ({ text: [], images: [] })
			},
			remembered: false,
			isRemote: false,
			renderStreamingHtml: () => '',
			setExhaustiveResearch: vi.fn(),
			createConversation: vi.fn(),
			sendMessage,
			continueTurn: vi.fn(async () => true),
			cancelGeneration: vi.fn(),
			retryLastTurn: vi.fn(async () => {}),
			setMemoryEnabled: vi.fn(async () => {}),
			addLocalNote: vi.fn(),
			hasDraft: () => false,
			takeDraft: () => null
		} as unknown as import('#lib/chat/source.ts').ChatSource;
	}

	const controls = [
		'.workingdir-btn',
		'.capture-btn',
		'.open-shell-btn',
		'.research-toggle',
		'.incognito-toggle',
		'.mic-btn'
	];

	beforeEach(() => {
		vi.clearAllMocks();
		vi.mocked(getActiveConversation).mockReturnValue(conversation);
	});

	it('hides every control whose capability is off, and sends through the source', async () => {
		const send = vi.fn(async () => true);
		const { container } = render(ChatView, { source: remoteSource(send) });
		for (const sel of controls) expect(container.querySelector(sel), sel).toBeNull();
		// Its own model answers: this computer's server isn't waited for.
		const box = screen.getByRole('textbox') as HTMLTextAreaElement;
		expect(box.disabled).toBe(false);
		await fireEvent.input(box, { target: { value: 'hello there' } });
		await fireEvent.click(screen.getByRole('button', { name: 'Send' }));
		await vi.waitFor(() => expect(send).toHaveBeenCalled());
		expect((send.mock.calls[0] as unknown[])[0]).toBe('hello there');
		expect(vi.mocked(sendMessage)).not.toHaveBeenCalled();
	});

	it('names the computer a chat runs on, and leaves its skills to it', () => {
		const source = Object.assign(remoteSource(), { peer: { id: 'desk', name: 'desk-pc' } });
		const { container } = render(ChatView, { source });
		screen.getByText('Runs on desk-pc');
		expect(container.querySelector('.workingdir-btn')).toBeNull();
		expect(container.querySelector('.research-toggle')).toBeNull();
	});

	it("offers a spoken conversation in this computer's chats only", async () => {
		const items = async (props: { source?: ReturnType<typeof remoteSource> }) => {
			const { container, unmount } = render(ChatView, props);
			await fireEvent.contextMenu(container.querySelector('.mic-btn')!);
			const names = screen
				.queryAllByRole<HTMLButtonElement>('menuitemcheckbox')
				.map((i) => `${i.textContent?.trim()}${i.disabled ? ' (disabled)' : ''}`);
			unmount();
			return names;
		};
		const there = Object.assign(remoteSource(), { peer: { id: 'desk', name: 'desk-pc' } });
		Object.assign(there.capabilities, { mic: true });
		expect(await items({})).toEqual(['Constant listening', 'Conversation']);
		expect(await items({ source: there })).toEqual([
			'Constant listening',
			'Conversation (disabled)'
		]);
	});

	describe('dropped audio', () => {
		const HASH = 'a'.repeat(64);
		const dropSong = () =>
			drag.drop!({
				payload: { type: 'drop', position: { x: 0, y: 0 }, paths: ['/music/song.mp3'] }
			});
		const desk = (send = vi.fn(async () => true)) =>
			Object.assign(remoteSource(send), { peer: { id: 'desk', name: 'desk-pc' } });

		it("is refused for another computer's chat", () => {
			vi.mocked(invoke).mockClear();
			render(ChatView, { source: desk() });
			dropSong();
			expect(getToasts().at(-1)?.message).toBe("Audio can't be sent to desk-pc.");
			expect(invoke).not.toHaveBeenCalledWith('audio_store_dropped', expect.anything());
			expect(screen.queryByText('song.mp3')).toBeNull();
		});

		it("attached here stays here when another computer's chat is opened", async () => {
			vi.mocked(invoke).mockImplementation(
				invokeRouter({ audio_store_dropped: { hash: HASH } }, null)
			);
			const here = remoteSource();
			const send = vi.fn(async () => true);
			const { rerender } = render(ChatView, { source: here });
			dropSong();
			await screen.findByText('song.mp3');

			await rerender({ source: desk(send) });
			expect(screen.queryByText('song.mp3')).toBeNull();
			const box = screen.getByRole('textbox');
			await fireEvent.input(box, { target: { value: 'hello there' } });
			await fireEvent.click(screen.getByRole('button', { name: 'Send' }));
			await vi.waitFor(() => expect(send).toHaveBeenCalled());
			expect((send.mock.calls[0] as unknown[])[0]).toBe('hello there');

			await rerender({ source: here });
			screen.getByText('song.mp3');
		});
	});

	it('shows them for this computer', () => {
		const { container } = render(ChatView);
		for (const sel of ['.workingdir-btn', '.capture-btn', '.open-shell-btn', '.research-toggle'])
			expect(container.querySelector(sel), sel).not.toBeNull();
	});
});
