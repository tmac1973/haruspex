import { describe, expect, it } from 'vitest';

import { isSettledStatus, RUST_OWNED_JOB_TYPES } from '#lib/agent/jobs/rustBridge.ts';
import { getJobType, listJobTypes } from '#lib/agent/jobs/types/index.ts';

describe('the job types haruspex-core runs', () => {
	it('are every registered type', () => {
		expect(
			listJobTypes()
				.map((t) => t.id)
				.sort()
		).toEqual([...RUST_OWNED_JOB_TYPES].sort());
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
