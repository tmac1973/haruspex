import { describe, it, expect, vi, beforeEach } from 'vitest';
import { cleanup, render, screen, fireEvent, waitFor } from '@testing-library/svelte';
import MicButton from './MicButton.svelte';
import {
	cancelVoiceCapture,
	constantListeningAvailable,
	getPendingPhrases,
	getVoiceCaptureStatus,
	isListeningOwner,
	startListening,
	startVoiceCapture,
	stopAndTranscribe,
	stopListening,
	type VoiceCaptureStatus
} from '#lib/audio/voiceCapture.svelte.ts';
import {
	getConversation,
	startConversation,
	stopConversation,
	type Conversation
} from '#lib/audio/conversation/controller.svelte.ts';
import { conversationAvailable } from '#lib/audio/conversation/io.ts';
import type { ConversationTarget } from '#lib/audio/conversation/target.ts';
import { isTouchScreen } from '#lib/utils/touch.ts';

vi.mock('#lib/audio/conversation/controller.svelte.ts', () => ({
	getConversation: vi.fn(() => null),
	startConversation: vi.fn(async () => {}),
	stopConversation: vi.fn()
}));

vi.mock('#lib/audio/conversation/io.ts', () => ({ conversationAvailable: vi.fn(() => true) }));
vi.mock('#lib/utils/touch.ts', () => ({ isTouchScreen: vi.fn(() => false) }));

// The real capture module drives Tauri IPC; MicButton only needs the
// status getter and the start / stop / cancel actions.
vi.mock('#lib/audio/voiceCapture.svelte.ts', () => ({
	cancelVoiceCapture: vi.fn(async () => {}),
	constantListeningAvailable: vi.fn(() => true),
	getVoiceCaptureStatus: vi.fn(() => 'idle'),
	startVoiceCapture: vi.fn(async () => {}),
	stopAndTranscribe: vi.fn(async () => 'hello world'),
	getPendingPhrases: vi.fn(() => 0),
	isListeningOwner: vi.fn(() => false),
	registerDictationTarget: vi.fn(() => () => {}),
	startListening: vi.fn(async () => {}),
	stopListening: vi.fn(async () => {})
}));

// The component reads the status once through a $derived over the mocked
// getter, so each test sets the status BEFORE rendering.
function setStatus(status: VoiceCaptureStatus) {
	vi.mocked(getVoiceCaptureStatus).mockReturnValue(status);
}

beforeEach(() => {
	vi.clearAllMocks();
	setStatus('idle');
	vi.mocked(stopAndTranscribe).mockResolvedValue('hello world');
	vi.mocked(isListeningOwner).mockReturnValue(false);
	vi.mocked(getPendingPhrases).mockReturnValue(0);
	vi.mocked(getConversation).mockReturnValue(null);
	vi.mocked(conversationAvailable).mockReturnValue(true);
	vi.mocked(constantListeningAvailable).mockReturnValue(true);
	vi.mocked(isTouchScreen).mockReturnValue(false);
});

function renderMic(onTranscription = vi.fn()) {
	render(MicButton, { props: { onTranscription } });
	return { button: screen.getByRole('button'), onTranscription };
}

describe('MicButton keyboard operability', () => {
	it('Space keydown starts capture', async () => {
		const { button } = renderMic();
		await fireEvent.keyDown(button, { key: ' ' });
		expect(startVoiceCapture).toHaveBeenCalledTimes(1);
	});

	it('Enter keydown starts capture', async () => {
		const { button } = renderMic();
		await fireEvent.keyDown(button, { key: 'Enter' });
		expect(startVoiceCapture).toHaveBeenCalledTimes(1);
	});

	it('ignores key auto-repeat while held', async () => {
		const { button } = renderMic();
		await fireEvent.keyDown(button, { key: ' ', repeat: true });
		expect(startVoiceCapture).not.toHaveBeenCalled();
	});

	it('keyup stops, transcribes, and delivers the text', async () => {
		setStatus('recording');
		const { button, onTranscription } = renderMic();
		await fireEvent.keyUp(button, { key: ' ' });
		expect(stopAndTranscribe).toHaveBeenCalledTimes(1);
		await waitFor(() => expect(onTranscription).toHaveBeenCalledWith('hello world'));
	});

	it('Escape while recording cancels without transcribing', async () => {
		setStatus('recording');
		const { button, onTranscription } = renderMic();
		await fireEvent.keyDown(button, { key: 'Escape' });
		expect(cancelVoiceCapture).toHaveBeenCalledTimes(1);
		expect(stopAndTranscribe).not.toHaveBeenCalled();
		expect(onTranscription).not.toHaveBeenCalled();
	});

	it('blur while recording cancels without transcribing', async () => {
		setStatus('recording');
		const { button } = renderMic();
		await fireEvent.blur(button);
		expect(cancelVoiceCapture).toHaveBeenCalledTimes(1);
		expect(stopAndTranscribe).not.toHaveBeenCalled();
	});

	it('exposes recording state via aria-pressed', () => {
		setStatus('recording');
		const { button } = renderMic();
		expect(button.getAttribute('aria-pressed')).toBe('true');
	});
});

