/**
 * Print from Chat and Notebooks. The HTML goes to Rust (`print_open`), which
 * opens a print window on the `/print` route; that window shows it with a
 * print stylesheet and its Print button opens the system dialog. A browser
 * prints it itself, from a hidden frame.
 */
import { invoke } from '@tauri-apps/api/core';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import paperCss from '#lib/share/paper.css?raw';
import { sanitizeHtml } from '#lib/sanitize.ts';
import { showToast } from '#lib/stores/toasts.svelte.ts';
import { errMessage } from '#lib/utils/error.ts';
import type { PrintDoc } from '#lib/ipc/gen/PrintDoc.ts';

/** Buttons Chat adds to rendered Markdown that do something; dropped on paper. */
const ACTION_BUTTONS = [
	'copy',
	'shell-paste',
	'shell-run',
	'notebook-add-table',
	'code-preview'
].map((a) => `button[data-action="${a}"]`);

/**
 * Rendered Chat or notebook HTML made fit for paper: action buttons gone,
 * buttons that wrap text (a notebook link, a code path) turned back into
 * text, and folded sections opened.
 */
export function printable(html: string): string {
	const doc = new DOMParser().parseFromString(`<body>${sanitizeHtml(html)}</body>`, 'text/html');
	doc.querySelectorAll(ACTION_BUTTONS.join(',')).forEach((b) => b.remove());
	doc.querySelectorAll('.code-actions').forEach((b) => b.remove());
	doc.querySelectorAll('button').forEach((b) => {
		const span = doc.createElement('span');
		span.append(...b.childNodes);
		b.replaceWith(span);
	});
	doc.querySelectorAll('details').forEach((d) => d.setAttribute('open', ''));
	return doc.body.innerHTML;
}

/** The last frame printed from, kept while the browser's dialog may still read it. */
let frame: HTMLIFrameElement | null = null;

/** Open this browser's print dialog on `doc`, and nothing else of the page. */
async function printInBrowser(doc: PrintDoc): Promise<void> {
	frame?.remove();
	const f = document.createElement('iframe');
	frame = f;
	// No scripts: `allow-modals` is the print dialog, which this page opens.
	f.setAttribute('sandbox', 'allow-same-origin allow-modals');
	f.setAttribute('aria-hidden', 'true');
	f.tabIndex = -1;
	// Off the screen, not `display: none`, which prints blank in some browsers.
	f.style.cssText = 'position:fixed;left:-10000px;width:800px;height:600px;border:0';
	const loaded = new Promise((done) => f.addEventListener('load', done, { once: true }));
	f.srcdoc = `<!doctype html><meta charset="utf-8"><style>${paperCss}</style><article class="paper">${doc.html}</article>`;
	document.body.append(f);
	await loaded;
	const win = f.contentWindow;
	if (!win || !f.contentDocument) throw new Error('the page to print did not open');
	f.contentDocument.title = doc.title;
	await Promise.all([...f.contentDocument.images].map((img) => img.decode().catch(() => {})));
	win.focus();
	win.print();
}

/** Open a print window on `html`. Reports a failure as a toast. */
export async function printHtml(title: string, html: string): Promise<void> {
	try {
		const doc: PrintDoc = { title, html: printable(html) };
		if (isTauriRuntime()) await invoke('print_open', { doc });
		else await printInBrowser(doc);
	} catch (e) {
		showToast(`Couldn't print: ${errMessage(e)}`, { kind: 'error' });
	}
}
