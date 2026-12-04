import test from 'node:test';
import assert from 'node:assert/strict';
import { generateRpcSource } from './gen-ipc-rpc.mjs';

test('generates plain, zero-arg, and void RPC wrappers with sorted imports', () => {
	const source = generateRpcSource({
		commands: [
			{
				name: 'inference_queue_snapshot',
				args: null,
				channel: null,
				ret: 'Array<TicketDto>',
				imports: ['TicketDto']
			},
			{
				name: 'inference_acquire',
				args: 'InferenceAcquireArgs',
				channel: null,
				ret: 'TicketDto',
				imports: ['InferenceAcquireArgs', 'TicketDto']
			},
			{
				name: 'inference_heartbeat',
				args: 'InferenceHeartbeatArgs',
				channel: null,
				ret: 'void',
				imports: ['InferenceHeartbeatArgs']
			}
		]
	});

	assert.match(source, /import \{ callRpc \} from '#lib\/ipc\/transport\.ts';/);
	assert.doesNotMatch(source, /Channel/);
	assert.match(source, /import type \{ InferenceAcquireArgs \} from '#lib\/ipc\/gen\/InferenceAcquireArgs\.ts';/);
	assert.match(source, /import type \{ TicketDto \} from '#lib\/ipc\/gen\/TicketDto\.ts';/);
	assert.match(
		source,
		/inference_acquire\(args: InferenceAcquireArgs\): Promise<TicketDto> \{\n\t\treturn callRpc<TicketDto>\(IPC\.inference_acquire, \{ \.\.\.args \}\);/
	);
	assert.match(
		source,
		/inference_heartbeat\(args: InferenceHeartbeatArgs\): Promise<void> \{\n\t\treturn callRpc<void>\(IPC\.inference_heartbeat, \{ \.\.\.args \}\);/
	);
	assert.match(
		source,
		/inference_queue_snapshot\(\): Promise<Array<TicketDto>> \{\n\t\treturn callRpc<Array<TicketDto>>\(IPC\.inference_queue_snapshot\);/
	);
});

test('generates Channel<Item> streaming wrappers and imports Channel', () => {
	const source = generateRpcSource({
		commands: [
			{
				name: 'chat_stream',
				args: 'ChatStreamArgs',
				channel: { param: 'onEvent', item: 'ChatStreamEvent' },
				ret: 'void',
				imports: ['ChatStreamArgs', 'ChatStreamEvent']
			}
		]
	});

	assert.match(source, /import \{ Channel, invoke \} from '@tauri-apps\/api\/core';/);
	assert.match(
		source,
		/chat_stream\(args: ChatStreamArgs, onEvent: \(item: ChatStreamEvent\) => void\): Promise<void> \{\n\t\tif \(!isTauriRuntime\(\)\) \{\n\t\t\treturn Promise\.reject\(new UnsupportedInBrowserError\(IPC\.chat_stream\)\);\n\t\t\}\n\t\tconst channel = new Channel<ChatStreamEvent>\(\);\n\t\tchannel\.onmessage = onEvent;\n\t\treturn invoke<void>\(IPC\.chat_stream, \{ \.\.\.args, onEvent: channel \}\);/
	);
});
