import { describe, it, expect, vi, beforeEach, onTestFinished } from 'vitest';

const mocks = vi.hoisted(() => ({
	open: [] as Array<Record<string, unknown>>,
	closeSession: vi.fn(),
	deleteSession: vi.fn(),
	forkSession: vi.fn(),
	updateMeta: vi.fn()
}));

vi.mock('#lib/stores/code.svelte.ts', () => ({
	getOpenSessions: () => mocks.open,
	closeSession: mocks.closeSession,
	deleteSession: mocks.deleteSession,
	forkSession: mocks.forkSession
}));
vi.mock('#lib/code/db.ts', () => ({ updateCodeSessionMeta: mocks.updateMeta }));

import { dispatchSession } from './sessions.ts';
import { getSettings, updateSettings } from '#lib/stores/settings.ts';

function session(id: string) {
	const s = {
		id,
		backend: null as unknown,
		effort: null as string | null,
		title: 'old',
		background: [{ id: 'bg1' }],
		stopped: [] as string[],
		rename: vi.fn(async (t: string) => void (s.title = t)),
		setEffort: vi.fn(async (e: string | null) => void (s.effort = e)),
		setBackend: vi.fn(async (b: unknown) => void (s.backend = b)),
		stopBackground: vi.fn(async (p: string) => void s.stopped.push(p)),
		messages: [{}, {}, {}, {}] as unknown[],
		planRewind: vi.fn(async (index: number) => ({ at: index, files: [] })),
		rewind: vi.fn(async (index: number) => {
			s.messages = s.messages.slice(0, index);
			return {
				restored: ['a.ts'],
				skipped: [{ shown: 'b.ts', reason: 'changed' }],
				prefill: { text: 'again', images: [] }
			};
		})
	};
	return s;
}

beforeEach(() => {
	mocks.open = [];
	for (const m of [mocks.closeSession, mocks.deleteSession, mocks.forkSession, mocks.updateMeta]) {
		m.mockReset();
	}
});

