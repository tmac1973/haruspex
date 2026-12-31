// Haruspex's preview bridge. The preview server adds this script to every
// HTML page it serves on this computer. It sends what the page logs back to
// that server, for the Code tab's `preview_console`. In a page the preview
// window frames, it also takes the agent's actions from that server and does
// them in the page (`preview_read`, `preview_act`), and asks the window for
// animation frames. It talks to nothing else.
(() => {
	const self = document.currentScript;
	if (!self || window.__haruspexConsole) return;
	window.__haruspexConsole = true;
	// `<session address>/.haruspex/`.
	const dir = self.src.replace(/bridge\.js(\?.*)?$/, '');
	const url = `${dir}console`;
	// The session folder's address: lines name files relative to it.
	const base = dir.replace(/\.haruspex\/$/, '');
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

	// The rest is for the page the preview window frames and no other: not a
	// page opened in a browser, not a frame inside it.
	if (window.parent === window || window.parent !== window.top) return;

	// WebKit holds a frame from another origin near 30 animation frames a
	// second until the user clicks or types in it. The window isn't held back,
	// so until then callbacks run on its frames (`src/lib/preview/pace.ts`).
	if (!/\bChrome\//.test(navigator.userAgent)) {
		const FRAME = 'haruspex-preview-frame';
		const request = window.requestAnimationFrame.bind(window);
		const cancel = window.cancelAnimationFrame.bind(window);
		/** Callbacks for the next frame, and those of the frame being run. */
		let next = new Map();
		let now = new Map();
		// Far past any id the browser gives out.
		let id = 1e9;
		// One question at a time: two would run every callback twice a frame.
		let asked = false;
		let answered = false;
		let fallback = false;
		const run = () => {
			now = next;
			next = new Map();
			const time = performance.now();
			for (const [key, callback] of now) {
				now.delete(key);
				try {
					callback(time);
				} catch (e) {
					// As the browser does: the other callbacks still run.
					reportError(e);
				}
			}
		};
		window.requestAnimationFrame = (callback) => {
			if (typeof callback !== 'function' || navigator.userActivation?.hasBeenActive)
				return request(callback);
			next.set(++id, callback);
			if (!asked) {
				asked = true;
				window.parent.postMessage(FRAME, '*');
			}
			// Until the window has answered once, it may never.
			if (!answered && !fallback) {
				fallback = true;
				request(() => {
					fallback = false;
					if (!answered) run();
				});
			}
			return id;
		};
		window.cancelAnimationFrame = (key) => {
			if (!next.delete(key) && !now.delete(key)) cancel(key);
		};
		addEventListener('message', (e) => {
			if (e.source !== window.parent || e.data !== FRAME) return;
			e.stopImmediatePropagation();
			asked = false;
			answered = true;
			run();
		});
	}

	const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
	const clean = (s) =>
		String(s || '')
			.replace(/\s+/g, ' ')
			.trim();
	const short = (s, n = 120) => (s.length > n ? `${s.slice(0, n - 1)}…` : s);
	const page = () => location.href.split(base).join('');
	const scroller = () => document.scrollingElement || document.documentElement;
	const where = () => {
		const most = Math.max(0, scroller().scrollHeight - innerHeight);
		return `scrolled ${Math.round(scrollY)} of ${Math.round(most)} px`;
	};
	/** What the last `read` numbered: ref `e<n>` is `refs[n - 1]`. */
	const refs = [];

	const control = (el) => /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName);
	const roleOf = (el) => {
		const r = el.getAttribute('role');
		if (r) return r;
		const tag = el.tagName;
		if (tag === 'A') return 'link';
		if (tag === 'BUTTON' || tag === 'SUMMARY') return 'button';
		if (tag === 'SELECT') return 'select';
		if (tag === 'TEXTAREA') return 'textbox';
		if (tag === 'INPUT') {
			const t = el.type;
			if (t === 'checkbox' || t === 'radio') return t;
			if (/^(button|submit|reset|image)$/.test(t)) return 'button';
			if (t === 'range') return 'slider';
			if (t === 'file') return 'file picker';
			return 'textbox';
		}
		if (el.isContentEditable) return 'textbox';
		return 'clickable';
	};
	const nameOf = (el) => {
		const aria = clean(el.getAttribute('aria-label'));
		if (aria) return aria;
		const by = el.getAttribute('aria-labelledby');
		if (by) {
			const t = clean(
				by
					.split(/\s+/)
					.map((id) => document.getElementById(id)?.textContent)
					.join(' ')
			);
			if (t) return t;
		}
		if (el.labels && el.labels.length) {
			// A label's own words, not those of the controls inside it.
			const words = (l) => {
				const c = l.cloneNode(true);
				for (const n of c.querySelectorAll('input, select, textarea, button')) n.remove();
				return c.textContent;
			};
			const t = clean([...el.labels].map(words).join(' '));
			if (t) return t;
		}
		if (el.tagName === 'INPUT' && /^(button|submit|reset)$/.test(el.type)) return clean(el.value);
		if (!control(el)) {
			const t = clean(el.innerText ?? el.textContent);
			if (t) return t;
			const img = el.querySelector('img[alt]');
			if (img && clean(img.alt)) return clean(img.alt);
		}
		return clean(
			el.getAttribute('placeholder') || el.getAttribute('title') || el.getAttribute('name')
		);
	};
	const describe = (el) => {
		const role = roleOf(el);
		const name = nameOf(el);
		let s = name ? `${role} "${short(name)}"` : role;
		if (el.tagName === 'A') s += ` → ${short(el.getAttribute('href') || '', 200)}`;
		if (/^(checkbox|radio|switch)$/.test(role)) {
			const on = el.checked || el.getAttribute('aria-checked') === 'true';
			s += on ? ' [checked]' : ' [unchecked]';
		} else if (el.tagName === 'SELECT') {
			const shown = clean(el.selectedOptions[0]?.textContent);
			const all = [...el.options].slice(0, 30).map((o) => `"${short(clean(o.textContent), 60)}"`);
			s += ` value "${shown}", options ${all.join(', ')}`;
		} else if (role === 'textbox') {
			const v = el.isContentEditable ? clean(el.innerText) : String(el.value ?? '');
			s += ` value "${short(v, 200)}"`;
		}
		if (el.disabled || el.getAttribute('aria-disabled') === 'true') s += ' [disabled]';
		return s;
	};
	const actionable = (el) => {
		const tag = el.tagName;
		if (tag === 'A') return el.hasAttribute('href');
		if (/^(BUTTON|SELECT|TEXTAREA|SUMMARY)$/.test(tag)) return true;
		if (tag === 'INPUT') return el.type !== 'hidden';
		const r = el.getAttribute('role');
		if (
			r &&
			/^(button|link|checkbox|radio|switch|tab|menuitem|option|textbox|combobox|slider)$/.test(r)
		)
			return true;
		if (el.isContentEditable) return !el.parentElement?.isContentEditable;
		if (el.hasAttribute('onclick')) return true;
		const ti = el.getAttribute('tabindex');
		return ti !== null && Number(ti) >= 0;
	};
	const BLOCK = /^(block|flex|grid|list-item|table|table-row|table-cell|table-caption|flow-root)$/;
	const MAX_NODES = 6000;
	const MAX_READ = 30000;

	/** The page as text, with a ref on each thing the agent can work. */
	const read = () => {
		refs.length = 0;
		const out = [];
		let text = '';
		let nodes = 0;
		const flush = () => {
			const t = clean(text);
			text = '';
			if (t) out.push(t);
		};
		const walk = (node) => {
			if (++nodes > MAX_NODES) return;
			if (node.nodeType === 3) {
				text += node.data;
				return;
			}
			if (node.nodeType !== 1) return;
			const el = node;
			const tag = el.tagName;
			if (/^(SCRIPT|STYLE|NOSCRIPT|TEMPLATE|HEAD)$/.test(tag)) return;
			if (el.hidden || el.getAttribute('aria-hidden') === 'true') return;
			const style = getComputedStyle(el);
			if (style.display === 'none' || style.visibility === 'hidden') return;
			if (actionable(el)) {
				flush();
				refs.push(el);
				out.push(`[e${refs.length}] ${describe(el)}`);
				return;
			}
			if (tag === 'IMG') {
				const alt = clean(el.alt);
				text += alt ? ` [image: ${alt}] ` : ' [image] ';
				return;
			}
			if (tag === 'BR') {
				text += ' ';
				return;
			}
			const heading = /^H([1-6])$/.exec(tag);
			const block = heading || BLOCK.test(style.display);
			if (block) flush();
			if (heading) text += `${'#'.repeat(Number(heading[1]))} `;
			else if (tag === 'LI') text += '- ';
			for (const c of el.childNodes) walk(c);
			if (block) flush();
		};
		walk(document.body || document.documentElement);
		flush();
		const head = `Page ${page()} "${clean(document.title)}" · viewport ${innerWidth}×${innerHeight} · ${where()}`;
		let body = out.filter((l) => !/^#+$/.test(l)).join('\n');
		if (nodes > MAX_NODES) body += '\n[… the page goes on]';
		if (body.length > MAX_READ)
			body = `${body.slice(0, MAX_READ)}\n[… cut at ${MAX_READ} characters]`;
		return `${head}\n${body || '(no text)'}`;
	};

	const target = (a) => {
		const m = /^e(\d+)$/.exec(a.ref || '');
		const el = m && refs[Number(m[1]) - 1];
		if (!el || !el.isConnected)
			throw new Error(`No element ${a.ref} on the page now: call preview_read for fresh refs.`);
		if (el.disabled) throw new Error(`${describe(el)} is disabled.`);
		return el;
	};
	const into = (el) =>
		el.scrollIntoView({ block: 'center', inline: 'nearest', behavior: 'instant' });
	const press = (el, key) => {
		const o = { key, bubbles: true, cancelable: true, composed: true };
		const go = el.dispatchEvent(new KeyboardEvent('keydown', o));
		el.dispatchEvent(new KeyboardEvent('keyup', o));
		// What the browser itself does for a real key, which a script's doesn't.
		if (go && key === 'Enter') {
			if (el.tagName === 'INPUT' && el.form) {
				if (el.form.requestSubmit) el.form.requestSubmit();
				else el.form.submit();
				return 'Pressed Enter, which submitted the form.';
			}
			if (roleOf(el) === 'button' || el.tagName === 'A') {
				el.click();
				return `Pressed Enter on ${describe(el)}.`;
			}
		}
		if (go && key === ' ' && /^(button|checkbox|radio|switch)$/.test(roleOf(el))) {
			el.click();
			return `Pressed Space on ${describe(el)}.`;
		}
		return `Pressed ${key}.`;
	};
	const setValue = (el, v) => {
		const set = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), 'value')?.set;
		if (set) set.call(el, v);
		else el.value = v;
	};

	/** Do `a`, telling `note` what it did first, in case the page leaves. */
	const act = async (a, note) => {
		switch (a.action) {
			case 'read':
				return read();
			case 'click': {
				const el = target(a);
				note(`Clicked ${describe(el)}.`);
				into(el);
				const o = { bubbles: true, cancelable: true, composed: true, view: window };
				if (typeof PointerEvent === 'function')
					el.dispatchEvent(new PointerEvent('pointerdown', o));
				el.dispatchEvent(new MouseEvent('mousedown', o));
				el.focus?.({ preventScroll: true });
				if (typeof PointerEvent === 'function') el.dispatchEvent(new PointerEvent('pointerup', o));
				el.dispatchEvent(new MouseEvent('mouseup', o));
				el.click();
				return `Clicked ${describe(el)}.`;
			}
			case 'type': {
				const el = target(a);
				if (el.readOnly) throw new Error(`${describe(el)} is read-only.`);
				into(el);
				el.focus?.();
				const text = String(a.text);
				if (el.isContentEditable) el.textContent = text;
				else if (control(el) && el.tagName !== 'SELECT') setValue(el, text);
				else throw new Error(`${describe(el)} doesn't take text: click it instead.`);
				el.dispatchEvent(
					new InputEvent('input', { bubbles: true, inputType: 'insertText', data: text })
				);
				el.dispatchEvent(new Event('change', { bubbles: true }));
				let done = `Typed into ${roleOf(el)} "${short(nameOf(el))}".`;
				note(done);
				if (a.submit) done += ` ${press(el, 'Enter')}`;
				return done;
			}
			case 'select': {
				const el = target(a);
				if (el.tagName !== 'SELECT')
					throw new Error(`${describe(el)} isn't a select: click it instead.`);
				const want = clean(a.text).toLowerCase();
				const opts = [...el.options];
				const opt =
					opts.find((o) => o.value === a.text) ||
					opts.find((o) => clean(o.textContent).toLowerCase() === want);
				if (!opt) throw new Error(`No option "${a.text}" in ${describe(el)}.`);
				el.value = opt.value;
				el.dispatchEvent(new Event('input', { bubbles: true }));
				el.dispatchEvent(new Event('change', { bubbles: true }));
				return `Picked "${clean(opt.textContent)}" in select "${short(nameOf(el))}".`;
			}
			case 'press': {
				const el = a.ref ? target(a) : document.activeElement || document.body;
				if (a.ref) el.focus?.();
				return press(el, String(a.key));
			}
			case 'scroll': {
				if (a.ref) into(target(a));
				else if (a.to === 'top') scrollTo({ top: 0, behavior: 'instant' });
				else if (a.to === 'bottom') scrollTo({ top: scroller().scrollHeight, behavior: 'instant' });
				else scrollBy({ top: (a.to === 'up' ? -0.8 : 0.8) * innerHeight, behavior: 'instant' });
				await sleep(100);
				return `Scrolled: ${where()}.`;
			}
			default:
				throw new Error(`Unknown action ${a.action}.`);
		}
	};

	const answer = (body) => {
		try {
			if (navigator.sendBeacon && navigator.sendBeacon(`${dir}reply`, body)) return;
		} catch {
			// Fall through to fetch.
		}
		void fetch(`${dir}reply`, { method: 'POST', body }).catch(() => {});
	};
	/** The action being done: its reply goes the moment the page leaves. */
	let doing = null;
	// `beforeunload`: the page means to leave, though it may still stay.
	let unloading = false;
	// `pagehide`: it has gone, and takes no more actions.
	let leaving = false;
	const finish = () => {
		if (!doing || doing.sent) return;
		doing.sent = true;
		answer(JSON.stringify({ id: doing.id, ok: doing.ok, text: doing.text, navigating: unloading }));
	};
	addEventListener('beforeunload', () => {
		unloading = true;
		finish();
	});
	addEventListener('pagehide', () => {
		unloading = true;
		leaving = true;
		finish();
	});
	addEventListener('pageshow', (e) => {
		if (!e.persisted) return;
		unloading = false;
		leaving = false;
		void poll();
	});

	const run = async (a) => {
		unloading = false;
		doing = { id: a.id, ok: true, text: 'Done.', sent: false };
		const note = (t) => {
			doing.text = t;
		};
		try {
			note(await act(a, note));
			// A click's handlers, and the navigation it may start.
			if (a.action !== 'read') await sleep(250);
		} catch (e) {
			doing.ok = false;
			note(e instanceof Error ? e.message : String(e));
		}
		finish();
	};
	const poll = async () => {
		while (!leaving) {
			let res;
			try {
				res = await fetch(`${dir}next`, { cache: 'no-store' });
			} catch {
				await sleep(1000);
				continue;
			}
			// The session stopped.
			if (res.status === 404) return;
			if (res.status !== 200) {
				if (res.status !== 204) await sleep(1000);
				continue;
			}
			let a;
			try {
				a = await res.json();
			} catch {
				continue;
			}
			await run(a);
		}
	};
	if (document.readyState === 'loading') addEventListener('DOMContentLoaded', () => void poll());
	else void poll();
})();
