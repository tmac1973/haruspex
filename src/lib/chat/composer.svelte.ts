/**
 * What the Chat view's message box holds: the text, what's attached and the
 * message being edited. It lives here because the view is unmounted while
 * another tab shows. Nothing is saved, so a reload empties it.
 */
import type { AttachedAudio } from '#lib/audio/attached.ts';
import { localChatSource } from '#lib/stores/chat.svelte.ts';
import { createPendingAudio, type PendingAudioList } from '#lib/utils/pendingAudio.svelte.ts';
import { createPendingImages } from '#lib/utils/pendingImages.svelte.ts';

/**
 * The message Edit put back in the box: sending cuts the conversation there
 * first. What the box held before comes back on Cancel.
 */
export interface ChatEdit {
	conversationId: string;
	index: number;
	before: { text: string; images: string[]; audio: AttachedAudio[] };
}

class ChatComposer {
	text = $state('');
	editing = $state<ChatEdit | null>(null);
	/** Images attached (drag-drop / paste) for the next message. */
	readonly images = createPendingImages();

	// Audio for the next message, already in the audio cache. A message names it
	// by its place in one computer's cache, so each computer has its own list:
	// what was attached here doesn't follow the user into another's chat.
	private audioLists: Record<string, PendingAudioList> = {};

	/** The audio attached for chats on `computer`: a paired one's id, or this one. */
	audioFor(computer = 'here'): PendingAudioList {
		// Only this computer's chats take audio, so its conversation is the one to link.
		return (this.audioLists[computer] ??= createPendingAudio(() => ({
			conversationId: localChatSource.conversation?.id
		})));
	}
}

export const chatComposer = new ChatComposer();
