import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const h = vi.hoisted(() => ({
	staged: [] as File[],
	rpc: [] as { command: string; args?: Record<string, unknown> }[],
	answer: { text: 'Hello there.', notice: null }
}));

vi.mock('#lib/ipc/upload.ts', () => ({
	stageFile: async (file: File) => {
		h.staged.push(file);
		return 'up-1';
	}
}));
vi.mock('#lib/ipc/transport.ts', () => ({
	callRpc: async (command: string, args?: Record<string, unknown>) => {
		h.rpc.push({ command, args });
		return h.answer;
	}
}));

import {
	MIN_CLIP_MS,
	browserMicUnavailable,
	cancelBrowserRecording,
	clipName,
	startBrowserRecording,
	stopBrowserRecording
} from './browserMic.ts';

/** A MediaRecorder that hands over one chunk when stopped. */
class FakeRecorder extends EventTarget {
	state: 'inactive' | 'recording' = 'inactive';
	mimeType = 'audio/webm;codecs=opus';
	start() {
		this.state = 'recording';
	}
	stop() {
		this.state = 'inactive';
		const data = Object.assign(new Event('dataavailable'), {
			data: new Blob(['abc'], { type: this.mimeType })
		});
		this.dispatchEvent(data);
		this.dispatchEvent(new Event('stop'));
	}
}

const stopTrack = vi.fn();
const SPEECH = { model: 'nano' as const, language: 'de' };

beforeEach(() => {
	h.staged = [];
	h.rpc = [];
	stopTrack.mockClear();
	vi.useFakeTimers({ toFake: ['Date'] });
	Object.defineProperty(window, 'isSecureContext', { value: true, configurable: true });
	vi.stubGlobal('MediaRecorder', FakeRecorder);
	Object.defineProperty(navigator, 'mediaDevices', {
		configurable: true,
		value: {
			getUserMedia: async () => ({ getTracks: () => [{ stop: stopTrack }] })
		}
	});
});

afterEach(() => {
	vi.useRealTimers();
	vi.unstubAllGlobals();
});

describe('push-to-talk in a browser', () => {
	it('sends the clip to be transcribed and returns the text', async () => {
		await startBrowserRecording();
		vi.advanceTimersByTime(MIN_CLIP_MS + 100);
		expect(await stopBrowserRecording(SPEECH)).toEqual({ text: 'Hello there.', notice: null });
		expect(h.staged[0].name).toBe('dictation.webm');
		expect(h.rpc).toEqual([
			{
				command: 'voice_transcribe_upload',
				args: { upload: 'up-1', model: 'nano', language: 'de' }
			}
		]);
		// The microphone is let go.
		expect(stopTrack).toHaveBeenCalled();
	});

	it('sends nothing for a tap, or for a cancelled recording', async () => {
		await startBrowserRecording();
		expect((await stopBrowserRecording(SPEECH)).text).toBe('');
		await startBrowserRecording();
		vi.advanceTimersByTime(MIN_CLIP_MS + 100);
		await cancelBrowserRecording();
		expect((await stopBrowserRecording(SPEECH)).text).toBe('');
		expect(h.staged).toHaveLength(0);
		expect(stopTrack).toHaveBeenCalledTimes(2);
	});

	it('says why it cannot record', () => {
		Object.defineProperty(window, 'isSecureContext', { value: false, configurable: true });
		expect(browserMicUnavailable()).toMatch(/HTTPS/);
	});

	it('names the clip after its format', () => {
		expect(clipName('audio/mp4')).toBe('dictation.mp4');
		expect(clipName('audio/ogg;codecs=opus')).toBe('dictation.ogg');
		expect(clipName('')).toBe('dictation.webm');
	});
});
