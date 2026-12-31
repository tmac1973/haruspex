import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { paceFrame, PREVIEW_FRAME } from './pace.ts';

afterEach(() => vi.unstubAllGlobals());

describe('paceFrame', () => {
	const setUp = () => {
		const frames: (() => void)[] = [];
		vi.stubGlobal('requestAnimationFrame', (f: () => void) => frames.push(f));
		const page = { postMessage: vi.fn() };
		return { frames, page, win: page as unknown as Window };
	};
	const message = (source: unknown, data: unknown) => ({ source, data }) as unknown as MessageEvent;

	it('answers the page on the next frame', () => {
		const { frames, page, win } = setUp();
		paceFrame(message(page, PREVIEW_FRAME), win);
		expect(page.postMessage).not.toHaveBeenCalled();
		frames.forEach((f) => f());
		expect(page.postMessage).toHaveBeenCalledExactlyOnceWith(PREVIEW_FRAME, '*');
	});

	it('answers nothing else', () => {
		const { frames, page, win } = setUp();
		paceFrame(message({}, PREVIEW_FRAME), win);
		paceFrame(message(page, 'hello'), win);
		paceFrame(message(page, PREVIEW_FRAME), null);
		expect(frames).toHaveLength(0);
	});
});

/** The page's side: the script Rust adds to it, run with a page made up here. */
describe('the preview script', () => {
	const SCRIPT = readFileSync(
		join(process.cwd(), 'src-tauri/crates/haruspex-services/src/preview/bridge.js'),
		'utf8'
	);
	const WEBKIT =
		'Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 Version/26.0 Safari/605.1.15';
	const CHROMIUM = 'Mozilla/5.0 (X11) AppleWebKit/537.36 Chrome/143.0.0.0 Safari/537.36';

	function load(userAgent: string) {
		const asked: unknown[] = [];
		const native = new Map<number, (t: number) => void>();
		let ids = 0;
		const listeners: ((e: unknown) => void)[] = [];
		const parent = { postMessage: (m: unknown) => asked.push(m) };
		const activation = { hasBeenActive: false };
		const window = {
			parent,
			top: parent,
			requestAnimationFrame: (f: (t: number) => void) => (native.set(++ids, f), ids),
			cancelAnimationFrame: (id: number) => void native.delete(id)
		};
		const errors: unknown[] = [];
		const globals = {
			window,
			document: {
				currentScript: { src: 'http://127.0.0.1:1/t/.haruspex/bridge.js' },
				readyState: 'complete'
			},
			navigator: { userAgent, userActivation: activation, sendBeacon: () => true },
			location: { pathname: '/t/a.html', search: '', href: 'http://127.0.0.1:1/t/a.html' },
			console: { log() {}, info() {}, warn() {}, error() {}, debug() {} },
			fetch: () => Promise.resolve({ status: 404 }),
			reportError: (e: unknown) => errors.push(e),
			addEventListener: (type: string, f: (e: unknown) => void) => {
				if (type === 'message') listeners.push(f);
			}
		};
		new Function(...Object.keys(globals), SCRIPT)(...Object.values(globals));
		const answer = (source: unknown = parent) => {
			const e = { source, data: PREVIEW_FRAME, stopImmediatePropagation: vi.fn() };
			listeners.forEach((f) => f(e));
		};
		const nativeFrame = () => {
			const due = [...native.values()];
			native.clear();
			due.forEach((f) => f(0));
		};
		return { window, asked, native, answer, nativeFrame, activation, errors };
	}

	/** A page's usual loop; returns how often it has run. */
	function loop(window: { requestAnimationFrame: (f: () => void) => number }) {
		let n = 0;
		const f = () => {
			n++;
			window.requestAnimationFrame(f);
		};
		window.requestAnimationFrame(f);
		return () => n;
	}

	it('runs a loop once for each frame the window gives', () => {
		const page = load(WEBKIT);
		const ran = loop(page.window);
		expect(page.asked).toEqual([PREVIEW_FRAME]);
		for (let i = 0; i < 5; i++) page.answer();
		expect(ran()).toBe(5);
		expect(page.asked).toHaveLength(6);
		// The browser's own slower frames add none.
		page.nativeFrame();
		page.nativeFrame();
		expect(ran()).toBe(5);
	});

	it("keeps the browser's frames while the window doesn't answer", () => {
		const page = load(WEBKIT);
		const ran = loop(page.window);
		for (let i = 0; i < 4; i++) page.nativeFrame();
		expect(ran()).toBe(4);
		expect(page.asked).toHaveLength(1);
		// Its late answer doesn't leave two loops running.
		page.answer();
		page.nativeFrame();
		expect(ran()).toBe(5);
	});

	it("goes back to the browser's frames once the user has clicked", () => {
		const page = load(WEBKIT);
		const ran = loop(page.window);
		page.answer();
		page.nativeFrame();
		page.activation.hasBeenActive = true;
		page.answer();
		expect(ran()).toBe(2);
		const asked = page.asked.length;
		page.nativeFrame();
		page.nativeFrame();
		expect(ran()).toBe(4);
		expect(page.asked).toHaveLength(asked);
	});

	it('cancels a callback, in the same frame too, and outlives one that throws', () => {
		const page = load(WEBKIT);
		const ran: string[] = [];
		const { window } = page;
		window.cancelAnimationFrame(window.requestAnimationFrame(() => ran.push('cancelled')));
		window.requestAnimationFrame(() => {
			ran.push('first');
			window.cancelAnimationFrame(second);
			throw new Error('broken');
		});
		const second = window.requestAnimationFrame(() => ran.push('second'));
		window.requestAnimationFrame(() => ran.push('third'));
		page.answer({});
		expect(ran).toEqual([]);
		page.answer();
		expect(ran).toEqual(['first', 'third']);
		expect(page.errors).toHaveLength(1);
	});

	it("leaves Chromium's frames alone", () => {
		const page = load(CHROMIUM);
		const ran = loop(page.window);
		expect(page.asked).toEqual([]);
		page.nativeFrame();
		expect(ran()).toBe(1);
	});
});
