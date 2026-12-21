import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { inflateSync } from 'node:zlib';
import { REMOTE, seed, useScenario, role, shown, llmRequests } from '../helpers.mjs';

/**
 * The Web preview helper on each platform's own webview: the agent opens a
 * page in the session's preview window, takes a picture of it there
 * (WebKitGTK, WebView2 or WKWebView's own snapshot) and reads what it
 * logged. The picture is the one the model was sent, cropped to the page.
 */

/** The page's header colour, which the picture's top-left corner must be. */
const HEADER = [0x1d, 0x35, 0x57];
/** The page's background, which its bottom edge must be. */
const BACKGROUND = [0xf4, 0xf1, 0xea];
const PAGE = `<!doctype html>
<html><head><meta charset="utf-8"><title>Plans</title>
<style>body{margin:0;background:#f4f1ea}h1{margin:0;height:160px;background:#1d3557;color:#fff}</style>
</head><body><h1>Plans</h1><img src="img/badge.svg" alt="badge">
<script>console.warn('pricing data is a placeholder');document.querySelector('.missing').textContent='x';</script>
</body></html>
`;

/** The settings, with the fake model able to see pictures. */
function seeing() {
	const backend = REMOTE.inferenceBackend;
	const [server] = backend.remoteServers;
	const model = { ...server.models['fake-model'], vision: true };
	return {
		...REMOTE,
		inferenceBackend: {
			...backend,
			remoteServers: [{ ...server, models: { 'fake-model': model } }]
		}
	};
}

/** Every content part of every message the model was sent. */
function parts(requests) {
	return requests.flatMap((r) =>
		(r.messages ?? []).flatMap((m) =>
			Array.isArray(m.content) ? m.content : [{ type: 'text', text: m.content ?? '' }]
		)
	);
}

/**
 * An 8-bit RGB or RGBA PNG's size and the pixel at (x, y). Enough PNG for
 * the picture the app encodes: no palette, no interlace.
 */
function pngPixel(buf, x, y) {
	const width = buf.readUInt32BE(16);
	const height = buf.readUInt32BE(20);
	const depth = buf[24];
	const colour = buf[25];
	if (depth !== 8 || ![2, 6].includes(colour) || buf[28] !== 0) {
		throw new Error(`unexpected PNG: depth ${depth}, colour type ${colour}`);
	}
	const bpp = colour === 6 ? 4 : 3;
	const idat = [];
	for (let at = 8; at < buf.length;) {
		const len = buf.readUInt32BE(at);
		const type = buf.toString('ascii', at + 4, at + 8);
		if (type === 'IDAT') idat.push(buf.subarray(at + 8, at + 8 + len));
		at += 12 + len;
	}
	const raw = inflateSync(Buffer.concat(idat));
	const stride = width * bpp;
	const rows = [];
	let prev = Buffer.alloc(stride);
	for (let r = 0; r <= y; r++) {
		const filter = raw[r * (stride + 1)];
		const line = Buffer.from(raw.subarray(r * (stride + 1) + 1, (r + 1) * (stride + 1)));
		for (let i = 0; i < stride; i++) {
			const a = i >= bpp ? line[i - bpp] : 0;
			const b = prev[i];
			const c = i >= bpp ? prev[i - bpp] : 0;
			const p = a + b - c;
			const pa = Math.abs(p - a);
			const pb = Math.abs(p - b);
			const pc = Math.abs(p - c);
			const paeth = pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
			const add = [0, a, b, (a + b) >> 1, paeth][filter];
			line[i] = (line[i] + add) & 0xff;
		}
		rows.push(line);
		prev = line;
	}
	const px = rows[y].subarray(x * bpp, x * bpp + 3);
	return { width, height, rgb: [...px] };
}

