import { describe, it, expect, vi, beforeEach } from 'vitest';
import { invoke } from '@tauri-apps/api/core';

const mocks = vi.hoisted(() => ({ memoryEnabled: true }));

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => undefined) }));
vi.mock('#lib/debugLog.ts', async (importOriginal) =>
	(await import('#lib/testing/debugLog.ts')).mockDebugLog(importOriginal)
);
vi.mock('#lib/stores/settings.ts', () => ({
	getSettings: () => ({ memoryEnabled: mocks.memoryEnabled })
}));

import { cancelAllExtraction, noteConversationLeft } from './scheduler';

beforeEach(() => {
	vi.clearAllMocks();
	mocks.memoryEnabled = true;
});

describe('noteConversationLeft', () => {
	it('asks core to distil the conversation just left', () => {
		noteConversationLeft('conv-1');
		expect(invoke).toHaveBeenCalledWith('memory_extract_now', { conversationId: 'conv-1' });
	});

	it('ignores a null conversation', () => {
		noteConversationLeft(null);
		expect(invoke).not.toHaveBeenCalled();
	});

	it('does nothing while memory is off', () => {
		mocks.memoryEnabled = false;
		noteConversationLeft('conv-1');
		expect(invoke).not.toHaveBeenCalled();
	});

	it('swallows a failure: the next trigger picks the turns up', async () => {
		vi.mocked(invoke).mockRejectedValueOnce(new Error('no core'));
		expect(() => noteConversationLeft('conv-1')).not.toThrow();
		await Promise.resolve();
	});
});

describe('cancelAllExtraction', () => {
	it('asks core to drop every pending pass', () => {
		cancelAllExtraction();
		expect(invoke).toHaveBeenCalledWith('memory_extract_cancel');
	});
});
