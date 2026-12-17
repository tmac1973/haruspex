<script lang="ts" module>
	/** A slash command's note, drawn before the message at index `at`. */
	export interface TranscriptNote {
		text: string;
		at: number;
	}
</script>

<script lang="ts">
	/**
	 * A Code session's conversation: messages, the tool cards each answer
	 * came from, the running turn, and steering waiting to be delivered.
	 *
	 * The whole thread is saved, so a long session is rendered from its last
	 * `TURNS_PER_PAGE` turns, with "Show earlier" for the rest.
	 */
	import { mayUseShell } from '#lib/stores/sessionRole.svelte.ts';
	import ReportIssueButton from '#lib/components/ReportIssueButton.svelte';
	import { appLog, debugLog, worthReporting } from '#lib/reportLogs.ts';
	import { codePathFromClick, codePreviewFromClick } from '#lib/markdown.ts';
	import { onDestroy, untrack } from 'svelte';
	import { isWatchNotification, watchNotificationCommands } from '#lib/shell/backgroundWatch.ts';
	import { isSubtaskNotification } from '#lib/code/subtaskNotice.ts';
	import { isTaskNotice, taskNoticeTitle } from '#lib/tasks/noticeText.ts';
	import ChatMessage from '#lib/components/ChatMessage.svelte';
	import CheckpointBar from '#lib/components/CheckpointBar.svelte';
	import StopIndicator from '#lib/components/StopIndicator.svelte';
	import ThinkingIndicator from '#lib/components/ThinkingIndicator.svelte';
	import CodeSteps from '#lib/components/code/CodeSteps.svelte';
	import ForkDialog from '#lib/components/code/ForkDialog.svelte';
	import RewindDialog from '#lib/components/code/RewindDialog.svelte';
	import type { CodeForkMode } from '#lib/ipc/gen/CodeForkMode.ts';
	import { messageText } from '#lib/api.ts';
	import { TURNS_PER_PAGE, turnsBefore, windowStart } from '#lib/code/sessionList.ts';
	import type { CodeSessionView } from '#lib/code/sessionView.ts';
	import type { SteeringMessage } from '#lib/agent/turnTypes.ts';
	import { makeCodePathLinker, relativeToRoot } from '#lib/code/paths.ts';
	import { openFileFromClick } from '#lib/code/openEditor.ts';
	import { forkFromMessage } from '#lib/code/windows.ts';
	import { openRemoteFile } from '#lib/peers/remoteCodeSession.svelte.ts';
	import { showToast } from '#lib/stores/toasts.svelte.ts';
	import { errMessage } from '#lib/utils/error.ts';
	import { sessionHelpers } from '#lib/helpers/registry.ts';
	import { openPreview } from '#lib/preview/open.ts';
	import { trackFollow } from '#lib/utils/followBottom.ts';

	let { session, notes = [] }: { session: CodeSessionView; notes?: TranscriptNote[] } = $props();
	/** Shell links: not for a server's non-admin, who has no Shell tab. */
	const shellOk = $derived(session.capabilities.openInShell && mayUseShell());

	let turnsShown = $state(TURNS_PER_PAGE);
	const messages = $derived(session.messages);
	const start = $derived(windowStart(messages, turnsShown));
	const earlier = $derived(turnsBefore(messages, start));
	const shown = $derived(messages.slice(start).map((msg, k) => ({ msg, i: start + k })));

	// Throttled streaming, as the Shell sidebar does: re-rendering markdown
	// on every token is O(length) per chunk and stalls long answers.
	const STREAM_RENDER_MS = 150;

	/** `read()`, re-read at most every STREAM_RENDER_MS; empty at once. */
	function throttled(read: () => string): { readonly value: string } {
		let shown = $state('');
		let timer: ReturnType<typeof setTimeout> | null = null;
		$effect(() => {
			const current = read();
			untrack(() => {
				if (!current) {
					shown = '';
					if (timer !== null) clearTimeout(timer);
					timer = null;
				} else if (!shown) {
					shown = current;
				} else if (timer === null) {
					timer = setTimeout(() => {
						shown = read();
						timer = null;
					}, STREAM_RENDER_MS);
				}
			});
		});
		onDestroy(() => {
			if (timer !== null) clearTimeout(timer);
		});
		return {
			get value() {
				return shown;
			}
		};
	}

	const answerStream = throttled(() => session.streamingContent);
	// The tool round in flight: its reasoning and text while it is written.
	const roundStream = throttled(() => session.roundText ?? '');
	const streamText = $derived(answerStream.value);
	const roundText = $derived(roundStream.value);
	const pending = $derived(session.pendingToolCalls ?? []);

	const ticket = $derived(session.ticket);

	// The running turn's steps, split where steering went in, so a delivered
	// message stays put while later steps go on below it.
	const liveSegments = $derived.by(() => {
		const steps = session.searchSteps;
		const out: { steps: typeof steps; steers: SteeringMessage[] }[] = [];
		let from = 0;
		for (const { steer, at } of session.steeringDelivered) {
			const to = Math.min(at, steps.length);
			if (out.length > 0 && to === from) out[out.length - 1].steers.push(steer);
			else out.push({ steps: steps.slice(from, to), steers: [steer] });
			from = Math.max(from, to);
		}
		if (from < steps.length) out.push({ steps: steps.slice(from), steers: [] });
		return out;
	});

	// The slash commands' notes, and what other sessions changed in the folder.
	const allNotes = $derived([...notes, ...(session.fileNotes ?? [])]);
	const notesAt = (i: number) => allNotes.filter((n) => n.at === i);
	const trailingNotes = $derived(allNotes.filter((n) => n.at >= messages.length));

	// Keep the newest output in view, but only while the reader is at the
	// bottom: scrolling up to read stops the follow, and sending a message (or
	// scrolling back down) resumes it.
	let threadEl = $state<HTMLDivElement | null>(null);
	let tracker: ReturnType<typeof trackFollow> | null = null;
	let seenLength = 0;
	$effect(() => {
		if (!threadEl) return;
		const t = trackFollow(threadEl);
		tracker = t;
		return () => {
			t.destroy();
			if (tracker === t) tracker = null;
		};
	});
	$effect(() => {
		if (messages.length > seenLength && messages[messages.length - 1]?.role === 'user') {
			tracker?.resume();
		}
		seenLength = messages.length;
	});
	$effect(() => {
		void messages.length;
		void streamText;
		void roundText;
		void pending.length;
		void session.searchSteps.length;
		void session.steering.length;
		void session.steeringSent.length;
		void session.steeringDelivered.length;
		void allNotes.length;
		if (!threadEl || tracker?.following === false) return;
		queueMicrotask(() => {
			if (threadEl) threadEl.scrollTop = threadEl.scrollHeight;
		});
	});

	/** `path:line` in answers links to the editor, for files in the folder. */
	/** Another computer's files open read-only, through it. */
	const openRemote = $derived(
		session.readFile ? (rel: string) => openRemoteFile(session, rel) : undefined
	);
	const linkFiles = $derived(session.capabilities.openInEditor || !!session.readFile);
	/** Pages open in the preview window while the session offers Web preview. */
	const canPreview = $derived(
		session.capabilities.previewWindow &&
			!session.wslDistro &&
			sessionHelpers(session.helpers).some((h) => h.id === 'preview')
	);
	const codePaths = $derived(
		linkFiles ? makeCodePathLinker(session.root, { preview: canPreview }) : undefined
	);

	function preview(rel: string) {
		void openPreview(session.id, session.root, rel).catch((e: unknown) =>
			showToast(`Couldn't open the preview: ${errMessage(e)}`, { kind: 'error' })
		);
	}
	const onPreview = $derived(canPreview ? preview : undefined);

	/**
	 * Rendered markdown can't carry handlers, so its path links are buttons
	 * with `data-action="code-path"`, opened here.
	 */
	function onThreadClick(event: MouseEvent) {
		const page = codePreviewFromClick(event);
		if (page) {
			if (canPreview) preview(relativeToRoot(session.root, page) ?? page);
			return;
		}
		const target = codePathFromClick(event);
		if (!target) return;
		if (session.readFile)
			openRemoteFile(session, relativeToRoot(session.root, target.path) ?? target.path);
		else if (session.capabilities.openInEditor)
			openFileFromClick(session.root, target.path, session.wslDistro, target.line);
	}

	/** Forks once the turn is over: the saved thread is then the one shown. */
	const forkBlocked = $derived(
		session.busy
			? 'Wait for the turn to finish, then fork.'
			: session.folderMissing
				? `Folder not found: ${session.root}`
				: null
	);

	/** The message "Fork from here" was pressed on; the dialog asks where. */
	let forkAt = $state<number | null>(null);

	function fork(index: number) {
		forkAt = index;
		// The dialog offers a worktree only in a repository: look again.
		void session.refreshGit?.();
	}

	async function forkTo(mode: CodeForkMode) {
		const index = forkAt;
		if (index === null) return;
		try {
			await forkFromMessage(session, index, mode);
		} catch (e) {
			showToast(`Couldn't fork: ${errMessage(e)}`, { kind: 'error' });
		} finally {
			forkAt = null;
		}
	}

	/** The message "Rewind to here" was pressed on; the dialog says what it will do. */
	let rewindAt = $state<number | null>(null);
	/** A read-only session reads; Fork is how it goes another way. */
	const canRewind = $derived(!!session.rewind && !session.readOnly);

	function removePending(index: number) {
		session.removeSteering(index);
	}