describe('session controls', () => {
	it('closes an open session, and says when it was not open', async () => {
		mocks.open = [session('a')];
		expect(await dispatchSession({ type: 'session.close', id: 'a' })).toEqual({ closed: true });
		expect(mocks.closeSession).toHaveBeenCalledWith('a');
		expect(await dispatchSession({ type: 'session.close', id: 'b' })).toEqual({ closed: false });
	});

	it('deletes a session, refusing one another window has', async () => {
		mocks.deleteSession.mockResolvedValueOnce({ worktree: null }).mockResolvedValueOnce(false);
		expect(await dispatchSession({ type: 'session.delete', id: 'a' })).toEqual({ deleted: 'a' });
		await expect(dispatchSession({ type: 'session.delete', id: 'b' })).rejects.toThrow(
			'open in its own window'
		);
	});

	it('forks from a message without opening the fork', async () => {
		mocks.forkSession.mockResolvedValue({ id: 'f', prefill: { text: 'try again', images: [] } });
		expect(
			await dispatchSession({ type: 'session.fork', id: 'a', index: 2, mode: 'worktree' })
		).toEqual({ id: 'f', prefill: 'try again' });
		expect(mocks.forkSession).toHaveBeenCalledWith('a', 2, 'worktree');
	});

	it('rewinds an open session in place, putting files back unless told not to', async () => {
		const s = session('a');
		mocks.open = [s];
		expect(await dispatchSession({ type: 'session.rewind', id: 'a', index: 2 })).toEqual({
			messages: 2,
			cut: 2,
			restored: ['a.ts'],
			skipped: [{ shown: 'b.ts', reason: 'changed' }],
			prefill: 'again'
		});
		expect(s.rewind).toHaveBeenCalledWith(2, { restoreFiles: true, overwrite: undefined });
		await dispatchSession({
			type: 'session.rewind',
			id: 'a',
			index: 1,
			restoreFiles: false,
			overwrite: ['b.ts']
		});
		expect(s.rewind).toHaveBeenLastCalledWith(1, { restoreFiles: false, overwrite: ['b.ts'] });
	});

	it('says what a rewind would do without doing it, and needs the session open', async () => {
		const s = session('a');
		mocks.open = [s];
		expect(
			await dispatchSession({ type: 'session.rewind', id: 'a', index: 3, dryRun: true })
		).toEqual({ at: 3, files: [] });
		expect(s.rewind).not.toHaveBeenCalled();
		await expect(dispatchSession({ type: 'session.rewind', id: 'b', index: 0 })).rejects.toThrow(
			'not open'
		);
	});

	it('renames an open session, or a saved one no window has', async () => {
		const s = session('a');
		mocks.open = [s];
		await dispatchSession({ type: 'session.rename', id: 'a', title: '  New  ' });
		expect(s.title).toBe('New');
		await dispatchSession({ type: 'session.rename', id: 'b', title: 'Saved' });
		expect(mocks.updateMeta).toHaveBeenCalledWith('b', { title: 'Saved' });
		await expect(dispatchSession({ type: 'session.rename', id: 'a', title: ' ' })).rejects.toThrow(
			'needs a title'
		);
	});

	it('sets the effort, or back to Settings, and refuses a level that is not one', async () => {
		const s = session('a');
		mocks.open = [s];
		await dispatchSession({ type: 'session.effort', id: 'a', effort: 'high' });
		expect(s.effort).toBe('high');
		await dispatchSession({ type: 'session.effort', id: 'a', effort: null });
		expect(s.effort).toBeNull();
		await expect(
			dispatchSession({ type: 'session.effort', id: 'a', effort: 'max' })
		).rejects.toThrow('effort is one of');
	});

	it('sets the model with a key by id, and refuses an inline key', async () => {
		const s = session('a');
		mocks.open = [s];
		const inf = getSettings().inferenceBackend;
		updateSettings({
			inferenceBackend: {
				...inf,
				remoteServers: [
					{ url: 'http://box:3000', name: '', apiKeyId: 'k1', hidden: false, models: {} }
				]
			}
		});
		onTestFinished(() => updateSettings({ inferenceBackend: inf }));
		await dispatchSession({
			type: 'session.model',
			id: 'a',
			model: { baseUrl: 'http://box:3000/', modelId: ' qwen ', apiKeyId: 'k1' }
		});
		expect(s.backend).toEqual({ baseUrl: 'http://box:3000', modelId: 'qwen', apiKeyId: 'k1' });
		await expect(
			dispatchSession({
				type: 'session.model',
				id: 'a',
				model: { baseUrl: 'http://box', apiKey: 'sk' } as never
			})
		).rejects.toThrow('send apiKeyId');
		await expect(
			dispatchSession({ type: 'session.model', id: 'a', model: { baseUrl: 'box:3000' } })
		).rejects.toThrow('server address');
		await dispatchSession({ type: 'session.model', id: 'a', model: null });
		expect(s.backend).toBeNull();
	});

	it("refuses a key with a server it isn't saved for, and keeps the session's own pairing", async () => {
		const s = session('a');
		mocks.open = [s];
		await expect(
			dispatchSession({
				type: 'session.model',
				id: 'a',
				model: { baseUrl: 'http://elsewhere:9000', apiKeyId: 'k1' }
			})
		).rejects.toThrow("API key k1 isn't saved for http://elsewhere:9000");
		expect(s.backend).toBeNull();
		// A pairing the session already holds was made on the computer.
		s.backend = { baseUrl: 'http://own:1', apiKeyId: 'k2' };
		await dispatchSession({
			type: 'session.model',
			id: 'a',
			model: { baseUrl: 'http://own:1/', modelId: 'm', apiKeyId: 'k2' }
		});
		expect(s.backend).toEqual({ baseUrl: 'http://own:1', modelId: 'm', apiKeyId: 'k2' });
	});

	it("stops one of the session's own background processes, and no other", async () => {
		const s = session('a');
		mocks.open = [s];
		await dispatchSession({ type: 'session.stopBackground', id: 'a', processId: 'bg1' });
		expect(s.stopped).toEqual(['bg1']);
		await expect(
			dispatchSession({ type: 'session.stopBackground', id: 'a', processId: 'other' })
		).rejects.toThrow('no background process other');
	});

	it('wants a session open for what only an open one has', async () => {
		await expect(
			dispatchSession({ type: 'session.effort', id: 'z', effort: null })
		).rejects.toThrow('open it first');
	});
});
