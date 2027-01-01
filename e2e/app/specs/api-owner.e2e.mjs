/**
 * Remote control's API on the unified server, as another computer's device
 * uses it: the real app, the fake model, and nothing but HTTPS from here on.
 * Covers #1538's matrix where the fake model can stand in for a real one;
 * what needs a real model or media server stays in the live pass (#1545).
 */
import { REMOTE, seed, useScenario } from '../helpers.mjs';
import { cookieFrom, eventually, hook, startApi } from '../api.mjs';

/** @type {import('../api.mjs').Api} */
let api;

before(async () => {
	await useScenario('chat-hello');
	await seed(REMOTE);
	api = await startApi();
});

describe('who gets in', () => {
	it('a device with its token is the owner; nobody else is', async () => {
		const me = await api.get('/api/v1/session');
		expect(me.status).toBe(200);
		expect(me.json).toMatchObject({ role: 'owner' });
		expect((await api.get('/api/v1/session', { as: 'none' })).status).toBe(401);
		const wrong = await api.get('/api/v1/session', {
			as: 'none',
			headers: { Authorization: 'Bearer not-a-real-token' }
		});
		expect(wrong.status).toBe(401);
	});

	it('a token traded for a cookie needs the CSRF header, and no other site may use it', async () => {
		const traded = await api.post(
			'/api/v1/auth/session',
			{ token: api.token },
			{ as: 'none', headers: { 'X-Haruspex': '1' } }
		);
		expect(traded.status).toBe(200);
		const cookie = cookieFrom(traded, '__Host-haruspex_session');
		expect(cookie).toBeTruthy();
		expect((await api.get('/api/v1/session', { as: cookie })).status).toBe(200);
		expect((await api.rpc('db_list_conversations', {}, { as: cookie, csrf: false })).status).toBe(
			403
		);
		const crossSite = await api.get('/api/v1/session', {
			headers: { Origin: 'https://evil.example' }
		});
		expect(crossSite.status).toBe(403);
	});
});

describe('the page', () => {
	it('serves the app at its routes, and 404s an unknown API path', async () => {
		for (const path of ['/', '/chat/some-id', '/notebooks']) {
			const page = await api.get(path, { as: 'none' });
			expect(page.status).toBe(200);
			expect(page.text).toContain('<');
		}
		expect((await api.get('/api/v1/nonexistent')).status).toBe(404);
	});
});

describe('settings', () => {
	it('reads every section, and refuses what only this computer may change', async () => {
		const all = await api.ok('settings_load_all');
		expect(all).toBeTruthy();
		const keys = await api.rpc('settings_update_section', {
			section: 'integrations',
			value: { apiKeys: [{ id: 'k9', name: 'mine', stored: true }] }
		});
		expect(keys.status).toBe(403);
		const program = await api.rpc('settings_update_section', {
			section: 'integrations',
			value: { browserPath: '/bin/sh' }
		});
		expect(program.status).toBe(403);
		const inner = await api.rpc('settings_get_section', { section: 'owner_tls' });
		expect(inner.status).toBeGreaterThanOrEqual(400);
	});
});

describe('settings', () => {
	const inWindow = (key) =>
		browser.execute((k) => JSON.parse(localStorage.getItem('haruspex-settings') ?? '{}')[k], key);

	it('changed in the window are told to open pages, and the other way round', async () => {
		const told = (seen) =>
			seen.some(({ event: e }) => e?.type === 'settingsChanged' && e.by === 'window');
		const stream = api.events(told, { ms: 15_000 });
		await new Promise((r) => setTimeout(r, 500));
		await hook('updateSettings', { notebooksTab: false });
		expect(told(await stream)).toBe(true);
		const { value } = await api.ok('settings_get_section', { section: 'ui' });
		expect(value.notebooksTab).toBe(false);

		await api.ok('settings_update_section', { section: 'ui', payload: { notebooksTab: true } });
		await eventually(async () => (await inWindow('notebooksTab')) === true, {
			what: 'the window following a page'
		});
	});
});