</script>

<!-- svelte-ignore a11y_click_events_have_key_events -->
<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="thread" bind:this={threadEl} onclick={onThreadClick} data-testid="code-transcript">
	{#if messages.length === 0 && !session.busy}
		<div class="placeholder">
			Ask for a change in <code>{session.root}</code>. Hold <kbd>F2</kbd> to speak.
		</div>
	{/if}
	{#if earlier > 0}
		<button
			class="earlier"
			onclick={() => (turnsShown += TURNS_PER_PAGE)}
			title="Older turns are saved; they are left out here to keep the tab quick."
		>
			Show earlier ({earlier} more turn{earlier === 1 ? '' : 's'})
		</button>
	{/if}
	{#each shown as { msg, i } (i)}
		{#if session.compaction && i === session.compaction.at}
			<details class="bg-notice summary" data-testid="compaction">
				<summary title="The agent works from this summary and the turns below it.">
					Earlier turns summarised
				</summary>
				<pre>{session.compaction.summary}</pre>
			</details>
		{/if}
		{#each notesAt(i) as note, k (k)}
			<div class="note">{note.text}</div>
		{/each}
		{#if msg.role !== 'tool' && !msg.tool_calls}
			{#if msg.role === 'system'}
				<div class="note">{messageText(msg.content)}</div>
			{:else if msg.role === 'user' && isWatchNotification(messageText(msg.content))}
				{@const commands = watchNotificationCommands(messageText(msg.content))}
				<details class="bg-notice">
					<summary>
						Background command finished{commands.length === 1
							? `: ${commands[0]}`
							: ` (${commands.length})`}
					</summary>
					<pre>{messageText(msg.content)}</pre>
				</details>
			{:else if msg.role === 'user' && isSubtaskNotification(messageText(msg.content))}
				<details class="bg-notice">
					<summary>Subtask finished</summary>
					<pre>{messageText(msg.content)}</pre>
				</details>
			{:else if msg.role === 'user' && isTaskNotice(messageText(msg.content))}
				<details class="bg-notice" data-testid="task-notice">
					<summary title="Haruspex sent this when the task ended.">
						{taskNoticeTitle(messageText(msg.content))}
					</summary>
					<pre>{messageText(msg.content)}</pre>
				</details>
			{:else if msg.role === 'user'}
				<ChatMessage
					message={msg}
					onFork={() => fork(i)}
					onRewind={canRewind ? () => (rewindAt = i) : undefined}
					{forkBlocked}
				/>
			{:else}
				{#if session.messageSteps[i]?.length}
					<CodeSteps
						steps={session.messageSteps[i]}
						root={session.root}
						wslDistro={session.wslDistro}
						{linkFiles}
						openFile={openRemote}
						openInShell={shellOk}
						{onPreview}
						onStopSubtask={session.stopSubtask}
					/>
				{/if}
				<ChatMessage
					message={msg}
					{codePaths}
					tokensPerSecond={session.messageStats[i]?.tokensPerSecond}
					elapsedMs={session.messageStats[i]?.elapsedMs}
					onFork={() => fork(i)}
					onRewind={canRewind ? () => (rewindAt = i) : undefined}
					{forkBlocked}
				/>
				{#if session.messageStops[i]}
					<StopIndicator
						reason={session.messageStops[i]}
						limitSetting="Settings → Code → Max steps per task"
						disabled={session.busy}
						onContinue={session.continueTurn}
					/>
				{/if}
			{/if}
		{:else if session.messageSteps[i]?.length}
			<!-- A turn stopped before it answered keeps its steps on its last call. -->
			<CodeSteps
				steps={session.messageSteps[i]}
				root={session.root}
				wslDistro={session.wslDistro}
				{linkFiles}
				openFile={openRemote}
				openInShell={shellOk}
				{onPreview}
				onStopSubtask={session.stopSubtask}
			/>
		{/if}
	{/each}
	{#each trailingNotes as note, k (k)}
		<div class="note">{note.text}</div>
	{/each}
	{#snippet steerBody(steer: SteeringMessage)}
		<span class="text">
			{#if steer.text}{steer.text}{/if}
			{#if steer.images?.length}
				<span class="thumbs">
					{#each steer.images as url, i (i)}<img src={url} alt="attachment" />{/each}
				</span>
			{/if}
		</span>
	{/snippet}
	{#each liveSegments as segment, k (k)}
		{#if segment.steps.length > 0}
			<CodeSteps
				steps={segment.steps}
				root={session.root}
				wslDistro={session.wslDistro}
				{linkFiles}
				openFile={openRemote}
				openInShell={shellOk}
				{onPreview}
				onStopSubtask={session.stopSubtask}
			/>
		{/if}
		{#each segment.steers as steer, j (j)}
			<div class="steer delivered" title="The agent has read this.">
				<span class="tag">Delivered</span>
				{@render steerBody(steer)}
			</div>
		{/each}
	{/each}
	{#if streamText}
		<ChatMessage message={{ role: 'assistant', content: streamText }} isStreaming {codePaths} />
	{/if}
	{#if roundText}
		<!-- Only alongside the answer after steering: the answer clears it. -->
		<ChatMessage message={{ role: 'assistant', content: roundText }} isStreaming />
	{:else if session.compacting}
		<div class="hint">Summarising earlier turns…</div>
	{:else if !streamText && session.status === 'running' && pending.length === 0}
		<ThinkingIndicator />
	{/if}
	{#if pending.length > 0}
		<CodeSteps steps={[]} {pending} />
	{/if}
	{#each session.steering as steer, k (k)}
		<div class="steer pending" title="Given to the agent at its next step.">
			<span class="tag">Queued</span>
			{@render steerBody(steer)}
			<button
				class="drop"
				onclick={() => removePending(k)}
				title="Don't send this"
				aria-label="Remove queued message"
			>
				×
			</button>
		</div>
	{/each}
	{#each session.steeringSent as steer, k (k)}
		<div class="steer pending" title="Given to the agent at its next step.">
			<span class="tag">Queued</span>
			{@render steerBody(steer)}
		</div>
	{/each}
	{#if session.pauseCheckpoint}
		<CheckpointBar
			event={session.pauseCheckpoint}
			onContinue={() => session.resolveCheckpoint({ action: 'continue' })}
			onUnlimited={() => session.resolveCheckpoint({ action: 'unlimited' })}
			onWrapUp={() => session.resolveCheckpoint({ action: 'wrap_up' })}
		/>
	{/if}
	{#if session.status === 'queued'}
		<div class="hint">Waiting for another turn to finish…</div>
	{/if}
	{#if session.status === 'waiting-shell' && session.shellWait}
		<div class="shell-wait" data-testid="shell-wait">
			<span>Waiting for you in {session.shellWait.shellName} — press Enter there.</span>
			{#if shellOk && session.goToShell}
				<button
					class="link"
					onclick={session.goToShell}
					title="Show {session.shellWait.shellName} in the Shell tab"
				>
					Go to shell
				</button>
			{/if}
			<button
				class="link"
				onclick={session.cancelShellWait}
				title="Stop waiting. The agent carries on without the result; the shell tab stays open."
			>
				Cancel
			</button>
		</div>
	{/if}
	{#if ticket && ticket.state === 'waiting' && session.status !== 'queued'}
		<div class="hint">Waiting for the model…</div>
	{/if}
	{#if session.contextNotice}
		<div class="hint">ⓘ {session.contextNotice}</div>
	{/if}
	{#if session.lastError}
		<div class="error">
			{session.lastError}
			{#if worthReporting(session.lastError)}
				<ReportIssueButton
					inline
					where="Code tab"
					error={session.lastError}
					log={debugLog('code', 'agent', 'api')}
					logTitle="Recent debug log (Code, agent and API lines)"
				/>
			{/if}
		</div>
	{/if}
	{#if session.saveError}
		<div class="error" title={session.saveError}>
			This session couldn't be saved. It will try again after the next message.
			<ReportIssueButton
				inline
				where="Saving a Code session"
				error={session.saveError}
				log={appLog}
				logTitle="App log"
			/>
		</div>
	{/if}
</div>

<RewindDialog {session} index={rewindAt} onclose={() => (rewindAt = null)} />

<ForkDialog
	open={forkAt !== null}
	git={session.git ?? null}
	onfork={forkTo}
	oncancel={() => (forkAt = null)}
/>

<style>
	.bg-notice {
		margin: 8px 0;
		padding: 6px 10px;
		border: 1px solid var(--border);
		border-radius: 8px;
		font-size: 0.82rem;
		color: var(--text-secondary);
	}

	.bg-notice summary {
		cursor: pointer;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.bg-notice pre {
		margin: 6px 0 0;
		white-space: pre-wrap;
		font-size: 0.78rem;
	}

	.thread {
		/* A zero basis: with `auto`, every keystroke in the input box below lays out
		   the whole thread again to measure it, and a long one makes typing lag. */
		flex: 1 1 0;
		min-height: 0;
		overflow-y: auto;
		padding: 10px 16px 16px;
	}

	.placeholder {
		color: var(--text-secondary);
		font-size: 0.88rem;
		padding: 24px 8px;
		text-align: center;
		line-height: 1.5;
	}

	.placeholder code {
		font-size: 0.82rem;
		word-break: break-all;
	}

	.earlier {
		display: block;
		margin: 0 auto 10px;
		appearance: none;
		background: none;
		border: 1px solid var(--border);
		border-radius: 999px;
		padding: 3px 12px;
		font-size: 0.75rem;
		color: var(--text-secondary);
		cursor: pointer;
	}

	.earlier:hover {
		color: var(--text-primary);
		border-color: var(--accent);
	}

	.note {
		margin: 8px 0;
		padding: 6px 10px;
		border-left: 2px solid var(--border);
		font-size: 0.78rem;
		line-height: 1.45;
		color: var(--text-secondary);
		font-style: italic;
		white-space: pre-wrap;
	}

	.steer {
		display: flex;
		align-items: flex-start;
		gap: 8px;
		margin: 6px 0 6px auto;
		max-width: 80%;
		width: fit-content;
		padding: 6px 10px;
		border-radius: 10px;
		background: var(--user-bubble);
		font-size: 0.85rem;
		white-space: pre-wrap;
	}

	.steer.pending {
		border: 1px dashed var(--border-strong);
		opacity: 0.85;
	}

	.steer.delivered {
		border: 1px solid var(--accent-soft);
	}

	.thumbs {
		display: flex;
		flex-wrap: wrap;
		gap: 4px;
	}

	.text:has(.thumbs) {
		display: flex;
		flex-direction: column;
		gap: 4px;
	}

	.thumbs img {
		width: 40px;
		height: 40px;
		object-fit: cover;
		border-radius: 4px;
		border: 1px solid var(--border);
	}

	.tag {
		flex-shrink: 0;
		font-size: 0.65rem;
		font-weight: 600;
		letter-spacing: 0.04em;
		text-transform: uppercase;
		color: var(--text-secondary);
		padding-top: 2px;
	}

	.delivered .tag {
		color: var(--accent);
	}

	.drop {
		appearance: none;
		background: none;
		border: 0;
		color: var(--text-secondary);
		cursor: pointer;
		font-size: 0.95rem;
		line-height: 1;
		padding: 0 2px;
	}

	.drop:hover {
		color: var(--text-primary);
	}

	.hint {
		font-size: 0.78rem;
		color: var(--text-secondary);
		font-style: italic;
		padding: 6px 4px;
	}

	.shell-wait {
		display: flex;
		flex-wrap: wrap;
		align-items: baseline;
		gap: 4px 12px;
		margin: 6px 0;
		padding: 6px 10px;
		border: 1px dashed var(--accent);
		border-radius: 8px;
		font-size: 0.82rem;
		color: var(--text-primary);
	}

	.link {
		appearance: none;
		background: none;
		border: 0;
		padding: 0;
		font: inherit;
		color: var(--accent);
		cursor: pointer;
	}

	.link:hover {
		text-decoration: underline;
	}

	.thread :global(.code-path) {
		appearance: none;
		background: none;
		border: 0;
		padding: 0;
		font: inherit;
		color: var(--accent);
		cursor: pointer;
		text-decoration: underline dotted;
		text-underline-offset: 2px;
	}

	.thread :global(.code-path:hover) {
		text-decoration-style: solid;
	}

	.thread :global(.code-preview) {
		appearance: none;
		background: none;
		border: 1px solid var(--accent);
		border-radius: 4px;
		padding: 0 5px;
		font: inherit;
		font-size: 0.8em;
		color: var(--accent);
		cursor: pointer;
	}

	.thread :global(.code-preview:hover) {
		background: var(--bg-secondary);
	}

	.error {
		font-size: 0.8rem;
		color: var(--error-text);
		padding: 8px;
		border: 1px solid var(--error-text);
		border-radius: 6px;
		margin-top: 8px;
	}
</style>
