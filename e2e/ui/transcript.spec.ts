/** A running turn's transcript: the newest step, and what the turn asks, are on the screen. */
import type { Locator, Page } from '@playwright/test';
import { test, expect, callsOf } from './fixtures';

test.use({
	runs: 'browser',
	settings: { codeLastRoot: '/e2e/project', ownerApiAllowShell: true },
	userAgent: 'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) HeadlessChrome'
});

interface Turn {
	/** What scrolls. */
	log: Locator;
	session: string;
	/** Core tells the page about the turn. */
	tell: (event: object) => Promise<void>;
}

const tab = (app: Page, name: string) => app.getByRole('tab', { name, exact: true }).click();

/** The arguments of the one call to `cmd`, once the page has made it. */
async function sent<T>(app: Page, cmd: string): Promise<T> {
	await expect.poll(async () => (await callsOf(app, cmd)).length).toBe(1);
	return (await callsOf(app, cmd))[0] as T;
}

const turn = (app: Page, log: Locator, session_id: string, turn_id: string): Turn => ({
	log,
	session: session_id,
	tell: (event) =>
		app.evaluate((event) => window.__e2e!.tell(event as never), { session_id, turn_id, ...event })
});

/** Ask something in each tab that has an agent, and resolve to its turn. */
const ASK: Record<string, (app: Page) => Promise<Turn>> = {
	async Chat(app) {
		await tab(app, 'Chat');
		await app.getByPlaceholder(/^Type a message/).fill('Look into it');
		await app.keyboard.press('Enter');
		const { req } = await sent<{ req: { conversationId: string } }>(app, 'chat_send_turn');
		return turn(app, app.locator('.messages'), req.conversationId, 'turn-1');
	},
	async Shell(app) {
		await tab(app, 'Shell');
		await app.getByRole('button', { name: 'Open assistant sidebar' }).click();
		const box = app.locator('.composer textarea').filter({ visible: true });
		await box.fill('Look into it');
		await box.press('Enter');
		const { req } = await sent<{ req: { sessionId: string } }>(app, 'shell_send_turn');
		const log = app.getByLabel('LLM troubleshooting assistant').locator('.thread');
		return turn(app, log, req.sessionId, 'shell-turn-1');
	},
	async Code(app) {
		await tab(app, 'Code');
		await app.getByRole('button', { name: 'New session' }).first().click();
		await app.getByRole('button', { name: 'Start session' }).click();
		const box = app.getByRole('textbox', { name: 'Message' });
		await expect(box).toBeEnabled();
		await box.fill('Look into it');
		await box.press('Enter');
		const { req } = await sent<{ req: { sessionId: string } }>(app, 'code_send_turn');
		return turn(app, app.getByTestId('code-transcript'), req.sessionId, 'code-turn-1');
	},
	async Notebooks(app) {
		await tab(app, 'Notebooks');
		await app.getByRole('button', { name: '+ New' }).click();
		const name = app.getByLabel('New notebook title');
		await name.fill('Trip');
		await name.press('Enter');
		const chat = app.getByRole('complementary', { name: 'Notebook chat' });
		await chat.getByLabel('Message').fill('Look into it');
		await chat.getByLabel('Message').press('Enter');
		const { notebookId } = await sent<{ notebookId: string }>(app, 'notebook_chat_send');
		return turn(app, chat.locator('.log'), `notebook-${notebookId}`, 'turn-1');
	}
};

/** `count` tool calls, one after the other. */
async function steps({ tell }: Turn, count: number, from = 1) {
	for (let n = from; n < from + count; n++) {
		const step = {
			type: 'toolStep',
			step_id: `s${n}`,
			tool_name: 'web_search',
			label: `look ${n}`
		};
		await tell({ ...step, status: 'running' });
		await tell({ ...step, status: 'done', detail: `found ${n}\n`.repeat(30) });
	}
}

