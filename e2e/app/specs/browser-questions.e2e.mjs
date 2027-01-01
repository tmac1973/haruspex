/**
 * What a turn asks that came in over Remote control: the app's own window
 * shows the question too, says where it came from, and whichever answers
 * first counts (`src/lib/stores/browserPrompts.ts`). The device is a plain
 * client of the HTTPS API, as in `api-turns.e2e.mjs`.
 */
import { existsSync, mkdirSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { REMOTE, role, seed, textShown, useScenario } from '../helpers.mjs';
import { eventually, startApi } from '../api.mjs';

/** @type {import('../api.mjs').Api} */
let api;
let root;
let session;

before(async () => {
	await useScenario('browser-questions');
	await seed({ ...REMOTE, ownerApiAllowShell: true });
	api = await startApi();
	root = mkdtempSync(join(tmpdir(), 'haruspex-e2e-questions-'));
	mkdirSync(join(root, '.git'));
	session = await api.ok('code_session_create', { root });
});

after(() => rmSync(root, { recursive: true, force: true }));

/** Send `content` as the device, and the question core then sends the devices. */
async function ask(content) {
	let turnId;
	const prompts = (seen) =>
		seen
			.map((e) => e.event)
			.filter((e) => e?.type === 'promptRequest' && e.session_id === session.id);
	const stream = api.events((seen) => prompts(seen).length > 0);
	await new Promise((r) => setTimeout(r, 500));
	({ turnId } = await api.ok('code_send_turn', {
		req: { sessionId: session.id, repoRoot: root, content }
	}));
	return { turnId, prompt: prompts(await stream)[0] };
}

const outcome = (turnId) =>
	eventually(
		async () => {
			const o = await api.ok('code_turn_outcome', { sessionId: session.id });
			return o?.turnId === turnId && o.finished && JSON.stringify(o.added);
		},
		{ ms: 30_000, what: 'the turn finishing' }
	);

const dialogs = () => $$('[role="dialog"]').length;

describe('a question of a turn sent over Remote control', () => {
	it('is answered in the window', async () => {
		const { turnId } = await ask('please write the note');
		await textShown('Run this command?');
		expect(await $('[data-testid="prompt-origin"]').getText()).toMatch(/^From Remote control/);
		await (await role('button', 'Deny', 'prefix')).click();
		expect(await outcome(turnId)).toContain('Understood, I wrote no note.');
		expect(existsSync(join(root, 'asked.txt'))).toBe(false);
	});

	it('leaves the window once the device answers', async () => {
		const { turnId, prompt } = await ask('now pick a colour');
		await textShown('Which colour?');
		await api.ok('core_interaction_reply', {
			requestId: prompt.prompt_id,
			ok: true,
			payload: { answer: 'Blue' }
		});
		expect(await outcome(turnId)).toContain('Blue it is.');
		await browser.waitUntil(async () => (await dialogs()) === 0, {
			timeoutMsg: 'the window still asks what the device has answered'
		});
	});
});
