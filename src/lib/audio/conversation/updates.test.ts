import { beforeEach, describe, expect, it, vi } from 'vitest';
import { WorkingUpdates } from '#lib/audio/conversation/updates.ts';

let told: string[];
let may: boolean;
let written: boolean;
let screen: boolean;
let updates: WorkingUpdates;

const wait = (seconds: number) => vi.advanceTimersByTime(seconds * 1000);
const step = (stepId: string, toolName: string, status = 'running', label = '') =>
	updates.step({ stepId, toolName, status, label, detail: null });

beforeEach(() => {
	vi.useFakeTimers();
	told = [];
	may = true;
	written = false;
	screen = false;
	updates = new WorkingUpdates({
		mayTell: () => may,
		waitsForAnswer: () => written,
		needsScreen: () => screen,
		// Said in no time.
		tell: (text) => {
			told.push(text);
			updates.quiet();
		}
	});
	return () => vi.useRealTimers();
});

describe('WorkingUpdates', () => {
	it('makes one remark for each message, another each time', () => {
		for (let i = 0; i < 4; i++) {
			updates.asked();
			wait(2.9);
			expect(told).toHaveLength(i);
			wait(0.2);
			expect(told).toHaveLength(i + 1);
			wait(10);
			updates.over();
		}
		expect(told).toEqual(['Let me think.', 'One moment.', 'Let me see.', 'Let me think.']);
	});

	it('says that an answer which is being written comes first', () => {
		written = true;
		updates.asked();
		wait(3);
		expect(told).toEqual(["I'll answer when this is written."]);
	});

	it('gives an update after 20, 45 and then each 120 seconds of quiet', () => {
		updates.began();
		const at: number[] = [];
		for (let second = 1; second <= 310; second++) {
			const before = told.length;
			wait(1);
			if (told.length > before) at.push(second);
		}
		expect(at).toEqual([20, 65, 185, 305]);
		expect(new Set(told)).toEqual(new Set(['Still working.']));
	});

	it('starts over after a sentence of the reply', () => {
		updates.began();
		wait(20 + 44);
		updates.answered();
		wait(300);
		expect(told).toHaveLength(1);
		updates.quiet();
		wait(19);
		expect(told).toHaveLength(1);
		wait(1);
		expect(told).toHaveLength(2);
	});

	it('names the newest tool that runs', () => {
		updates.began();
		step('1', 'web_search', 'running', 'tides');
		step('2', 'fetch_url', 'running', 'https://example.com');
		step('2', 'fetch_url', 'progress');
		wait(20);
		step('2', 'fetch_url', 'done');
		wait(45);
		step('1', 'web_search', 'error');
		step('3', 'mystery_tool');
		wait(120);
		expect(told).toEqual([
			'Still working: reading a web page.',
			'Still working: searching the web for tides.',
			'Still working.'
		]);
	});

	it('says when only the screen can help, and not what runs', () => {
		updates.began();
		step('1', 'web_search', 'running', 'tides');
		screen = true;
		wait(20);
		screen = false;
		wait(45);
		expect(told).toEqual([
			'Something needs an answer on screen.',
			'Still working: searching the web for tides.'
		]);
	});

	it('forgets the tools when the model is called again', () => {
		updates.began();
		step('1', 'run_command');
		updates.round();
		wait(20);
		expect(told).toEqual(['Still working.']);
	});

	it('drops what comes at a bad time, and tries again after as long', () => {
		updates.asked();
		may = false;
		wait(30);
		may = true;
		wait(9);
		expect(told).toEqual([]);
		wait(1);
		expect(told).toEqual(['Still working.']);
	});

	it('says nothing once the turn is over', () => {
		updates.asked();
		updates.over();
		updates.quiet();
		wait(300);
		expect(told).toEqual([]);
	});
});