describe('skills', () => {
	it('are there for /name, and change only on this computer', async () => {
		const names = (await api.ok('skills_list')).map((s) => s.name);
		expect(names).toContain('code-audit');
		expect((await api.ok('skill_read', { name: 'code-audit' })).body).toBeTruthy();
		expect((await api.rpc('skill_delete_user', { name: 'code-audit' })).status).not.toBe(200);
		expect((await api.ok('skills_list')).map((s) => s.name)).toEqual(names);
	});
});

describe('chat', () => {
	it('a turn streams over the events and is saved', async () => {
		const id = `api-chat-${Date.now()}`;
		const stream = api.events(
			(seen) => seen.some((e) => e.event?.type === 'turnComplete' && e.event.session_id === id),
			{ ms: 45_000 }
		);
		// The stream is open before the turn starts.
		await new Promise((r) => setTimeout(r, 500));
		await api.ok('chat_send_turn', { req: { conversationId: id, content: 'hello' } });
		const seen = await stream;
		const mine = seen.filter((e) => e.event?.session_id === id).map((e) => e.event.type);
		expect(mine).toContain('tokenDelta');
		expect(mine).toContain('turnComplete');

		const saved = await api.ok('db_get_conversation', { id });
		const roles = saved.messages.map((m) => m.role);
		expect(roles).toEqual(['user', 'assistant']);
		expect(saved.messages[1].content).toContain('Hello from the fake model.');

		const listed = await api.ok('db_list_conversations');
		expect(listed.some((c) => c.id === id)).toBe(true);
		await api.ok('db_delete_conversation', { id });
		expect((await api.ok('db_list_conversations')).some((c) => c.id === id)).toBe(false);
	});
});

describe('notebooks', () => {
	it('a notebook is made, gets a card, is found, and goes to Trash', async () => {
		const nb = await api.ok('notebook_create', { title: 'API Beetles', tags: ['e2e'] });
		await api.ok('notebook_card_add', {
			notebookId: nb.id,
			card: { kind: 'text', title: 'Stag beetle', body: 'Lucanus cervus has large mandibles.' },
			source: JSON.stringify({ kind: 'user' })
		});
		const opened = await api.ok('notebook_get', { id: nb.id });
		expect(opened.cards.map((c) => c.title)).toContain('Stag beetle');
		const found = await api.ok('notebook_search_keyword', { query: 'mandibles' });
		expect(found.some((hit) => hit.notebook_id === nb.id || hit.notebookId === nb.id)).toBe(true);
		await api.ok('notebook_delete', { id: nb.id });
		const left = await api.ok('notebook_list', { includeDeleted: false });
		expect(left.some((n) => n.id === nb.id)).toBe(false);
	});
});

describe('home and jobs', () => {
	it('answer as JSON', async () => {
		expect(await api.ok('home_snapshot')).toBeTruthy();
		expect(Array.isArray(await api.ok('db_list_jobs'))).toBe(true);
		expect(Array.isArray(await api.ok('db_job_runs_list_recent', { limit: 5 }))).toBe(true);
	});
});

describe('the shell', () => {
	it('is closed to remote devices until Settings → Remote control allows it', async () => {
		expect((await api.rpc('shell_list_shells')).status).toBe(403);
	});
});

describe('this computer’s own commands, through the host', () => {
	it('answers saved voices and Memory, and refuses a key for a server it isn’t saved for', async () => {
		expect(Array.isArray(await api.ok('voices_list'))).toBe(true);
		expect(typeof (await api.ok('memory_count'))).toBe('number');
		const probe = await api.rpc('speech_server_models', {
			baseUrl: 'http://127.0.0.1:9',
			apiKey: 'haruspex-key-ref:no-such-key'
		});
		expect(probe.status).toBe(400);
		expect(probe.json.error).toContain("isn't saved for");
	});

	it('keeps an upload and serves it back', async () => {
		const up = await api.request('POST', '/api/v1/upload/staged', {
			headers: { 'X-Name': 'note.txt', 'X-Mime': 'text%2Fplain' },
			raw: 'staged bytes'
		});
		expect(up.status).toBe(200);
		const id = up.json.id;
		expect(id).toMatch(/\.txt$/);
		const back = await eventually(async () => {
			const r = await api.get(`/api/v1/media/staged/${id}`);
			return r.status === 200 && r;
		});
		expect(back.text).toBe('staged bytes');
	});
});
