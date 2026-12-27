/**
 * A spoken conversation in a browser on Remote control: its real microphone
 * code hears a recorded question, and the test is the host at the other end of
 * the socket.
 */
import path from 'node:path';
import type { Page, WebSocketRoute } from '@playwright/test';
import type { VoiceOrder } from '../../src/lib/ipc/gen/VoiceOrder';
import { test, expect, callsOf, offScreen } from './fixtures';

const QUESTION = path.resolve(
	'src-tauri/crates/haruspex-services/tests/fixtures/voice/finished-question.wav'
);

test.use({
	runs: 'browser',
	launchOptions: {
		args: [
			'--use-fake-device-for-media-stream',
			'--use-fake-ui-for-media-stream',
			`--use-file-for-fake-audio-capture=${QUESTION}`
		]
	}
});

/** Haruspex's end of the conversation. */
class Host {
	readonly orders: VoiceOrder[] = [];
	/** How loud each 20 ms from the microphone was. */
	readonly levels: number[] = [];
	readonly sizes = new Set<number>();
	readonly sockets: WebSocketRoute[] = [];
	open = false;

	async listen(app: Page) {
		await app.routeWebSocket('**/api/v1/voice', (socket) => {
			this.sockets.push(socket);
			this.open = true;
			socket.onClose(() => (this.open = false));
			socket.onMessage((data) => {
				if (typeof data !== 'string') return this.hears(data);
				const order = JSON.parse(data) as VoiceOrder;
				this.orders.push(order);
				if (order.type === 'start') this.says({ type: 'Started' });
			});
		});
	}

	private hears(frame: Buffer) {
		this.sizes.add(frame.length);
		const samples = Array.from({ length: frame.length / 2 }, (_, i) => frame.readInt16LE(i * 2));
		this.levels.push(Math.max(...samples.map(Math.abs)) / 32768);
	}

	says(event: object) {
		this.sockets.at(-1)!.send(JSON.stringify({ session: this.sockets.length, ...event }));
	}

	/** `seconds` of a tone, as the voice of the sentence `id`. */
	speaks(id: number, seconds: number) {
		const samples = Math.round(seconds * 24_000);
		const chunk = Buffer.alloc(4 + samples * 2);
		chunk.writeUInt32LE(id, 0);
		for (let i = 0; i < samples; i++) {
			chunk.writeInt16LE(Math.round(8000 * Math.sin(i / 12)), 4 + i * 2);
		}
		this.sockets.at(-1)!.send(chunk);
		this.says({ type: 'output', action: 'end', id });
	}

	of = <T extends VoiceOrder['type']>(type: T) =>
		this.orders.filter((o): o is Extract<VoiceOrder, { type: T }> => o.type === type);
}

const talk = (app: Page) => app.getByRole('group', { name: 'Conversation' });
const mic = (app: Page) => app.locator('.mic-btn:visible');

/** Core tells the page about the turn that answers. */
async function turn(app: Page, event: object) {
	const [chat] = await callsOf(app, 'chat_send_turn');
	const { conversationId } = (chat as { req: { conversationId: string } }).req;
	await app.evaluate((event) => window.__e2e!.tell(event as never), {
		session_id: conversationId,
		turn_id: 'turn-1',
		...event
	});
}

let host: Host;
test.beforeEach(async ({ app }) => {
	host = new Host();
	await host.listen(app);
	// Whether the browser's own sign for a microphone in use would be on.
	await app.evaluate(() => {
		const { mediaDevices } = navigator;
		const ask = mediaDevices.getUserMedia.bind(mediaDevices);
		mediaDevices.getUserMedia = async (want) => {
			const stream = await ask(want);
			(window as never as { stream: MediaStream }).stream = stream;
			return stream;
		};
	});
	await app.getByRole('tab', { name: 'Chat', exact: true }).click();
});

const micIsOn = (app: Page) =>
	app.evaluate(() =>
		(window as never as { stream: MediaStream }).stream
			.getTracks()
			.some((track) => track.readyState === 'live')
	);

