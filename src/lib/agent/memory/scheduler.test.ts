import { describe, it, expect, vi, beforeEach } from 'vitest';
import { invoke } from '@tauri-apps/api/core';

const mocks = vi.hoisted(() => ({ memoryEnabled: true }));

vi.mock('#lib/debugLog.ts', async (importOriginal) =>
	(await import('#lib/testing/debugLog.ts')).mockDebugLog(importOriginal)
);
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => ({ memoryEnabled: mocks.memoryEnabled })
	})
);

import { logDebug } from '#lib/debugLog.ts';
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
		await vi.waitFor(() =>
			expect(logDebug).toHaveBeenCalledWith('memory', 'asking for an extraction pass failed', {
				error: 'no core'
			})
		);
	});
});

describe('cancelAllExtraction', () => {
	it('asks core to drop every pending pass', () => {
		cancelAllExtraction();
		expect(invoke).toHaveBeenCalledWith('memory_extract_cancel');
	});
});
