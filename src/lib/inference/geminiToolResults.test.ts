import { describe, it, expect } from 'vitest';
import type { ChatMessage } from '#lib/api.ts';
import { geminiToolContent, isGeminiModel, wrapToolResultsForGemini } from './geminiToolResults';

// The two results from #1446, as Haruspex recorded them.
const GREP =
	'internal/generation/catalog.go:332: \t\t{Slot: "llm", Repo: "Qwen/Qwen3-VL-4B-Instruct-GGUF", File: "Qwen3VL-4B-Instruct-Q8_0.gguf", Bytes: 4280406144},';
const STDOUT =
	'Exit code: 0 (467ms)\n=== repo license: apache-2.0 ===\n{\n  "license": "apache-2.0"\n}';

describe('isGeminiModel', () => {
	it('knows Gemini by any provider’s name for it', () => {
		for (const id of ['google/gemini-4-neon', 'gemini-2.5-pro', 'models/gemini-3-flash']) {
			expect(isGeminiModel(id), id).toBe(true);
		}
		for (const id of ['google/gemma-3-27b', 'tcclaviger/Qwen3.8-Flash', 'geminiish', '']) {
			expect(isGeminiModel(id), id).toBe(false);
		}
	});
});

describe('geminiToolContent', () => {
	it('wraps text so no object inside it stands in for the whole', () => {
		for (const text of [GREP, STDOUT, 'plain', '']) {
			const out = geminiToolContent(text) as string;
			expect(JSON.parse(out)).toEqual({ output: text });
		}
	});

	it('sends a result that is a JSON object as it is', () => {
		const error = '{"error":"path escapes working directory"}';
		expect(geminiToolContent(error)).toBe(error);
		expect(JSON.parse(geminiToolContent('[1, 2]') as string)).toEqual({ output: '[1, 2]' });
	});

	it('joins text parts, and leaves a result with a picture alone', () => {
		const text = geminiToolContent([
			{ type: 'text', text: 'a {b: 1}' },
			{ type: 'text', text: ' c' }
		]);
		expect(JSON.parse(text as string)).toEqual({ output: 'a {b: 1} c' });
		const withImage = [
			{ type: 'text' as const, text: 'shot' },
			{ type: 'image_url' as const, image_url: { url: 'data:image/png;base64,x' } }
		];
		expect(geminiToolContent(withImage)).toBe(withImage);
	});
});

describe('wrapToolResultsForGemini', () => {
	it('changes tool results only', () => {
		const messages: ChatMessage[] = [
			{ role: 'user', content: 'find {x}' },
			{ role: 'tool', tool_call_id: 'c1', content: GREP }
		];
		const out = wrapToolResultsForGemini(messages);
		expect(out[0]).toBe(messages[0]);
		expect(out[1]).toMatchObject({ role: 'tool', tool_call_id: 'c1' });
		expect(JSON.parse(out[1].content as string)).toEqual({ output: GREP });
		expect(messages[1].content).toBe(GREP);
	});
});
