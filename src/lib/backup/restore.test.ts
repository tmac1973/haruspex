import { describe, expect, it } from 'vitest';
import { describeBackup, describeOutcome, madeAt } from './restore';

describe('restore wording', () => {
	it('says when and by what a backup was made, and its size', () => {
		const line = describeBackup({
			file: '/b/haruspex-backup-20261220-030000.tar.gz',
			createdAt: '2026-12-20T03:00:00+00:00',
			appVersion: '0.3.2',
			withModels: true,
			secrets: null,
			bytes: 5 * 1024 * 1024,
			encrypted: false
		});
		expect(line).toMatch(/^Made .+ by Haruspex 0\.3\.2 · .+ · with models$/);
		const sealed = describeBackup({
			file: '/b/haruspex-backup-20261220-030000.tar.gz.enc',
			createdAt: '2026-12-20T03:00:00+00:00',
			appVersion: '',
			withModels: false,
			secrets: null,
			bytes: 5 * 1024 * 1024,
			encrypted: true
		});
		expect(sealed).toMatch(/^Made .+ · .+ · encrypted$/);
		expect(sealed).not.toContain('Haruspex');
		expect(madeAt('not a time')).toBe('not a time');
	});

	it('says how a restore went, and where the old data went', () => {
		expect(
			describeOutcome({
				file: '/b/x.tar.gz',
				error: null,
				createdAt: null,
				previous: '/data/restore-previous-20261220-120000',
				secrets: null
			})
		).toEqual({
			text: 'Restored the backup. What was here is in /data/restore-previous-20261220-120000.',
			ok: true
		});
		expect(
			describeOutcome({
				file: '/b/x.tar.gz',
				error: 'Damaged.',
				createdAt: null,
				previous: null,
				secrets: null
			})
		).toEqual({ text: "The backup wasn't restored: Damaged.", ok: false });
		expect(
			describeOutcome({
				file: '/b/x.tar.gz',
				error: null,
				createdAt: null,
				previous: null,
				secrets: 3
			}).text
		).toBe('Restored the backup. 3 saved secrets came back.');
	});
});
