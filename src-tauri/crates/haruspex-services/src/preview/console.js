// Haruspex's preview console bridge. The preview server adds this script to
// every HTML page it serves on this computer, so the Code tab's agent can read
// what the page logged (`preview_console`). It sends each line back to the
// server that served the page and touches nothing else.
(() => {
	const self = document.currentScript;
	if (!self || window.__haruspexConsole) return;
	window.__haruspexConsole = true;
	const url = self.src.replace(/\.js(\?.*)?$/, '');
	// The session folder's address: lines name files relative to it.
	const base = url.replace(/\.haruspex\/console$/, '');
	const MAX = 4000;
	const queue = [];
	let timer = 0;

	const flush = () => {
		timer = 0;
		if (!queue.length) return;
		const body = JSON.stringify(queue.splice(0));
		try {
			if (navigator.sendBeacon && navigator.sendBeacon(url, body)) return;
		} catch {
			// Fall through to fetch.
		}
		try {
			void fetch(url, { method: 'POST', body, keepalive: true }).catch(() => {});
		} catch {
			// Nowhere to send it.
		}
	};
	const push = (m) => {
		queue.push(m);
		if (!timer) timer = setTimeout(flush, 50);
	};
	const show = (v) => {
		if (typeof v === 'string') return v;
		if (v instanceof Error) {
			// V8's stack starts with the message; WebKit's is only the frames.
			const head = `${v.name}: ${v.message}`;
			const stack = v.stack || '';
			if (!stack) return head;
			return stack.includes(v.message) ? stack : `${head}\n${stack}`;
		}
		try {
			const s = JSON.stringify(v);
			if (s !== undefined) return s;
		} catch {
			// A cycle, a BigInt: fall back to String.
		}
		try {
			return String(v);
		} catch {
			return '[unprintable]';
		}
	};
	const line = (level, text) =>
		push({ k: 'log', level, text: text.split(base).join('').slice(0, MAX) });

	push({ k: 'load', page: location.pathname + location.search });
	for (const level of ['log', 'info', 'warn', 'error', 'debug']) {
		const original = console[level];
		console[level] = function (...args) {
			try {
				line(level, args.map(show).join(' '));
			} catch {
				// Never break the page's own logging.
			}
			return original.apply(this, args);
		};
	}
	addEventListener(
		'error',
		(e) => {
			if (e instanceof ErrorEvent) {
				// Chromium's message already says "Uncaught"; WebKit's doesn't.
				const text = e.message || (e.error ? show(e.error) : 'error');
				const where = e.filename ? ` (${e.filename}:${e.lineno}:${e.colno})` : '';
				line('error', `${/^Uncaught\b/.test(text) ? '' : 'Uncaught '}${text}${where}`);
				return;
			}
			const t = e.target;
			const src = t && (t.currentSrc || t.src || t.href);
			if (src) line('error', `Failed to load ${t.tagName.toLowerCase()}: ${src}`);
		},
		true
	);
	addEventListener('unhandledrejection', (e) =>
		line('error', `Unhandled rejection: ${show(e.reason)}`)
	);
	addEventListener('pagehide', flush);
})();
