import { beforeEach, describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/svelte';
import ConversationIndicator from './ConversationIndicator.svelte';
import {
	getConversation,
	stopConversation,
	type Conversation
} from '#lib/audio/conversation/controller.svelte.ts';

vi.mock('#lib/audio/conversation/controller.svelte.ts', () => ({
	getConversation: vi.fn(() => null),
	stopConversation: vi.fn()
}));

const show = vi.fn();

beforeEach(() => {
	vi.clearAllMocks();
	vi.mocked(getConversation).mockReturnValue(null);
});

function talking(state: string, now: Partial<Conversation> = {}) {
	const target = { label: () => 'Why are there tides', show };
	vi.mocked(getConversation).mockReturnValue({ target, state, ...now } as unknown as Conversation);
}

describe('ConversationIndicator', () => {
	it('shows nothing without a conversation', () => {
		render(ConversationIndicator);
		expect(screen.queryByRole('button')).toBeNull();
	});

	it('names the state and the chat, and a click opens the chat', async () => {
		talking('Speaking');
		render(ConversationIndicator);
		const open = screen.getByRole('button', { name: /Speaking.*Why are there tides/ });
		await fireEvent.click(open);
		expect(show).toHaveBeenCalledTimes(1);
		expect(stopConversation).not.toHaveBeenCalled();
	});

	it('says how to end a pause, and looks quiet meanwhile', () => {
		talking("Paused. Say “I'm back”.", { paused: true });
		render(ConversationIndicator);
		expect(screen.getByRole('button', { name: /Paused\. Say “I'm back”\./ })).toBeTruthy();
		expect(screen.getByRole('group').classList).toContain('quiet');
	});

	it('turns it off with the ×', async () => {
		talking('Listening');
		render(ConversationIndicator);
		await fireEvent.click(screen.getByRole('button', { name: 'Turn the conversation off' }));
		expect(stopConversation).toHaveBeenCalledTimes(1);
		expect(show).not.toHaveBeenCalled();
	});
});
