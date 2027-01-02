<script lang="ts">
	import { invoke } from '@tauri-apps/api/core';
	import { logDebug } from '#lib/debugLog.ts';
	import { errMessage } from '#lib/utils/error.ts';
	import { isNarrowScreen } from '#lib/utils/narrowScreen.ts';
	import { callRpc, isRemoteBrowser } from '#lib/ipc/transport.ts';
	import { writeToPty } from '#lib/shell/ptyWrite.ts';
	import { onMount, onDestroy } from 'svelte';
	import Terminal, { type TerminalHandle } from '#lib/components/shell/Terminal.svelte';
	import {
		registerTerminalSnapshot,
		clearTerminalSnapshot
	} from '#lib/stores/shellTerminalSnapshot.ts';
	import ChatSidebar from '#lib/components/shell/ChatSidebar.svelte';
	import Modal from '#lib/components/Modal.svelte';
	import ModalButton from '#lib/components/ModalButton.svelte';
	import { classifyShellRisk, type RiskMatch } from '#lib/shell/riskyCommands.ts';
	import { stripCommandComments, toPtyPaste } from '#lib/shell/commandBlock.ts';
	import { getActiveTab } from '#lib/stores/activeTab.svelte.ts';
	import { mayUseShellAgent } from '#lib/stores/sessionRole.svelte.ts';
	import { getActiveShellId, type ShellSession } from '#lib/stores/shell.svelte.ts';

	const {
		session,
		standalone = false,
		attachSessionId
	}: { session: ShellSession; standalone?: boolean; attachSessionId?: number } = $props();

	// Only the active pane responds to window/document-level events. All panes
	// stay mounted (so background PTYs survive), so every pane registers these
	// listeners — this guard ensures just one acts. A standalone pane (its own
	// detached window) is always the active one.
	const isActive = $derived(
		standalone || (getActiveTab() === 'shell' && getActiveShellId() === session.id)
	);

	let handle = $state<TerminalHandle | null>(null);
	let hasSelection = $state(false);
	let menu = $state<{ x: number; y: number } | null>(null);
	let copyFeedback = $state<string | null>(null);
	let riskyConfirm = $state<{
		command: string;
		reasons: RiskMatch[];
		action: 'paste' | 'run';
	} | null>(null);

	async function copySelectionToClipboard(): Promise<boolean> {
		const text = handle?.getSelection() ?? '';
		if (!text) return false;
		try {
			await navigator.clipboard.writeText(text);
			copyFeedback = 'Copied';
			setTimeout(() => (copyFeedback = null), 1200);
			return true;
		} catch (e) {
			logDebug('shell', 'clipboard.writeText failed', { error: errMessage(e) });
			return false;
		}
	}

	// A browser's own pastes (Ctrl+Shift+V, ⌘V, a middle click where the system
	// has one) reach xterm as paste events, so there only the menu's Paste
	// reads the clipboard. `clipboard_read_*` read this computer's, which isn't
	// the one the person is at.
	const inBrowser = isRemoteBrowser();
	const isMac = typeof navigator !== 'undefined' && navigator.userAgent.includes('Mac');

	/** The browser's clipboard, or null with the way to paste without it. */
	async function readBrowserClipboard(): Promise<string | null> {
		try {
			return await navigator.clipboard.readText();
		} catch (e) {
			logDebug('shell', 'clipboard.readText failed', { error: errMessage(e) });
			copyFeedback = `Press ${isMac ? '⌘V' : 'Ctrl+Shift+V'} to paste`;
			setTimeout(() => (copyFeedback = null), 4000);
			handle?.focus();
			return null;
		}
	}

	// Read the clipboard natively (Rust/arboard) rather than via
	// navigator.clipboard.readText(), which is unreliable under WebKitGTK and
	// often returns an empty string — the cause of paste working only
	// intermittently. Paste through xterm so bracketed-paste mode is honoured.
	async function pasteFromClipboard(): Promise<boolean> {
		if (!handle) return false;
		try {
			const text = inBrowser
				? await readBrowserClipboard()
				: await invoke<string>('clipboard_read_text');
			if (!text) return false;
			handle.paste(text);
			handle.focus();
			return true;
		} catch (e) {
			logDebug('shell', 'clipboard_read_text failed', { error: errMessage(e) });
			return false;
		}
	}

	// Middle-click pastes the X11/Wayland PRIMARY selection (whatever was last
	// highlighted, in any window) — the conventional terminal behaviour. The
	// webview can't read the primary selection, so we read it natively.
	async function pastePrimarySelection() {
		if (!handle) return;
		try {
			const text = await invoke<string>('clipboard_read_primary');
			if (!text) return;
			handle.paste(text);
			handle.focus();
		} catch (e) {
			logDebug('shell', 'clipboard_read_primary failed', { error: errMessage(e) });
		}
	}

	// WebKitGTK performs its own native middle-click paste into xterm's hidden
	// textarea on mouseup — and it pastes the regular CLIPBOARD, not PRIMARY —
	// which xterm picks up via its built-in `paste` DOM-event handler. That
	// would double-paste on top of our explicit PRIMARY paste below (with the
	// wrong text). preventDefault on this mousedown can't cancel it (the native
	// paste rides a separate event), so we arm a flag and swallow the one
	// native paste it triggers in onTerminalPasteCapture.
	let suppressNativePaste = false;
	let suppressPasteTimer: ReturnType<typeof setTimeout> | null = null;

	function onTerminalMouseDown(event: MouseEvent) {
		if (inBrowser || event.button !== 1) return; // middle button only
		event.preventDefault();
		suppressNativePaste = true;
		if (suppressPasteTimer) clearTimeout(suppressPasteTimer);
		// Safety release: if no native paste materialises (e.g. nothing in the
		// clipboard) don't leave the flag armed for a later, legitimate paste.
		suppressPasteTimer = setTimeout(() => (suppressNativePaste = false), 1000);
		void pastePrimarySelection();
	}

	// Capture phase on .terminal-pane runs before xterm's own paste listener on
	// the inner textarea, so stopPropagation here keeps xterm from handling the
	// native middle-click paste. Only fires for the paste armed by a middle
	// mousedown — Ctrl+Shift+V and the context menu paste via term.paste(),
	// which doesn't dispatch a DOM paste event, so they're unaffected.
	function onTerminalPasteCapture(event: ClipboardEvent) {
		if (!suppressNativePaste) return;
		suppressNativePaste = false;
		if (suppressPasteTimer) {
			clearTimeout(suppressPasteTimer);
			suppressPasteTimer = null;
		}
		event.preventDefault();
		event.stopPropagation();
	}

	function onTerminalReady(h: TerminalHandle) {
		handle = h;
		// Expose the terminal rasterizer to the shell_snapshot agent tool, keyed
		// by PTY session id (the tool only has ctx.shellSessionId to look it up).
		registerTerminalSnapshot(h.sessionId, h.snapshotImage);
		session.bindSession({
			sessionId: h.sessionId,
			context: h.context,
			getSelection: h.getSelection,
			restart: h.restart,
			serialize: h.serialize
		});
	}

	onDestroy(() => {
		if (handle) clearTerminalSnapshot(handle.sessionId);
	});

	type Shortcut = { match: (e: KeyboardEvent) => boolean; run: () => void };

	// Ctrl+Shift+A toggle sidebar (F1 is the app-wide shortcuts help),
	// Ctrl+` focus swap, Ctrl+Shift+C copy, Ctrl+Shift+V paste. Plain
	// Ctrl+C stays as SIGINT for bash; Ctrl+backtick is unused in readline.
	const shortcuts: Shortcut[] = [
		{
			match: (e) => e.ctrlKey && e.shiftKey && !e.altKey && e.code === 'KeyA',
			run: () => session.toggleSidebar()
		},
		{
			match: (e) => e.ctrlKey && !e.shiftKey && !e.altKey && e.code === 'Backquote',
			run: swapFocus
		},
		{
			match: (e) => e.ctrlKey && e.shiftKey && !e.altKey && e.code === 'KeyC',
			run: () => void copySelectionToClipboard()
		},
		{
			// Left to the browser, which pastes without asking. On a Mac it
			// doesn't know this one.
			match: (e) =>
				(!inBrowser || isMac) && e.ctrlKey && e.shiftKey && !e.altKey && e.code === 'KeyV',
			run: () => void pasteFromClipboard()
		}
	];

	function onKeyDown(event: KeyboardEvent) {
		if (!isActive) return;
		for (const s of shortcuts) {
			if (s.match(event)) {
				event.preventDefault();
				s.run();
				return;
			}
		}
	}

	function swapFocus() {
		if (session.isComposerFocused()) {
			handle?.focus();
			return;
		}
		if (!session.sidebarOpen) {
			session.setSidebarOpen(true);
		}
		// The sidebar may have just opened; wait one microtask for the composer
		// to render before focusing it.
		queueMicrotask(() => session.focusComposer());
	}

	function onContextMenu(event: MouseEvent) {
		event.preventDefault();
		menu = { x: event.clientX, y: event.clientY };
	}

	function dismissMenu() {
		menu = null;
	}

	function onPasteRequest(event: Event) {
		if (!isActive) return;
		const data = (event as CustomEvent<string>).detail;
		if (typeof data !== 'string' || !handle) return;
		// Drop comment-only and blank lines so they don't each become a
		// shell-history entry.
		const cleaned = stripCommandComments(data);
		if (!cleaned) return;
		// Same risk gate as Run: even though paste doesn't auto-execute, the
		// command is about to sit at the prompt one Enter away, so warn first.
		const risk = classifyShellRisk(cleaned);
		if (risk.matched) {
			riskyConfirm = { command: cleaned, reasons: risk.reasons, action: 'paste' };
			return;
		}
		void executePaste(cleaned);
	}

	/**
	 * Whether bracketed-paste guards are safe for this write.
	 *
	 * They are exactly when our own shell's line editor is what reads them —
	 * i.e. when the shell is sitting at its prompt with nothing in flight. A
	 * command that IS in flight owns the terminal's stdin, and it may be a
	 * remote shell (`ssh` to a busybox box), a REPL, or anything else that
	 * doesn't implement bracketed paste and will mangle the command rather
	 * than strip the guards. Errs toward keeping the guards when the state
	 * can't be read: the prompt is where nearly every paste happens, and it's
	 * where they're needed.
	 */
	async function bracketedPasteSafe(sessionId: number): Promise<boolean> {
		try {
			return (await callRpc<string | null>('shell_pending_command', { sessionId })) == null;
		} catch (e) {
			logDebug('shell', 'shell_pending_command failed', { error: errMessage(e) });
			return true;
		}
	}

	/** The command is in the terminal now, and on a phone the assistant covers it. */
	function showTerminal() {
		if (isNarrowScreen()) session.setSidebarOpen(false);
		handle?.focus();
	}

	// No trailing Enter — the paste doesn't auto-execute; the user presses
	// Enter themselves (the security model).
	async function executePaste(cleaned: string) {
		if (!handle) return;
		const sessionId = handle.sessionId;
		const bracketed = await bracketedPasteSafe(sessionId);
		try {
			await writeToPty(sessionId, toPtyPaste(cleaned, { bracketed }));
			showTerminal();
		} catch (e) {
			logDebug('shell', 'shell_write (paste) failed', { error: errMessage(e) });
		}
	}

	/**
	 * Run flow: paste the suggested command and press Enter so it executes in
	 * the live terminal.
	 *
	 * Risky patterns (sudo, rm -rf, dd of=, mkfs, curl|sh, writes under /etc, …)
	 * route through a confirm modal first so single-click execution can't
	 * trigger something destructive. Once confirmed (or for non-risky
	 * commands), executeRunCommand does the actual paste + Enter.
	 */
	function onRunRequest(event: Event) {
		if (!isActive) return;
		const data = (event as CustomEvent<string>).detail;
		if (typeof data !== 'string' || !handle) return;
		// Strip comment-only and blank lines so only real commands run (and
		// only they land in shell history).
		const cleaned = stripCommandComments(data).trim();
		if (!cleaned) return;
		const risk = classifyShellRisk(cleaned);
		if (risk.matched) {
			riskyConfirm = { command: cleaned, reasons: risk.reasons, action: 'run' };
			return;
		}
		void executeRunCommand(cleaned);
	}

	function confirmRisky() {
		const pending = riskyConfirm;
		riskyConfirm = null;
		if (!pending) return;
		if (pending.action === 'paste') void executePaste(pending.command);
		else void executeRunCommand(pending.command);
	}

	function cancelRisky() {
		riskyConfirm = null;
	}

	async function executeRunCommand(cleaned: string) {
		if (!handle) return;
		// Run just executes the suggested command in the terminal — we never
		// auto-send its output back to the assistant. The user stays in control
		// of what the model sees and can ask about the result from the composer.
		try {
			// Guards (when safe) + a trailing Enter: the shell inserts the
			// command(s) literally (no quote/highlight mangling) then runs.
			const sessionId = handle.sessionId;
			const bracketed = await bracketedPasteSafe(sessionId);
			await writeToPty(sessionId, toPtyPaste(cleaned, { execute: true, bracketed }));
			showTerminal();
		} catch (e) {
			logDebug('shell', 'shell_write (run) failed', { error: errMessage(e) });
		}
	}

	onMount(() => {
		window.addEventListener('click', dismissMenu);
		document.addEventListener('hsp-shell-paste', onPasteRequest);
		document.addEventListener('hsp-shell-run', onRunRequest);
		return () => {
			window.removeEventListener('click', dismissMenu);
			document.removeEventListener('hsp-shell-paste', onPasteRequest);
			document.removeEventListener('hsp-shell-run', onRunRequest);
			session.unbindSession();
		};
	});

	// Focus this pane's terminal when it becomes the active shell tab.
	$effect(() => {
		if (isActive) queueMicrotask(() => handle?.focus());
	});
