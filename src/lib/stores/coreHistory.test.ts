import { describe, expect, it } from 'vitest';
import type { ChatMessage } from '#lib/api.ts';
import { toTurnHistory } from './coreHistory.ts';

describe('toTurnHistory', () => {
	it('keeps a turn whole: the call, its result and the answer', () => {
		const thread: ChatMessage[] = [
			{ role: 'user', content: 'what is in notes.txt?' },
			{
				role: 'assistant',
				content: '',
				tool_calls: [
					{
						id: 'call-1',
						type: 'function',
						function: { name: 'fs_read_text', arguments: '{"path":"notes.txt"}' }
					}
				]
			},
			{ role: 'tool', tool_call_id: 'call-1', content: 'buy milk' },
			{ role: 'assistant', content: 'A shopping note.' }
		];

		expect(toTurnHistory(thread)).toEqual([
			{ role: 'user', content: 'what is in notes.txt?' },
			{
				role: 'assistant',
				content: '',
				toolCalls: [
					{
						id: 'call-1',
						type: 'function',
						function: { name: 'fs_read_text', arguments: '{"path":"notes.txt"}' }
					}
				]
			},
			{ role: 'tool', content: 'buy milk', toolCallId: 'call-1' },
			{ role: 'assistant', content: 'A shopping note.' }
		]);
	});

	it('sends a message with a picture in the form core reads pictures from', () => {
		const [sent] = toTurnHistory([
			{
				role: 'user',
				content: [
					{ type: 'text', text: 'what is this?' },
					{ type: 'image_url', image_url: { url: 'data:image/png;base64,AAAA' } }
				]
			}
		]);

		expect(sent.content.startsWith('\x00MM\x00')).toBe(true);
		expect(JSON.parse(sent.content.slice(4))).toEqual([
			{ type: 'text', text: 'what is this?' },
			{ type: 'image_url', image_url: { url: 'data:image/png;base64,AAAA' } }
		]);
	});

	it('leaves the call fields off a message that has none', () => {
		const [sent] = toTurnHistory([{ role: 'assistant', content: 'hello', tool_calls: [] }]);
		expect(sent).toEqual({ role: 'assistant', content: 'hello' });
	});
});
