/**
 * Tool results for Gemini, wrapped so the model reads them as sent.
 *
 * Gemini takes a tool result as a JSON object (`functionResponse.response`),
 * and the OpenAI-compatible route to it (seen on OpenRouter → Google Vertex)
 * makes one from our text by parsing the first `{…}` it finds in it: a
 * `code_grep` line holding a Go struct literal reached the model as
 * `{Bytes, File, Repo, Slot}` with the path and line gone, and a command's
 * output ending in a JSON block reached it as that block alone (#1446). Text
 * that is already a JSON object goes through whole, so a result is sent as
 * `{"output": "<text>"}` unless it is one.
 */
import type { ChatMessage, MessageContent } from '#lib/api.ts';

/** Whether `model` is one of Google's Gemini models, by any provider's name for it. */
export function isGeminiModel(model: string): boolean {
	return /(^|[/:])gemini\b/i.test(model.trim());
}

function isJsonObject(text: string): boolean {
	const trimmed = text.trim();
	if (!trimmed.startsWith('{')) return false;
	try {
		const parsed: unknown = JSON.parse(trimmed);
		return !!parsed && typeof parsed === 'object' && !Array.isArray(parsed);
	} catch {
		return false;
	}
}

/** One tool result's content, as Gemini should get it. */
export function geminiToolContent(content: MessageContent): MessageContent {
	let text: string;
	if (typeof content === 'string') {
		text = content;
	} else {
		// A picture can't be wrapped; text parts alone are joined, as the provider would.
		if (content.some((p) => p.type !== 'text')) return content;
		text = content.map((p) => (p.type === 'text' ? p.text : '')).join('');
	}
	return isJsonObject(text) ? text : JSON.stringify({ output: text });
}

/** `messages` with every tool result wrapped for Gemini. */
export function wrapToolResultsForGemini(messages: ChatMessage[]): ChatMessage[] {
	return messages.map((m) =>
		m.role === 'tool' ? { ...m, content: geminiToolContent(m.content) } : m
	);
}