describe('the Web preview', function () {
	let base = '';
	let project = '';

	before(function () {
		// WebView2 blocks the page in the preview window's frame (#2027); the
		// picture itself works there, of the blocked page.
		if (process.platform === 'win32') this.skip();
		base = mkdtempSync(join(tmpdir(), 'haruspex-e2e-preview-'));
		project = join(base, 'project');
		mkdirSync(join(project, 'site'), { recursive: true });
		writeFileSync(join(project, 'site', 'index.html'), PAGE);
		const git = (...args) => execFileSync('git', args, { cwd: project, stdio: 'ignore' });
		git('init', '-q', '-b', 'main');
		git('-c', 'user.name=e2e', '-c', 'user.email=e2e@example.com', 'add', '.');
		git('-c', 'user.name=e2e', '-c', 'user.email=e2e@example.com', 'commit', '-q', '-m', 'init');
	});

	after(() => {
		// The session may still hold the folder open (Windows refuses then).
		if (base) {
			try {
				rmSync(base, { recursive: true, force: true });
			} catch {
				// Left in the temp folder.
			}
		}
	});

	it("lets the agent take a picture of the preview window and read the page's console", async () => {
		await useScenario('preview-look');
		await seed({ ...seeing(), codeLastRoot: project });
		await (await role('tab', 'Code')).click();
		await (await role('button', 'New session')).click();
		// The dialog starts from the last folder used: a label on Linux and
		// macOS, a field on Windows (beside its WSL picker).
		await browser.waitUntil(
			() =>
				browser.execute(
					(p) =>
						[...document.querySelectorAll('code[title], input')].some(
							(e) => e.title === p || e.value === p
						),
					project
				),
			{ timeoutMsg: 'the new-session dialog never showed the folder' }
		);
		await (await role('button', 'Start session')).click();
		await role('tab', 'project · new session', 'prefix');

		const input = await shown(() => $$('textarea[aria-label="Message"]'));
		await input.setValue('check the pricing page');
		await browser.keys('Enter');

		const thread = await shown(() => $$('[data-testid="code-transcript"]'));
		// The turn ends with the scenario's answer, or the fake model's note
		// when a tool's result wasn't what it expected.
		await browser.waitUntil(
			async () => /Checked the page\.|no scenario matched/.test(await thread.getText()),
			{ timeout: 60_000, timeoutMsg: 'the turn never answered' }
		);

		// Kept before any check, so a failure still leaves the evidence.
		const sent = parts(await llmRequests());
		const picture = sent.find((p) => p.type === 'image_url')?.image_url?.url ?? '';
		const logged =
			sent
				.filter((p) => p.type === 'text')
				.map((p) => p.text)
				.find((t) => /^(Console of|No page has loaded)/.test(t)) ?? '';
		const out = join(process.cwd(), 'e2e', 'app', 'output');
		mkdirSync(out, { recursive: true });
		writeFileSync(join(out, `preview-console-${process.platform}.txt`), logged);
		const png = picture ? Buffer.from(picture.split(',')[1], 'base64') : Buffer.alloc(0);
		if (picture) writeFileSync(join(out, `preview-picture-${process.platform}.png`), png);

		expect(await thread.getText()).toContain('Checked the page.');
		expect(picture).toMatch(/^data:image\/png;base64,/);

		// The page alone: its header at the top-left, not the window's toolbar.
		const { width, height, rgb } = pngPixel(png, 4, 4);
		expect(width).toBeGreaterThan(300);
		expect(height).toBeGreaterThan(200);
		for (let i = 0; i < 3; i++) expect(Math.abs(rgb[i] - HEADER[i])).toBeLessThan(12);
		// And nothing of the window's below it: the bottom row is the page's
		// background, not a strip of the window around it.
		const bottom = pngPixel(png, 4, height - 2).rgb;
		for (let i = 0; i < 3; i++) expect(Math.abs(bottom[i] - BACKGROUND[i])).toBeLessThan(12);

		expect(logged).toContain('[warn] pricing data is a placeholder');
		expect(logged).toMatch(/\[error\] Uncaught .*\(site\/index\.html:\d+:\d+\)/);
		expect(logged).toContain('[error] Failed to load img: site/img/badge.svg');
	});
});
