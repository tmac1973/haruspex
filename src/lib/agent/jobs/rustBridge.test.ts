import { beforeEach, describe, expect, it, vi } from 'vitest';

const runtime = vi.hoisted(() => ({ cutover: true, desktop: true }));
vi.mock('#lib/ipc/coreCutover.ts', () => ({ isCoreCutoverActive: () => runtime.cutover }));
vi.mock('#lib/ipc/transport.ts', async (orig) => ({
	...(await orig<object>()),
	isTauriRuntime: () => runtime.desktop
}));

import {
	isSettledStatus,
	jobRunnerFor,
	RUST_OWNED_JOB_TYPES,
	shouldUseRustJobRunner
} from '#lib/agent/jobs/rustBridge.ts';
import { getJobType } from '#lib/agent/jobs/types/index.ts';

beforeEach(() => {
	runtime.cutover = true;
	runtime.desktop = true;
});

describe('where a job runs', () => {
	it('is haruspex-core for a type it owns, in the app and in a browser', () => {
		expect(jobRunnerFor('research')).toBe('core');
		runtime.desktop = false;
		expect(jobRunnerFor('news_digest')).toBe('core');
		expect(shouldUseRustJobRunner('email_digest')).toBe(true);
	});

	it('is the desktop window for every other type, and nowhere from a browser', () => {
		// Every real type runs in the core now; one it doesn't know stays here.
		expect(jobRunnerFor('window_only_test')).toBe('window');
		expect(shouldUseRustJobRunner('window_only_test')).toBe(false);
		runtime.desktop = false;
		expect(jobRunnerFor('window_only_test')).toBe('none');
	});

	it('is the window for every type while the core is switched off', () => {
		runtime.cutover = false;
		expect(jobRunnerFor('research')).toBe('window');
		expect(shouldUseRustJobRunner('research')).toBe(false);
	});

	it('only names job types that exist, and that can run with nobody there', () => {
		// Run by hand only: each can ask the user as it goes (the coding
		// preflight, the planning interview, the anchor and model reviews, the
		// sequence's spec and first clips), so none has a schedule.
		const manualOnly = new Set([
			'autonomous_coding',
			'guided_planning',
			'asset_generation',
			'model_generation',
			'video_sequence'
		]);
		for (const type of RUST_OWNED_JOB_TYPES) {
			const def = getJobType(type);
			expect(def, type).toBeDefined();
			// The core starts a scheduled run with no one to answer a question.
			expect(def?.supportsSchedule === false, type).toBe(manualOnly.has(type));
		}
	});
});

describe('isSettledStatus', () => {
	it('is true once a run can no longer change', () => {
		for (const s of ['succeeded', 'failed', 'cancelled', 'interrupted']) {
			expect(isSettledStatus(s)).toBe(true);
		}
		for (const s of ['queued', 'running', 'needs_input']) expect(isSettledStatus(s)).toBe(false);
	});
});