describe('MicButton constant listening', () => {
	const dictation = { getText: () => '', setText: () => {}, send: async () => true };

	it('offers no menu without a composer to dictate into', async () => {
		const { button } = renderMic();
		await fireEvent.contextMenu(button);
		expect(screen.queryByRole('menuitemcheckbox')).toBeNull();
	});

	it('right-click → Constant listening starts it for this composer', async () => {
		render(MicButton, { props: { onTranscription: vi.fn(), dictation } });
		const button = screen.getByRole('button');
		await fireEvent.mouseDown(button, { button: 2 });
		expect(startVoiceCapture).not.toHaveBeenCalled();
		await fireEvent.contextMenu(button);
		await fireEvent.click(screen.getByRole('menuitemcheckbox', { name: /Constant listening/ }));
		expect(startListening).toHaveBeenCalledWith(expect.any(Symbol), dictation);
	});

	it('offers no constant listening in a browser, which records push-to-talk only', async () => {
		vi.mocked(constantListeningAvailable).mockReturnValueOnce(false);
		render(MicButton, { props: { onTranscription: vi.fn(), dictation } });
		const button = screen.getByRole('button');
		await fireEvent.contextMenu(button);
		expect(screen.queryByRole('menuitemcheckbox')).toBeNull();
		expect(button.getAttribute('title')).toBe('Hold to talk (or hold F2)');
	});

	it('a click while listening stops it instead of push-to-talk', async () => {
		setStatus('listening');
		vi.mocked(isListeningOwner).mockReturnValue(true);
		render(MicButton, { props: { onTranscription: vi.fn(), dictation, disabled: true } });
		const button = screen.getByRole('button');
		expect(button.getAttribute('aria-pressed')).toBe('true');
		expect((button as HTMLButtonElement).disabled).toBe(false);
		await fireEvent.mouseDown(button, { button: 0 });
		expect(stopListening).toHaveBeenCalledTimes(1);
		expect(startVoiceCapture).not.toHaveBeenCalled();
	});

	it('switching conversation stops its listening', async () => {
		setStatus('listening');
		vi.mocked(isListeningOwner).mockReturnValue(true);
		const { rerender } = render(MicButton, {
			props: { onTranscription: vi.fn(), dictation, contextKey: 'a' }
		});
		expect(stopListening).not.toHaveBeenCalled();
		await rerender({ onTranscription: vi.fn(), dictation, contextKey: 'b' });
		await waitFor(() => expect(stopListening).toHaveBeenCalledTimes(1));
	});
});