</script>

<svelte:window onkeydown={onKeyDown} />

<div class="shell-pane" role="presentation">
	<div class="terminal-region">
		<div
			class="terminal-pane"
			oncontextmenu={onContextMenu}
			onmousedown={onTerminalMouseDown}
			onpastecapture={onTerminalPasteCapture}
			role="presentation"
		>
			<Terminal
				{attachSessionId}
				cwd={session.initialCwd}
				selection={session.initialSelection}
				onReady={onTerminalReady}
				onSelectionChange={(has) => (hasSelection = has)}
				isInputBlocked={() => session.terminalInputBlocked}
			/>
		</div>
	</div>
	{#if mayUseShellAgent()}
		<ChatSidebar {session} />
	{/if}
	{#if menu}
		<div class="context-menu" style="left: {menu.x}px; top: {menu.y}px" role="menu" tabindex="-1">
			<button onclick={copySelectionToClipboard} disabled={!hasSelection}>
				Copy<span class="kbd">Ctrl+Shift+C</span>
			</button>
			<button onclick={pasteFromClipboard}>
				Paste<span class="kbd">Ctrl+Shift+V</span>
			</button>
			<hr />
			<button onclick={() => handle?.restart()} disabled={!handle}> Restart shell </button>
		</div>
	{/if}
	{#if copyFeedback}
		<div class="toast">{copyFeedback}</div>
	{/if}
	<Modal open={riskyConfirm !== null} labelledBy="risky-confirm-title">
		{#if riskyConfirm}
			<h2 id="risky-confirm-title">
				⚠ {riskyConfirm.action === 'run' ? 'Run' : 'Paste'} risky command?
			</h2>
			<p>The assistant suggested a command that matches one or more risky patterns:</p>
			<ul class="risk-list">
				{#each riskyConfirm.reasons as r (r.label)}
					<li><strong>{r.label}</strong> — {r.description}</li>
				{/each}
			</ul>
			<pre class="risky-cmd">{riskyConfirm.command}</pre>
			<p class="hint">
				{#if riskyConfirm.action === 'run'}
					Clicking <strong>Run anyway</strong> will type this command at your shell prompt, press Enter,
					and send the output back to the assistant for analysis.
				{:else}
					Clicking <strong>Paste anyway</strong> will type this command at your shell prompt — it won't
					run until you press Enter yourself.
				{/if}
				<strong>Cancel</strong> leaves nothing typed.
			</p>
			<div class="actions-row">
				<ModalButton variant="subtle" onclick={cancelRisky}>
					{#snippet title()}Cancel{/snippet}
					{#snippet subtitle()}Don't type anything{/snippet}
				</ModalButton>
				<ModalButton variant="danger" onclick={confirmRisky}>
					{#snippet title()}{riskyConfirm?.action === 'run'
							? 'Run anyway'
							: 'Paste anyway'}{/snippet}
					{#snippet subtitle()}I've read the command and accept the risk{/snippet}
				</ModalButton>
			</div>
		{/if}
	</Modal>
</div>

<style>
	.shell-pane {
		display: flex;
		flex-direction: row;
		flex: 1 1 auto;
		min-height: 0;
		overflow: hidden;
		position: relative;
	}

	.terminal-region {
		display: flex;
		flex-direction: column;
		flex: 1 1 auto;
		min-width: 0;
		min-height: 0;
	}

	.terminal-pane {
		position: relative;
		flex: 1 1 auto;
		min-width: 0;
		min-height: 0;
	}

	.context-menu {
		position: fixed;
		background: var(--bg-primary);
		border: 1px solid var(--border);
		border-radius: 4px;
		box-shadow: 0 4px 12px rgba(0, 0, 0, 0.25);
		z-index: 10;
		min-width: 160px;
		padding: 4px 0;
	}

	.context-menu button {
		appearance: none;
		background: none;
		border: 0;
		color: var(--text-primary);
		padding: 6px 14px;
		font-size: 0.8rem;
		width: 100%;
		text-align: left;
		cursor: pointer;
		display: flex;
		justify-content: space-between;
		align-items: center;
		gap: 12px;
	}

	.context-menu button:hover:not(:disabled) {
		background: var(--bg-secondary);
	}

	.context-menu button:disabled {
		opacity: 0.5;
		cursor: not-allowed;
	}

	.context-menu .kbd {
		font-size: 0.7rem;
		color: var(--text-secondary);
		font-family: ui-monospace, Menlo, Monaco, 'Cascadia Mono', monospace;
	}

	.context-menu hr {
		margin: 4px 0;
		border: 0;
		border-top: 1px solid var(--border);
	}

	.toast {
		position: absolute;
		bottom: 18px;
		left: 50%;
		transform: translateX(-50%);
		padding: 6px 14px;
		background: var(--bg-primary);
		color: var(--text-primary);
		border: 1px solid var(--border);
		border-radius: 14px;
		font-size: 0.78rem;
		box-shadow: 0 2px 8px rgba(0, 0, 0, 0.25);
		z-index: 20;
		pointer-events: none;
	}

	.risk-list {
		margin: 0 0 12px 0;
		padding-left: 20px;
		font-size: 0.85rem;
		color: var(--text-primary);
	}

	.risk-list li {
		margin-bottom: 4px;
	}

	.risky-cmd {
		background: var(--code-bg);
		color: var(--error-text);
		padding: 10px 12px;
		border-radius: 6px;
		font-family: ui-monospace, Menlo, Monaco, 'Cascadia Mono', 'Courier New', monospace;
		font-size: 0.85rem;
		overflow-x: auto;
		margin: 0 0 12px 0;
		white-space: pre-wrap;
		word-break: break-all;
	}

	.hint {
		margin-bottom: 14px !important;
	}

	.actions-row {
		display: flex;
		flex-direction: column;
		gap: 8px;
	}
</style>
