import type { StreamChunk } from '#lib/api.ts';
import { stripThinkBlocks } from '#lib/markdown.ts';

/**
 * Per-turn memo of whether the buffer ends inside an open think block, so
 * `appendStreamDelta` doesn't have to scan the whole accumulated buffer on
 * every delta (O(n²) over a long turn). Purely an optimization: with no
 * state passed, behavior falls back to buffer scans.
 */
export interface ThinkStreamState {
	inThink: boolean;
}

export function createThinkStreamState(): ThinkStreamState {
	return { inThink: false };
}

/** True when the buffer's last `<think>` has no `</think>` after it. */
function endsInThink(buf: string): boolean {
	return buf.lastIndexOf('<think>') > buf.lastIndexOf('</think>');
}

/**
 * Fold one streaming delta into an accumulating buffer, wrapping each run of
 * reasoning tokens in a `<think>…</think>` block ahead of the visible content
 * that follows it. Reasoning that comes after content (the next model call of
 * a turn with tools, or a model that thinks again mid-answer) opens a new
 * block, so it never reaches the answer. Shared by every turn driver (chat /
 * shell / ephemeral) so the think-block bookkeeping lives in one place.
 */
export function appendStreamDelta(
	buf: string,
	delta: StreamChunk['delta'],
	state?: ThinkStreamState
): string {
	// OpenRouter normalizes reasoning to `reasoning` (string) with an alias
	// `reasoning_content`; take whichever is present so the think-stream panel
	// renders for both local llama.cpp reasoning models and OpenRouter ones.
	const reasoning = delta.reasoning_content ?? delta.reasoning;
	if (reasoning) {
		if (!(state ? state.inThink : endsInThink(buf))) {
			buf += '<think>';
			if (state) state.inThink = true;
		}
		buf += reasoning;
	}
	if (delta.content) {
		if (state ? state.inThink : endsInThink(buf)) {
			buf += '</think>\n\n';
			if (state) state.inThink = false;
		}
		buf += delta.content;
	}
	return buf;
}

/**
 * True when a streaming buffer holds visible ANSWER text — not just an
 * in-progress `<think>…` reasoning block. While the model is only reasoning the
 * buffer is an unclosed `<think>…` (the closing tag is added by `appendStreamDelta`
 * once real content arrives), which renders to nothing. Callers use this to keep
 * showing the "thinking" indicator (bouncing dots) during reasoning instead of an
 * empty blinking cursor, and to switch to the streamed answer only once it exists.
 */
export function hasStreamingAnswer(buf: string): boolean {
	return stripThinkBlocks(buf).trim().length > 0;
}