const limit = ({ tell, session }: Turn) =>
	tell({
		type: 'promptRequest',
		prompt_id: 'p1',
		kind: 'request_checkpoint',
		payload: {
			sessionId: session,
			kind: 'step_limit',
			stepsTaken: 40,
			stepBudget: 40,
			stepIncrement: 40
		}
	});

const fromBottom = (log: Locator) =>
	log.evaluate((el) => Math.round(el.scrollHeight - el.scrollTop - el.clientHeight));

/** Scroll up as a reader does, until it comes to rest. */
async function scrollUp(app: Page, log: Locator, by: number) {
	const top = () => log.evaluate((el) => el.scrollTop);
	const before = await top();
	await log.hover();
	await app.mouse.wheel(0, -by);
	await expect.poll(top).toBeLessThan(before);
	let last = NaN;
	await expect
		.poll(async () => {
			const still = last;
			last = await top();
			return last - still;
		})
		.toBe(0);
}

test('the newest tool call stays in view, until the reader scrolls up', async ({ app }) => {
	const chat = await ASK.Chat(app);
	const more = chat.log.getByRole('button', { name: 'New messages' });
	await steps(chat, 40);
	await expect(chat.log.getByText('look 40')).toBeInViewport({ ratio: 1 });
	expect(await fromBottom(chat.log)).toBeLessThan(2);
	await expect(more).toBeHidden();

	await scrollUp(app, chat.log, 300);
	await expect(more).toBeVisible();
	const top = await chat.log.evaluate((el) => el.scrollTop);
	await steps(chat, 5, 41);
	await expect(chat.log.getByText('look 45')).toBeAttached();
	expect(await chat.log.evaluate((el) => el.scrollTop)).toBe(top);

	await more.click();
	await expect(chat.log.getByText('look 45')).toBeInViewport({ ratio: 1 });
	await steps(chat, 5, 46);
	await expect(chat.log.getByText('look 50')).toBeInViewport({ ratio: 1 });
	await expect(more).toBeHidden();
});

test('a step opened to read stays where it is', async ({ app }) => {
	const chat = await ASK.Chat(app);
	await steps(chat, 40);
	const last = chat.log.getByText('look 40');
	await expect(last).toBeInViewport({ ratio: 1 });
	await last.click();
	const found = chat.log.getByText('found 40');
	await expect(found).toBeAttached();
	await steps(chat, 5, 41);
	await expect(chat.log.getByText('look 45')).toBeAttached();
	await expect(last.first()).toBeInViewport({ ratio: 1 });

	// Closed again, the newest line is followed again.
	await last.first().click();
	await expect(found).toHaveCount(0);
	await chat.log.getByRole('button', { name: 'New messages' }).click();
	await expect(chat.log.getByText('look 45')).toBeInViewport({ ratio: 1 });
});

for (const [name, ask] of Object.entries(ASK)) {
	test(`${name}: a turn that stops at its step limit shows that it waits`, async ({ app }) => {
		const running = await ask(app);
		await running.tell({ type: 'toolRoundStart', round: 1 });
		await steps(running, 40);
		const lines = Array.from({ length: 60 }, (_, i) => `- note ${i}`).join('\n');
		if (name === 'Notebooks') {
			await running.tell({ type: 'tokenDelta', delta: lines, provisional: false });
			await expect(running.log).toContainText('note 59');
		}
		await limit(running);
		const go = running.log.getByRole('button', { name: 'Continue (+40)' });
		await expect(go).toBeInViewport({ ratio: 1 });
		expect(await fromBottom(running.log)).toBeLessThan(2);

		// And while the reader is further up.
		await scrollUp(app, running.log, 400);
		await expect(go).toBeInViewport({ ratio: 1 });
		await go.click();
		await expect(go).toHaveCount(0);
		await expect
			.poll(() => callsOf(app, 'core_interaction_reply'))
			.toMatchObject([{ requestId: 'p1', ok: true, payload: { action: 'continue' } }]);
	});
}
