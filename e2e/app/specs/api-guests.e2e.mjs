/**
 * Guest chat on the unified server, as a guest's browser uses it: the link
 * traded for a cookie, a chat of its own with web tools only, its limits,
 * New chat, and a rotated link ending it. The real app and the fake model;
 * the link's token is a test value made here.
 */
import { REMOTE, seed, useScenario } from '../helpers.mjs';
import { cookieFrom, eventually, hook, setCookieLine, startApi } from '../api.mjs';

/** @type {import('../api.mjs').Api} */
let api;
const LINK = `e2e-guest-link-${Date.now()}`;

/** A guest's browser: the link traded for its cookie. */
async function join(token = LINK) {
	const res = await api.post('/api/v1/auth/session', { token }, { as: 'none' });
	return { res, cookie: cookieFrom(res, '__Host-haruspex_guest') };
}

before(async () => {
	await useScenario('chat-hello');
	await seed(REMOTE);
	api = await startApi();
	const status = await hook('guestChat', LINK, 'tokens');
	expect(status?.running).toBe(true);
});

describe('guest chat', () => {
	it('the link gives a guest cookie, never an owner’s, and a chat with web tools only', async () => {
		const wrong = await join('not-the-link');
		expect(wrong.res.status).toBe(401);

		const { res, cookie } = await join();
		expect(res.status).toBe(200);
		expect(cookie).toBeTruthy();
		expect(cookieFrom(res, '__Host-haruspex_session')).toBeNull();
		const line = setCookieLine(res, '__Host-haruspex_guest');
		expect(line).toContain('SameSite=Lax');
		expect(line).toContain('Max-Age=2592000');
		expect(res.json.role).toBe('guest');
		expect(res.json.conversation_id).toMatch(/^guest-[0-9a-f]{32}-0$/);
		expect(res.json.allowed_tools).toEqual([
			'web_search',
			'fetch_url',
			'research_url',
			'ask_user_question',
			'haruspex_docs'
		]);
	});

	it('a guest reads nothing of the owner’s and can’t upload or reach the host', async () => {
		const { cookie } = await join();
		expect((await api.get('/api/v1/home', { as: cookie })).status).toBe(403);
		expect((await api.rpc('settings_load_all', {}, { as: cookie })).status).toBe(403);
		expect((await api.rpc('db_list_conversations', {}, { as: cookie })).status).toBe(403);
		expect((await api.rpc('memory_count', {}, { as: cookie })).status).toBe(403);
		const upload = await api.request('POST', '/api/v1/upload/staged', {
			as: cookie,
			headers: { 'X-Name': 'a.txt' },
			raw: 'x'
		});
		expect(upload.status).toBe(403);
	});

	it('a named guest’s turn is answered and titled, and its limits hold', async () => {
		const { cookie, res } = await join();
		const conv = res.json.conversation_id;
		const named = await api.post('/api/v1/guest/name', { name: '  Ana\n' }, { as: cookie });
		expect(named.json.name).toBe('Ana');

		const other = await api.rpc(
			'chat_send_turn',
			{ conversationId: 'guest-ffffffffffffffffffffffffffffffff-0', content: 'hi' },
			{ as: cookie }
		);
		expect(other.status).toBe(403);
		const tooLong = await api.post(
			'/api/v1/chat/send',
			{ conversationId: conv, content: 'x'.repeat(33 * 1024) },
			{ as: cookie }
		);
		expect(tooLong.status).toBe(413);

		const sent = await api.rpc(
			'chat_send_turn',
			{ conversationId: conv, content: 'hello' },
			{ as: cookie }
		);
		expect(sent.status).toBe(200);
		const saved = await eventually(
			async () => {
				const r = await api.rpc('db_get_conversation', { id: conv }, { as: cookie });
				return r.json?.messages?.some((m) => m.role === 'assistant') && r.json;
			},
			{ what: "the guest's answer" }
		);
		expect(saved.title).toBe('Ana: hello');
		// Never remembered.
		const cursor = await api.ok('conversation_memory_cursor', { conversationId: conv });
		expect(cursor.memory_enabled).toBe(false);
	});

	it('New chat moves the cookie on, and a rotated link ends it', async () => {
		const { cookie } = await join();
		const next = await api.post('/api/v1/guest/new-chat', {}, { as: cookie });
		expect(next.status).toBe(200);
		expect(next.json.conversation_id).toMatch(/-1$/);
		const nextCookie = cookieFrom(next, '__Host-haruspex_guest');
		expect((await api.get('/api/v1/session', { as: nextCookie })).json.conversation_id).toBe(
			next.json.conversation_id
		);

		await hook('guestChat', `${LINK}-rotated`, 'tokens');
		expect((await api.get('/api/v1/session', { as: nextCookie })).status).toBe(401);
		expect((await join()).res.status).toBe(401);
		expect((await join(`${LINK}-rotated`)).res.status).toBe(200);
	});

	it('off, the link is nobody’s credential and the owner still gets in', async () => {
		await hook('guestChat', null, 'tokens');
		expect((await join(`${LINK}-rotated`)).res.status).toBe(401);
		expect((await api.get('/api/v1/session')).json.role).toBe('owner');
	});
});