describe('MicButton conversation', () => {
	const dictation = { getText: () => '', setText: () => {}, send: async () => true };
	const target = { surface: 'chat', key: 'a', label: () => 'Tides' } as ConversationTarget;
	const conversationTarget = () => target;

	/** The window's conversation, as the button sees it. */
	function talking(now: Partial<Conversation> = {}) {
		const state = {
			target,
			activity: 'listening',
			state: 'Listening',
			held: false,
			paused: false,
			transcribing: false,
			clickSilences: false,
			silence: vi.fn(),
			...now
		};
		setStatus('conversation');
		vi.mocked(getConversation).mockReturnValue(state as unknown as Conversation);
		return state;
	}

	function renderChat(props: object = {}) {
		const own = { surface: 'chat' as const, contextKey: 'a', conversationTarget };
		const all = { onTranscription: vi.fn(), dictation, ...own, ...props };
		render(MicButton, { props: all });
		return screen.getByRole('button');
	}

	async function menuOf(button: HTMLElement) {
		await fireEvent.contextMenu(button);
		const item = (name: RegExp) =>
			screen.queryByRole<HTMLButtonElement>('menuitemcheckbox', { name });
		return { listening: item(/Constant listening/), conversation: item(/Conversation/) };
	}

	it('starts from the menu with the composer’s chat', async () => {
		const button = renderChat();
		expect(button.title).toContain('or a conversation');
		const { conversation } = await menuOf(button);
		expect(conversation!.getAttribute('aria-checked')).toBe('false');
		await fireEvent.click(conversation!);
		expect(startConversation).toHaveBeenCalledWith(conversationTarget);
		expect(screen.queryByRole('menu')).toBeNull();
	});

	it('is not in the menu without a target', async () => {
		expect((await menuOf(renderChat({ conversationTarget: undefined }))).conversation).toBeNull();
	});

	it('is there but disabled for another computer’s chat, and says why', async () => {
		const button = renderChat({ elsewhere: true });
		expect(button.title).toBe('Hold to talk (or hold F2) · right-click for constant listening');
		const { listening, conversation } = await menuOf(button);
		expect(listening!.disabled).toBe(false);
		expect(conversation!.disabled).toBe(true);
		expect(conversation!.title).toBe("Conversation works with this computer's sessions.");
	});

	it('is not in the menu of a page that can hold none', async () => {
		vi.mocked(conversationAvailable).mockReturnValue(false);
		expect((await menuOf(renderChat({ elsewhere: true }))).conversation).toBeNull();
		cleanup();
		const button = renderChat();
		const { listening, conversation } = await menuOf(button);
		expect(listening).not.toBeNull();
		expect(conversation).toBeNull();
		expect(button.title).toBe('Hold to talk (or hold F2) · right-click for constant listening');
	});

	it('is alone in the menu in a browser, which has no constant listening', async () => {
		vi.mocked(constantListeningAvailable).mockReturnValue(false);
		const button = renderChat();
		expect(button.title).toBe('Hold to talk (or hold F2) · right-click for a conversation');
		const { listening, conversation } = await menuOf(button);
		expect(listening).toBeNull();
		expect(conversation!.disabled).toBe(false);
	});

	describe('on a touch screen, which can’t right-click', () => {
		const arrow = () =>
			screen.queryByRole<HTMLButtonElement>('button', { name: 'More ways to talk' });
		const mic = { onTranscription: vi.fn(), surface: 'chat' as const, contextKey: 'a' };

		beforeEach(() => {
			vi.mocked(constantListeningAvailable).mockReturnValue(false);
			vi.mocked(isTouchScreen).mockReturnValue(true);
		});

		it('starts from the menu that an arrow opens', async () => {
			render(MicButton, { props: { ...mic, conversationTarget } });
			await fireEvent.click(arrow()!);
			expect(screen.getAllByRole('menuitemcheckbox')).toHaveLength(1);
			await fireEvent.click(screen.getByRole('menuitemcheckbox', { name: /Conversation/ }));
			expect(startConversation).toHaveBeenCalledWith(conversationTarget);
			expect(startVoiceCapture).not.toHaveBeenCalled();
			expect(screen.queryByRole('menu')).toBeNull();
		});

		it('closes the menu with a tap elsewhere', async () => {
			render(MicButton, { props: { ...mic, conversationTarget } });
			await fireEvent.click(arrow()!);
			expect(screen.queryByRole('menu')).not.toBeNull();
			await fireEvent.click(document.body);
			expect(screen.queryByRole('menu')).toBeNull();
		});

		it('has no arrow where the menu would be empty', () => {
			render(MicButton, { props: mic });
			expect(arrow()).toBeNull();
		});

		it('has one that does nothing beside a mic that another chat uses', () => {
			talking();
			render(MicButton, { props: { ...mic, contextKey: 'b', conversationTarget } });
			expect(arrow()!.disabled).toBe(true);
		});
	});

	it('is disabled during constant listening', async () => {
		setStatus('listening');
		vi.mocked(isListeningOwner).mockReturnValue(true);
		const { listening, conversation } = await menuOf(renderChat());
		expect(conversation!.disabled).toBe(true);
		expect(listening!.disabled).toBe(false);
	});

	it('disables constant listening, and its own item turns it off', async () => {
		talking();
		const { listening, conversation } = await menuOf(renderChat());
		expect(listening!.disabled).toBe(true);
		expect(conversation!.getAttribute('aria-checked')).toBe('true');
		await fireEvent.click(conversation!);
		expect(stopConversation).toHaveBeenCalledTimes(1);
		expect(startConversation).not.toHaveBeenCalled();
	});

	it('turns off with a click on its composer’s mic, whose title names it', async () => {
		talking();
		const button = renderChat({ disabled: true });
		expect(button.title).toBe('Conversation in “Tides”: Listening · click to turn it off');
		expect((button as HTMLButtonElement).disabled).toBe(false);
		expect(button.getAttribute('aria-pressed')).toBe('true');
		await fireEvent.mouseDown(button, { button: 0 });
		await fireEvent.mouseUp(button, { button: 0 });
		expect(stopConversation).toHaveBeenCalledTimes(1);
		expect(startVoiceCapture).not.toHaveBeenCalled();
		expect(stopAndTranscribe).not.toHaveBeenCalled();
	});

	it.each([
		['tab', { surface: 'shell' }],
		['chat of the same tab', { contextKey: 'b' }],
		['computer’s chat', { elsewhere: true }]
	])('leaves the mic of another %s off, and says who has it', async (_, props) => {
		const conversation = talking({ activity: 'speaking', transcribing: true, clickSilences: true });
		const button = renderChat(props);
		expect(button.title).toBe('The conversation in “Tides” uses the microphone');
		expect((button as HTMLButtonElement).disabled).toBe(true);
		expect(button.getAttribute('aria-pressed')).toBe('false');
		expect(rings(button)).toEqual({ own: [], spins: false });
		await fireEvent.mouseDown(button, { button: 0 });
		expect(conversation.silence).not.toHaveBeenCalled();
		expect(stopConversation).not.toHaveBeenCalled();
		expect(startVoiceCapture).not.toHaveBeenCalled();
	});

	it('says how to end a pause, and looks as it does on hold', () => {
		talking({ paused: true, state: "Paused. Say “I'm back”." });
		const button = renderChat();
		expect(button.title).toBe(
			"Conversation in “Tides”: Paused. Say “I'm back”. · click to turn it off"
		);
		expect(rings(button).own).toEqual(['talk-held']);
	});

	it('shows on a composer’s mic again when its chat comes back', async () => {
		talking();
		const props = { onTranscription: vi.fn(), surface: 'chat' as const };
		const { rerender } = render(MicButton, { props: { ...props, contextKey: 'b' } });
		const button = screen.getByRole('button');
		expect(rings(button).own).toEqual([]);
		await rerender({ ...props, contextKey: 'a' });
		expect(rings(button).own).toEqual(['talk-listening']);
		expect((button as HTMLButtonElement).disabled).toBe(false);
	});

	it('is silenced by a click while it speaks and can’t be talked over', async () => {
		const conversation = talking({ activity: 'speaking', state: 'Speaking', clickSilences: true });
		const button = renderChat();
		expect(button.title).toBe('Conversation in “Tides”: Speaking · click to silence it');
		await fireEvent.mouseDown(button, { button: 0 });
		expect(conversation.silence).toHaveBeenCalledTimes(1);
		expect(stopConversation).not.toHaveBeenCalled();
	});

	it('can be turned off while it starts', async () => {
		talking({ activity: 'starting', state: 'Downloading…' });
		const button = renderChat();
		expect(button.querySelector('.spinner')).not.toBeNull();
		expect(button.title).toContain('Downloading…');
		await fireEvent.mouseDown(button, { button: 0 });
		expect(stopConversation).toHaveBeenCalledTimes(1);
	});

	const rings = (button: HTMLElement) => ({
		own: [...button.classList].filter((c) => c.startsWith('talk-')),
		spins: button.querySelector('.pending-ring') !== null
	});

	it.each(['listening', 'hearing', 'working', 'speaking', 'asking'] as const)(
		'has a ring of its own while %s',
		(activity) => {
			talking({ activity });
			expect(rings(renderChat())).toEqual({ own: [`talk-${activity}`], spins: false });
		}
	);

	it('spins its ring in place of the state’s while a phrase is written down', () => {
		talking({ activity: 'working', transcribing: true });
		expect(rings(renderChat())).toEqual({ own: [], spins: true });
	});

	it('shows a hold before anything else', () => {
		talking({ activity: 'speaking', transcribing: true, held: true });
		expect(rings(renderChat())).toEqual({ own: ['talk-held'], spins: false });
	});
});