test('a question is heard and its answer is spoken', async ({ app }) => {
	await mic(app).click({ button: 'right' });
	await expect(app.getByRole('menuitemcheckbox')).toHaveCount(1);
	await app.getByRole('menuitemcheckbox', { name: 'Conversation' }).click();
	await expect(talk(app)).toContainText('Listening');
	await expect.poll(() => Math.max(...host.levels)).toBeGreaterThan(0.05);
	expect([...host.sizes]).toEqual([640]);
	expect(await micIsOn(app)).toBe(true);

	host.says({ type: 'UserSpeaking', seq: 1, speaking: true });
	await expect(talk(app)).toContainText('Hearing you');
	host.says({
		type: 'Utterance',
		seq: 1,
		text: 'How high is the tide?',
		interrupted: false,
		quiet_ms: 5000,
		clean: true
	});
	await expect.poll(async () => (await callsOf(app, 'chat_send_turn')).length).toBe(1);
	await expect(app.getByRole('paragraph').filter({ hasText: 'How high' })).toBeVisible();

	await turn(app, { type: 'toolRoundStart', round: 1 });
	const delta = 'It is two meters high. ';
	await turn(app, { type: 'tokenDelta', delta, provisional: false });
	const answer = () => host.of('say').find((s) => s.text === 'It is two meters high.');
	await expect.poll(answer).toBeDefined();
	const { id } = answer()!;
	host.speaks(id, 0.6);
	await expect.poll(() => host.of('played')).toContainEqual({ type: 'played', id, done: false });
	host.says({ type: 'Speaking', id });
	await expect(talk(app)).toContainText('Speaking');
	await expect.poll(() => host.of('played')).toContainEqual({ type: 'played', id, done: true });
	await expect.poll(() => host.of('silent')).toHaveLength(1);

	await mic(app).click();
	await expect(talk(app)).toBeHidden();
	await expect.poll(() => host.open).toBe(false);
	expect(await micIsOn(app)).toBe(false);
});

test('a lost connection comes back, and one that another page took does not', async ({ app }) => {
	await app.keyboard.press('Control+Shift+F2');
	await expect(talk(app)).toContainText('Listening');
	await host.sockets[0].close();
	await expect(talk(app)).toContainText('Reconnecting…');
	await expect(talk(app)).toContainText('Listening');
	expect(host.of('start')).toHaveLength(2);

	host.says({ type: 'Error', session: 0, id: null, message: 'You talk on another page.' });
	await host.sockets[1].close({ code: 4001 });
	await expect(app.getByText('You talk on another page.')).toBeVisible();
	await expect(talk(app)).toBeHidden();
	expect(await micIsOn(app)).toBe(false);
	expect(host.sockets).toHaveLength(2);
});

test.describe('on Android, where the speakers start after the microphone', () => {
	test.use({
		userAgent:
			'Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/147.0.0.0 Mobile Safari/537.36'
	});

	test('an answer still sounds', async ({ app }) => {
		await app.evaluate(() => {
			const order: string[] = [];
			const { mediaDevices } = navigator;
			const ask = mediaDevices.getUserMedia.bind(mediaDevices);
			mediaDevices.getUserMedia = async (want) => {
				const stream = await ask(want);
				order.push('microphone');
				return stream;
			};
			window.AudioContext = class extends AudioContext {
				constructor() {
					super();
					order.push('speakers');
				}
			};
			(window as never as { order: string[] }).order = order;
		});
		await app.keyboard.press('Control+Shift+F2');
		await expect(talk(app)).toContainText('Listening');
		host.speaks(7, 0.3);
		await expect
			.poll(() => host.of('played'))
			.toContainEqual({ type: 'played', id: 7, done: true });
		expect(await app.evaluate(() => (window as never as { order: string[] }).order)).toEqual([
			'microphone',
			'speakers'
		]);
	});
});

test.describe('on a touch screen', () => {
	test.use({ hasTouch: true, isMobile: true, viewport: { width: 1024, height: 700 } });

	test('the arrow beside the mic opens the menu', async ({ app }) => {
		await app.getByRole('button', { name: 'More ways to talk' }).tap();
		await app.getByRole('menuitemcheckbox', { name: 'Conversation' }).tap();
		await expect(talk(app)).toContainText('Listening');
		await mic(app).tap();
		await expect(talk(app)).toBeHidden();
	});
});

test.describe('on a phone', () => {
	test.use({
		viewport: { width: 360, height: 616 },
		session: { role: 'owner', user_id: 'ann-id', shell: 'own' }
	});

	test('its sign and the rest of the header are on the screen', async ({ app }) => {
		await mic(app).click({ button: 'right' });
		await app.getByRole('menuitemcheckbox', { name: 'Conversation' }).click();
		await expect(talk(app)).toContainText('Listening');
		await app.getByPlaceholder(/^Type a message/).fill('How do whales sing?');
		await app.getByRole('button', { name: 'Send', exact: true }).click();
		await expect.poll(async () => (await callsOf(app, 'chat_send_turn')).length).toBe(1);
		await turn(app, {
			type: 'usageUpdate',
			prompt_tokens: 28_400,
			completion_tokens: 900,
			total_tokens: 29_300
		});
		await expect(app.locator('header').getByText('28K / 33K')).toBeInViewport({ ratio: 1 });
		expect(await offScreen(app)).toEqual([]);
	});
});
