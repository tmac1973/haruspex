<script lang="ts">
	import { rpc } from '#lib/ipc/rpc.ts';
	import ChatMessage from '#lib/components/ChatMessage.svelte';
	import { mayUseShell } from '#lib/stores/sessionRole.svelte.ts';
	import ConversationSidebar from '#lib/components/ConversationSidebar.svelte';
	import ThinkingIndicator from '#lib/components/ThinkingIndicator.svelte';
	import SearchStepComponent from '#lib/components/SearchStep.svelte';
	import SourceChip from '#lib/components/SourceChip.svelte';
	import MicButton from '#lib/components/MicButton.svelte';
	import type { DictationTarget } from '#lib/audio/voiceCapture.svelte.ts';
	import { openChatTarget } from '#lib/audio/conversation/chatTarget.ts';
	import WorkingDirButton from '#lib/components/WorkingDirButton.svelte';
	import ScreenCaptureButton from '#lib/components/ScreenCaptureButton.svelte';
	import CheckpointBar from '#lib/components/CheckpointBar.svelte';
	import StopIndicator from '#lib/components/StopIndicator.svelte';
	import { imageDropTarget } from '#lib/utils/imageDrop.ts';
	import { hasStreamingAnswer } from '#lib/agent/thinkStream.ts';
	import { messageText, type ChatMessage as Message } from '#lib/api.ts';
	import { isSummaryMessage, summaryText } from '#lib/agent/summaryMessage.ts';
	import { isTaskNotice, taskNoticeTitle } from '#lib/tasks/noticeText.ts';
	import { localChatSource } from '#lib/stores/chat.svelte.ts';
	import type { ChatSource } from '#lib/chat/source.ts';
	import { peerColor } from '#lib/peers/color.ts';
	import type { SteeringMessage } from '#lib/agent/turnTypes.ts';
	import SlashMenu from '#lib/components/SlashMenu.svelte';
	import { runSlash, type SlashHost } from '#lib/slash/slash.ts';
	import { InputHistory, recallInto, sentHistory } from '#lib/inputHistory.ts';
	import { typedText } from '#lib/skills/content.ts';
	import { getServerState, startServer, stopServer } from '#lib/stores/llamaServer.svelte.ts';
	import { showToast } from '#lib/stores/toasts.svelte.ts';
	import { openLogViewer } from '#lib/stores/logViewer.svelte.ts';
	import { errMessage } from '#lib/utils/error.ts';
	import {
		getActiveLocalModelFilename,
		getLiveSettings,
		getSettings,
		hasBraveApiKey,
		setActiveLocalModel
	} from '#lib/stores/settings.ts';
	import { getDebugLogsForTurn } from '#lib/debugLog.ts';
	import { redactForReport } from '#lib/reportRedact.ts';
	import ReportIssueButton from '#lib/components/ReportIssueButton.svelte';
	import AudioChip from '#lib/components/AudioChip.svelte';
	import { serverLog, worthReporting } from '#lib/reportLogs.ts';
	import { createCopyAction } from '#lib/utils/clipboard.svelte.ts';
	import { createPendingImages } from '#lib/utils/pendingImages.svelte.ts';
	import { createPendingAudio, type PendingAudioList } from '#lib/utils/pendingAudio.svelte.ts';
	import { createStreamThrottle } from '#lib/utils/streamThrottle.svelte.ts';
	import {
		splitAttachedAudio,
		withAttachedAudio,
		type AttachedAudio
	} from '#lib/audio/attached.ts';
	import { openShellFromChat } from '#lib/shell/fromChat.ts';
	import { conversationHtml, conversationMarkdown } from '#lib/share/conversation.ts';
	import { canEmail, emailMarkdown } from '#lib/share/email.ts';
	import { prepareChatMail } from '#lib/share/mailParts.ts';
	import { printHtml } from '#lib/share/print.ts';
	import { onMount, tick, untrack } from 'svelte';

	/** The conversation shown: this computer's, unless another's is passed. */
	let { source = localChatSource }: { source?: ChatSource } = $props();
	const can = $derived(source.capabilities);

	let inputText = $state('');
	/**
	 * The message Edit put back in the box: sending cuts the conversation
	 * there first. What the box held before comes back on Cancel.
	 */
	let editing = $state<{
		index: number;
		before: { text: string; images: string[]; audio: AttachedAudio[] };
	} | null>(null);
	let messagesContainer: HTMLDivElement | undefined = $state();
	let autoScroll = $state(true);
	let showScrollButton = $state(false);
	// Images the user has attached (drag-drop / paste) for the next message.
	const pendingImages = createPendingImages();
	// Audio for the next message, already in the audio cache. A message names it
	// by its place in one computer's cache, so each computer has its own list:
	// what was attached here doesn't follow the user into another's chat.
	const audioLists: Record<string, PendingAudioList> = {};
	const pendingAudio = $derived(audioListFor(source.peer?.id ?? 'here'));
	function audioListFor(computer: string): PendingAudioList {
		return (audioLists[computer] ??= createPendingAudio(() => ({
			conversationId: activeConversation?.id
		})));
	}

	function attachAudio(paths: string[]) {
		if (source.peer) {
			showToast(`Audio can't be sent to ${source.peer.name}.`, { kind: 'error' });
			return;
		}
		void pendingAudio.addPaths(paths);
	}
	let dragOver = $state(false);

	let slashMenu = $state<SlashMenu>();

	/** Chat has no project, so only Settings' skills run here. */
	const slashHost: SlashHost = {
		projectRoot: async () => null,
		newConversation: () => source.createConversation(),
		addNote: (text) => source.addLocalNote(text)
	};

	/** Why an edit or a retry was refused: the chat is busy, or showed an old version. */
	const NOT_CUT = 'Check the latest messages, then try again.';

	/** Single send path for the button, Enter, and voice — folds in any
	 *  attached images and clears the composer. While this conversation's
	 *  turn runs, the store queues the message as steering for its next step. */
	async function doSend(text: string) {
		const images = pendingImages.urls;
		// Held here: the user can open another computer's chat while this waits.
		const audioList = pendingAudio;
		const audio = audioList.audio;
		if (!text.trim() && images.length === 0 && audio.length === 0) return;
		let slash;
		try {
			// Another computer runs a `/name` itself, as typed.
			slash = source.peer ? ({ kind: 'send' } as const) : await runSlash(text, slashHost);
		} catch (e) {
			showToast(`Couldn't run that skill: ${errMessage(e)}`, { kind: 'error' });
			return;
		}
		history.reset();
		if (slash.kind === 'handled') {
			inputText = '';
			return;
		}
		if (editing) {
			if (!(await source.rewind(editing.index))) {
				showToast(`Couldn't edit that message. ${NOT_CUT}`, { kind: 'error' });
				return;
			}
			editing = null;
		}
		// Clear optimistically so the composer empties the moment the send is
		// accepted. When the store rejects the send without consuming it (the
		// backend is down — it resolves `false` synchronously, before running
		// the turn), the restore below puts the text back untouched.
		inputText = '';
		pendingImages.clear();
		audioList.clear();
		autoScroll = true;
		const accepted = await source.sendMessage(withAttachedAudio(text, audio), images, slash.skill);
		if (!accepted) {
			inputText = text;
			pendingImages.set(images);
			audioList.set(audio);
		}
	}

	const copyDebugLog = createCopyAction();

	function copyDebugLogForError() {
		if (errorTurnId == null) return;
		void copyDebugLog.copy(async () => {
			const lines = getDebugLogsForTurn(errorTurnId!);
			if (lines.length === 0) throw new Error('no debug logs for this turn');
			return (await redactForReport(lines)).join('\n');
		});
	}

	const activeConversation = $derived(source.conversation);
	// The control only exists while memory does — no point offering to exclude
	// a chat from something that is switched off globally.
	const memoryEnabledGlobally = $derived(getSettings().memoryEnabled);
	const chatRemembered = $derived(source.remembered);
	const chatIsRemote = $derived(source.isRemote);

	async function toggleIncognito() {
		const id = activeConversation?.id;
		if (!id) return;
		await source.setMemoryEnabled(id, !chatRemembered);
	}
	const isGenerating = $derived(source.isGenerating);
	const isWaitingForSlot = $derived(source.isWaitingForSlot);
	const isCompacting = $derived(source.isCompacting);
	const contextNotice = $derived(source.contextNotice);
	const streamingContent = $derived(source.streamingContent);
	const errorMessage = $derived(source.errorMessage);
	const errorTurnId = $derived(source.errorTurnId);
	const searchSteps = $derived(source.searchSteps);
	const sourceUrls = $derived(source.sourceUrls);
	const lastTurnFailed = $derived(source.lastTurnFailed);
	const queuedForStartup = $derived(source.queuedForStartup);
	const run = $derived(source.activeRun);
	/** Messages sent while the turn runs: the ones its steps have taken, then the waiting ones. */
	const steering = $derived<{ steer: SteeringMessage; delivered: boolean }[]>([
		...run.steeringDelivered.map((steer) => ({ steer, delivered: true })),
		...run.steering.map((steer) => ({ steer, delivered: false }))
	]);

	// A chat started from Home (Ask about this) opens with its text in the
	// box, unsent and focused.
	$effect(() => {
		const id = activeConversation?.id;
		if (!source.hasDraft(id)) return;
		untrack(() => {
			const text = source.takeDraft(id!);
			if (text === null) return;
			inputText = text;
			void tick().then(() => inputEl?.focus());
		});
	});

	// Steering the turn ended without delivering comes back into the box,
	// ahead of anything typed since.
	$effect(() => {
		if (run.returnedText.length === 0 && run.returnedImages.length === 0) return;
		untrack(() => {
			const back = run.takeReturned();
			inputText = [...back.text, inputText].filter((t) => t.trim()).join('\n\n');
			if (back.images.length) pendingImages.prepend(back.images);
		});
	});
	const serverState = $derived(getServerState());

	// Chat is usable whenever a backend is ready to take requests. That
	// means either the local sidecar reached the 'ready' state or the
	// user is in remote-inference mode (which assumes the remote server
	// is up — we don't health-check on every keystroke).
	// Another computer's chat runs on its model, not this one's.
	const serverReady = $derived(
		!can.localServer || serverState.status === 'ready' || serverState.status === 'remote'
	);
	const exhaustiveResearch = $derived(source.exhaustiveResearch);

	// Slow-mode notice fires when deep research is on, the user is using
	// auto-rotation across free public engines, and they don't have a Brave
	// API key configured. In that combination the search proxy paces itself
	// to avoid bot-detection trips, which makes deep research noticeably
	// slower — the user should know why.
	const searchProviderSlowMode = $derived(
		exhaustiveResearch && getSettings().searchProvider === 'auto' && !hasBraveApiKey()
	);

	$effect(() => {
		// Auto-scroll when streaming content changes
		if (streamingContent && autoScroll) {
			scrollToBottom();
		}
	});

	$effect(() => {
		// Auto-scroll when new messages appear
		if (activeConversation?.messages.length) {
			if (autoScroll) {
				void tick().then(scrollToBottom);
			}
		}
	});

	function scrollToBottom() {
		if (messagesContainer) {
			messagesContainer.scrollTop = messagesContainer.scrollHeight;
		}
	}

	function handleScroll() {
		if (!messagesContainer) return;
		const { scrollTop, scrollHeight, clientHeight } = messagesContainer;
		const atBottom = scrollHeight - scrollTop - clientHeight < 50;
		autoScroll = atBottom;
		showScrollButton = !atBottom && isGenerating;
	}

	function handleScrollToBottom() {
		autoScroll = true;
		scrollToBottom();
	}

	async function handleSend() {
		await doSend(inputText);
	}

	/** Constant listening dictates here; a running turn queues the send as steering. */
	const dictation: DictationTarget = {
		getText: () => inputText,
		setText: (t) => {
			inputText = t;
		},
		send: async () => {
			await doSend(inputText);
			return true;
		}
	};

	let inputEl = $state<HTMLTextAreaElement>();

	/** Up and Down through what was sent in this conversation (see inputHistory.ts). */
	const history = new InputHistory(() =>
		sentHistory(
			(activeConversation?.messages ?? [])
				.filter((m) => m.role === 'user' && !isTaskNotice(messageText(m.content)))
				.map((m) => typedText(messageText(m.content)))
		)
	);
	$effect(() => {
		void activeConversation?.id;
		history.reset();
	});

	const activeId = $derived(activeConversation?.id);
	$effect(() => {
		void activeId;
		untrack(() => (editing = null));
	});

	function imagesOf(msg: Message): string[] {
		if (typeof msg.content === 'string') return [];
		return msg.content.flatMap((p) => (p.type === 'image_url' ? [p.image_url.url] : []));
	}

	/** Edit: the message goes back in the box; sending it cuts the chat there. */
	function startEdit(index: number) {
		const msg = activeConversation?.messages[index];
		if (!msg) return;
		const before = editing?.before ?? {
			text: inputText,
			images: pendingImages.urls,
			audio: pendingAudio.audio
		};
		const { text, audio } = splitAttachedAudio(typedText(messageText(msg.content)));
		editing = { index, before };
		inputText = text;
		pendingImages.set(imagesOf(msg));
		pendingAudio.set(audio);
		void tick().then(() => inputEl?.focus());
	}

	function cancelEdit() {
		if (!editing) return;
		const { text, images, audio } = editing.before;
		editing = null;
		inputText = text;
		pendingImages.set(images);
		pendingAudio.set(audio);
	}

	/** Retry: cut the last answer and run its turn again. */
	async function retryAnswer(index: number) {
		if (await source.rewind(index)) await source.retryLastTurn();
		else showToast(`Couldn't retry that answer. ${NOT_CUT}`, { kind: 'error' });
	}

	const turnBusy = $derived(isGenerating || isCompacting || queuedForStartup);

	function handleKeydown(e: KeyboardEvent) {
		if (slashMenu?.handleKey(e)) return;
		if (
			recallInto(history, e, inputEl, (text) => {
				inputText = text;
				slashMenu?.dismiss(text);
			})
		)
			return;
		if (e.key === 'Enter' && !e.shiftKey) {
			e.preventDefault();
			void handleSend();
		}
		if (e.key === 'Escape' && (isGenerating || queuedForStartup)) {
			source.cancelGeneration();
		} else if (e.key === 'Escape' && editing) {
			cancelEdit();
		}
	}

	function handleGlobalKeydown(e: KeyboardEvent) {
		if ((e.ctrlKey || e.metaKey) && e.key === 'n') {
			e.preventDefault();
			source.createConversation();
		}
	}

	onMount(() => {
		window.addEventListener('keydown', handleGlobalKeydown);
		return () => window.removeEventListener('keydown', handleGlobalKeydown);
	});

	// Latched at the throttle cadence: once the buffer holds visible answer
	// text it never un-holds it within a turn, so after the latch flips the
	// O(n) hasStreamingAnswer regex scan stops running entirely (it used to
	// re-run against the raw buffer on every token).
	let streamingAnswerStarted = $state(false);
	function latchStreamingAnswer(buf: string): void {
		if (!streamingAnswerStarted && hasStreamingAnswer(buf)) {
			streamingAnswerStarted = true;
		}
	}

	const streamThrottle = createStreamThrottle(() => streamingContent, {
		onFlush: latchStreamingAnswer,
		onReset: () => {
			streamingAnswerStarted = false;
		}
	});
	const throttledStreamingContent = $derived(streamThrottle.value);

	const renderedStreamingContent = $derived(source.renderStreamingHtml(throttledStreamingContent));

	// Single-source diversity warning: when the just-completed assistant
	// message has several inline [N] citations but they all collapse to
	// the same URL, the model likely tagged every claim with the same
	// "[source]" marker regardless of where the claim actually came from.
	// The banner tells the reader to be skeptical about specifics without
	// second-guessing the whole answer.
	const lastAssistantContent = $derived.by(() => {
		const msgs = activeConversation?.messages;
		if (!msgs) return '';
		for (let i = msgs.length - 1; i >= 0; i--) {
			if (msgs[i].role === 'assistant') return messageText(msgs[i].content);
		}
		return '';
	});
	const inlineCitationCount = $derived(
		(lastAssistantContent.match(/\[\\\[\d+\\\]\]/g) || []).length
	);
	const showDiversityWarning = $derived(
		!isGenerating && sourceUrls.length === 1 && inlineCitationCount >= 3
	);

	// CPU-fallback banner state. Hidden in remote mode (the message
	// "running on CPU" doesn't apply when chat is going to a remote
	// server) and once the user explicitly dismisses the current notice.
	//
	// Dismissal is keyed on the *reason* string so that:
	//   - Re-running the exact same failing start (same VRAM error)
	//     stays dismissed — the user already saw it and chose to keep
	//     working on CPU.
	//   - A different GPU error in the same session re-shows the banner
	//     since it carries new information.
	//   - A successful restart clears `cpuFallback` entirely; the effect
	//     below resets `dismissedReason` so any subsequent fallback in
	//     the session shows the banner again from scratch.
	let dismissedReason = $state<string | null>(null);
	$effect(() => {
		if (!serverState.cpuFallback) {
			dismissedReason = null;
		}
	});
	const showCpuFallbackBanner = $derived(
		can.localServer &&
			serverState.status !== 'remote' &&
			!!serverState.cpuFallback &&
			serverState.cpuFallback.reason !== dismissedReason
	);
	let restartingOnGpu = $state(false);

	function dismissCpuFallback() {
		dismissedReason = serverState.cpuFallback?.reason ?? null;
	}

	async function restartOnGpu() {
		if (restartingOnGpu || isGenerating) return;
		restartingOnGpu = true;
		try {
			const modelPath = await rpc.get_active_model_path({
				preferredFilename: getActiveLocalModelFilename() || null
			});
			if (!modelPath) {
				console.warn('No active model — cannot restart on GPU');
				showToast('No local model to restart. Choose one in Settings → Inference.', {
					kind: 'error'
				});
				return;
			}
			setActiveLocalModel(modelPath);
			await stopServer();
			await startServer(modelPath, getSettings().contextSize);
		} catch (e) {
			console.error('Restart on GPU failed:', e);
			showToast(`GPU restart failed: ${errMessage(e)}`, {
				kind: 'error',
				actionLabel: 'View logs',
				onAction: openLogViewer,
				report: { where: 'Restart on GPU', log: serverLog, logTitle: 'llama-server log' }
			});
		} finally {
			restartingOnGpu = false;
		}
	}

	// Hand this conversation to a fresh shell tab. The chat answer's ```bash
	// cards are inert here (their Paste/Run buttons only reach a terminal on
	// the Shell tab), so "recommends a command" is a dead end without this.
	function handleOpenInShell() {
		const conv = activeConversation;
		if (!conv) return;
		openShellFromChat({ title: conv.title, messages: conv.messages });
	}

	const hasTurns = $derived(
		!!activeConversation?.messages.some((m) => m.role === 'user' || m.role === 'assistant')
	);
	const emailOffered = $derived(canEmail(getLiveSettings()));

	function printConversation() {
		const conv = activeConversation;
		if (conv) void printHtml(conv.title, conversationHtml(conv.title, conv.messages));
	}

	function emailConversation() {
		const conv = activeConversation;
		if (conv)
			void emailMarkdown(conv.title, () => prepareChatMail(conversationMarkdown(conv.messages)));
	}
</script>

<div class="chat-layout">
	<ConversationSidebar />

	<div class="chat-main">
		{#if source.peer}
			<div class="runs-on" data-testid="runs-on-badge">
				<span
					style="border-color: {peerColor(source.peer.id)}"
					title="Its turns, model and memory are on {source.peer
						.name}. Settings → Remote control → Other computers."
				>
					Runs on {source.peer.name}
				</span>
			</div>
		{/if}
		{#if showCpuFallbackBanner}
			<div class="cpu-fallback-banner" role="alert">
				<div class="cpu-fallback-text">
					<strong>Running on CPU</strong> — the GPU couldn't load the model, so output will be much
					slower than usual. Free some VRAM (close other GPU apps) and retry.
					<details class="cpu-fallback-details">
						<summary>Show error</summary>
						<code>{serverState.cpuFallback?.reason}</code>
					</details>
				</div>
				<div class="cpu-fallback-actions">
					<button
						class="cpu-fallback-retry"
						onclick={restartOnGpu}
						disabled={restartingOnGpu || isGenerating}
					>
						{restartingOnGpu ? 'Restarting…' : 'Restart on GPU'}
					</button>
					<ReportIssueButton
						where="Loading the model on the GPU"
						error={serverState.cpuFallback?.reason ?? "The GPU couldn't load the model."}
						log={serverLog}
						logTitle="llama-server log"
					/>
					<button
						class="cpu-fallback-dismiss"
						onclick={dismissCpuFallback}
						title="Hide this notice for the rest of the session"
					>
						Dismiss
					</button>
				</div>
			</div>
		{/if}
		<div class="messages" bind:this={messagesContainer} onscroll={handleScroll}>
			{#if activeConversation && activeConversation.messages.length > 0}
				{#each activeConversation.messages as msg, i (i)}
					{#if isSummaryMessage(msg)}
						<!-- A compaction's summary: the model works from it and what follows. -->
						<details class="summary-divider" data-testid="chat-summary">
							<summary title="The model works from this summary and the messages below it.">
								Earlier messages summarised
							</summary>
							<pre>{summaryText(msg)}</pre>
						</details>
					{:else if msg.role === 'user' && isTaskNotice(messageText(msg.content))}
						<!-- Sent by Haruspex when a background task ended, not typed. -->
						<details class="summary-divider" data-testid="task-notice">
							<summary title="Haruspex sent this when the task ended.">
								{taskNoticeTitle(messageText(msg.content))}
							</summary>
							<pre>{messageText(msg.content)}</pre>
						</details>
					{:else if msg.role !== 'system'}
						{#if msg.role === 'assistant' && activeConversation.messageSteps[i]?.length}
							<SearchStepComponent steps={activeConversation.messageSteps[i]} />
						{/if}
						<ChatMessage
							message={msg}
							tokensPerSecond={activeConversation.messageStats?.[i]?.tokensPerSecond}
							elapsedMs={activeConversation.messageStats?.[i]?.elapsedMs}
							steps={activeConversation.messageSteps[i]}
							shareTitle={activeConversation.title}
							onEdit={msg.role === 'user' && !turnBusy ? () => startEdit(i) : undefined}
							onRetry={msg.role === 'assistant' &&
							!turnBusy &&
							i === activeConversation.messages.length - 1 &&
							activeConversation.messages[i - 1]?.role === 'user'
								? () => void retryAnswer(i)
								: undefined}
						/>
						{#if msg.role === 'user' && activeConversation.messageSteps[i]?.length}
							<!-- A turn that failed or was stopped before it answered. -->
							<SearchStepComponent steps={activeConversation.messageSteps[i]} />
						{/if}
						{#if activeConversation.messageStops?.[i]}
							<StopIndicator
								reason={activeConversation.messageStops[i]}
								disabled={isGenerating || isCompacting}
								onContinue={() => source.continueTurn()}
							/>
						{/if}
					{/if}
				{/each}

				{#if searchSteps.length > 0}
					<SearchStepComponent steps={searchSteps} slowMode={searchProviderSlowMode} />
				{/if}

				{#if isGenerating && !queuedForStartup && !isWaitingForSlot}
					{#if streamingAnswerStarted}
						<div class="message" data-role="assistant">
							<div class="message-label">Haruspex</div>
							<div class="message-content">
								{@html renderedStreamingContent}
								<span class="streaming-caret"></span>
							</div>
						</div>
					{:else if !source.activeRun?.checkpoint}
						<ThinkingIndicator />
					{/if}
				{/if}

				{#if source.activeRun?.checkpoint}
					<CheckpointBar
						event={source.activeRun.checkpoint}
						onContinue={() => source.resolveCheckpoint({ action: 'continue' })}
						onUnlimited={() => source.resolveCheckpoint({ action: 'unlimited' })}
						onWrapUp={() => source.resolveCheckpoint({ action: 'wrap_up' })}
					/>
				{/if}

				<!-- Shared live region for generation-state notices: kept mounted
				     (even when empty) so screen readers announce lines as they
				     appear. One wrapper covers all four notice kinds. -->
				<div role="status">
					{#if queuedForStartup}
						<div class="compacting-indicator">Waiting for the model to start…</div>
					{:else if isWaitingForSlot}
						<div class="compacting-indicator">Waiting for another inference request to finish…</div>
					{/if}

					{#if isCompacting}
						<div class="compacting-indicator">Compacting conversation history...</div>
					{/if}

					{#if contextNotice}
						<div class="compacting-indicator">ⓘ {contextNotice}</div>
					{/if}
				</div>

				{#if activeConversation?.isRestoringSession}
					<div class="compacting-indicator">Restoring Python sandbox session…</div>
				{:else if activeConversation?.sessionRestoreSkipped}
					<div class="compacting-indicator">
						Python sandbox state was not restored (too many prior code runs). The model starts
						fresh.
					</div>
				{/if}

				{#if showDiversityWarning}
					<div class="diversity-warning">
						Model cited one source for multiple claims — treat specifics skeptically.
					</div>
				{/if}

				{#if sourceUrls.length > 0 && !isGenerating}
					<SourceChip urls={sourceUrls} />
				{/if}

				{#if errorMessage}
					<div class="error-message">
						<p>{errorMessage}</p>
						<div class="error-actions">
							{#if lastTurnFailed}
								<button
									class="retry-btn"
									onclick={() => source.retryLastTurn()}
									disabled={isGenerating}
									title="Run the failed turn again"
								>
									Retry
								</button>
							{/if}
							{#if errorTurnId != null}
								<button
									class="copy-debug-btn"
									onclick={copyDebugLogForError}
									title="Copy the debug log for just this failed turn"
								>
									{#if copyDebugLog.state === 'copied'}
										Copied!
									{:else if copyDebugLog.state === 'failed'}
										Nothing to copy
									{:else}
										Copy debug log
									{/if}
								</button>
							{/if}
							{#if worthReporting(errorMessage)}
								<ReportIssueButton
									where="Chat"
									error={errorMessage}
									log={errorTurnId != null ? () => getDebugLogsForTurn(errorTurnId!) : serverLog}
									logTitle={errorTurnId != null
										? 'Debug log for the failed turn'
										: 'llama-server log'}
								/>
							{/if}
						</div>
					</div>
				{/if}
			{:else}
				<div class="empty-state">
					<h2>Start a conversation</h2>
					<p>Type a message below to begin chatting with Haruspex.</p>
					{#if !serverReady}
						<p class="hint">Waiting for the AI model to load...</p>
					{/if}
				</div>
			{/if}

			{#if showScrollButton}
				<button class="scroll-btn" onclick={handleScrollToBottom}> &darr; New messages </button>
			{/if}
		</div>

		<div
			class="input-area"
			class:drag-over={dragOver}
			use:imageDropTarget={{
				onImages: pendingImages.addUrls,
				onAudio: attachAudio,
				onDragChange: (over) => (dragOver = over)
			}}
		>
			{#if memoryEnabledGlobally && can.incognito && !chatRemembered}
				<!-- Stated in the conversation, not just on the button: a privacy
				     mode the user cannot see is one they cannot trust. -->
				<div class="incognito-banner">
					<svg
						width="13"
						height="13"
						viewBox="0 0 24 24"
						fill="none"
						stroke="currentColor"
						stroke-width="2"
						stroke-linecap="round"
						stroke-linejoin="round"
					>
						<path
							d="M17.94 17.94A10.07 10.07 0 0 1 12 20c-7 0-11-8-11-8a18.45 18.45 0 0 1 5.06-5.94"
						></path>
						<line x1="1" y1="1" x2="23" y2="23"></line>
					</svg>
					{chatIsRemote
						? 'Remote thread — guest chats are never remembered'
						: "Incognito — this chat won't be remembered"}
				</div>
			{/if}
			{#if isGenerating || queuedForStartup}
				<button class="stop-btn" onclick={() => source.cancelGeneration()}>
					{queuedForStartup ? 'Cancel queued message' : 'Stop generating'}
				</button>
			{/if}
			{#if steering.length}
				<div class="steering">
					{#each steering as { steer, delivered }, k (k)}
						<div
							class="steer"
							class:delivered
							title={delivered
								? 'The model has read this.'
								: 'Given to the model at its next step.'}
						>
							<span class="tag">{delivered ? 'Delivered' : 'Queued'}</span>
							<span class="steer-text">
								{#if steer.text}{steer.text}{/if}
								{#if steer.images?.length}
									<span class="thumbs">
										{#each steer.images as url, i (i)}<img src={url} alt="attachment" />{/each}
									</span>
								{/if}
							</span>
						</div>
					{/each}
				</div>
			{/if}
			{#if editing}
				<div class="editing" data-testid="chat-editing">
					<span>Sending replaces your earlier message and everything after it.</span>
					<button class="link-btn" onclick={cancelEdit} title="Put back what the box held (Esc)">
						Cancel
					</button>
				</div>
			{/if}
			{#if pendingImages.length || pendingAudio.length}
				<div class="attachments">
					{#each pendingAudio.items as a (a.id)}
						<AudioChip name={a.name} onRemove={() => pendingAudio.remove(a.id)} />
					{/each}
					{#each pendingImages.items as img (img.id)}
						<div class="attachment">
							<img src={img.url} alt="attachment" />
							<button
								class="remove"
								title="Remove image"
								onclick={() => pendingImages.remove(img.id)}
							>
								×
							</button>
						</div>
					{/each}
				</div>
			{/if}
			<div class="input-row">
				<!-- This computer's skills: another computer's chat runs its own. -->
				{#if !source.peer}
					<SlashMenu
						bind:this={slashMenu}
						text={inputText}
						projectRoot={slashHost.projectRoot}
						onPick={(t) => (inputText = t)}
					/>
				{/if}
				<textarea
					bind:this={inputEl}
					bind:value={inputText}
					onkeydown={handleKeydown}
					onpaste={pendingImages.onPaste}
					placeholder={source.activeRun?.checkpoint
						? 'Guide the agent and resume…'
						: serverReady
							? 'Type a message… (drop or paste an image to attach)'
							: serverState.status === 'starting'
								? "Model is starting — messages will send when it's ready"
								: 'Waiting for model to load...'}
					disabled={!serverReady && serverState.status !== 'starting' && !activeConversation}
					rows="1"></textarea>
				{#if can.workingFolder}
					<WorkingDirButton />
				{/if}
				<div class="tool-grid">
					{#if can.screenCapture}
						<ScreenCaptureButton
							onCapture={(url) => pendingImages.addUrls([url])}
							onFiles={pendingImages.addFiles}
						/>
					{/if}
					<!-- Lean mode has no Shell tab to open it in, nor a server's non-admin. -->
					{#if !getLiveSettings().leanMode && can.openInShell && mayUseShell()}
						<button
							class="open-shell-btn"
							onclick={handleOpenInShell}
							disabled={isGenerating || isCompacting || !activeConversation}
							title="Open a new shell tab carrying this conversation, so the commands in it can actually be run. The shell thread isn't saved to your chat history."
							aria-label="Open in shell"
						>
							<svg
								width="18"
								height="18"
								viewBox="0 0 24 24"
								fill="none"
								stroke="currentColor"
								stroke-width="2"
								stroke-linecap="round"
								stroke-linejoin="round"
							>
								<polyline points="4 17 10 11 4 5"></polyline>
								<line x1="12" y1="19" x2="20" y2="19"></line>
							</svg>
						</button>
					{/if}
					<button
						class="share-btn"
						onclick={printConversation}
						disabled={!hasTurns}
						title="Print this conversation"
						aria-label="Print conversation"
					>
						<svg
							width="18"
							height="18"
							viewBox="0 0 24 24"
							fill="none"
							stroke="currentColor"
							stroke-width="2"
							stroke-linecap="round"
							stroke-linejoin="round"
						>
							<polyline points="6 9 6 2 18 2 18 9"></polyline>
							<path d="M6 18H4a2 2 0 0 1-2-2v-5a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v5a2 2 0 0 1-2 2h-2"
							></path>
							<rect x="6" y="14" width="12" height="8"></rect>
						</svg>
					</button>
					{#if emailOffered}
						<button
							class="share-btn"
							onclick={emailConversation}
							disabled={!hasTurns}
							title="Email this conversation"
							aria-label="Email conversation"
						>
							<svg
								width="18"
								height="18"
								viewBox="0 0 24 24"
								fill="none"
								stroke="currentColor"
								stroke-width="2"
								stroke-linecap="round"
								stroke-linejoin="round"
							>
								<path
									d="M4 4h16c1.1 0 2 .9 2 2v12c0 1.1-.9 2-2 2H4c-1.1 0-2-.9-2-2V6c0-1.1.9-2 2-2z"
								></path>
								<polyline points="22,6 12,13 2,6"></polyline>
							</svg>
						</button>
					{/if}
					{#if can.deepResearch}
						<button
							class="research-toggle"
							class:active={exhaustiveResearch}
							onclick={() => source.setExhaustiveResearch(!exhaustiveResearch)}
							title={exhaustiveResearch
								? 'Deep research ON — will search more sources'
								: 'Deep research OFF — normal search'}
						>
							<svg
								width="18"
								height="18"
								viewBox="0 0 24 24"
								fill="none"
								stroke="currentColor"
								stroke-width="2"
								stroke-linecap="round"
								stroke-linejoin="round"
							>
								<circle cx="11" cy="11" r="8"></circle>
								<line x1="21" y1="21" x2="16.65" y2="16.65"></line>
								{#if exhaustiveResearch}
									<line x1="11" y1="8" x2="11" y2="14"></line>
									<line x1="8" y1="11" x2="14" y2="11"></line>
								{/if}
							</svg>
						</button>
					{/if}
					{#if memoryEnabledGlobally && can.incognito}
						<button
							class="research-toggle incognito-toggle"
							class:active={!chatRemembered}
							disabled={chatIsRemote}
							onclick={toggleIncognito}
							title={chatIsRemote
								? 'Remote thread — guest chats are never remembered'
								: chatRemembered
									? 'This chat can be remembered. Click to go incognito.'
									: "Incognito — this chat won't be remembered"}
							aria-pressed={!chatRemembered}
							aria-label="Incognito"
						>
							<svg
								width="18"
								height="18"
								viewBox="0 0 24 24"
								fill="none"
								stroke="currentColor"
								stroke-width="2"
								stroke-linecap="round"
								stroke-linejoin="round"
							>
								{#if chatRemembered}
									<path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z"></path>
									<circle cx="12" cy="12" r="3"></circle>
								{:else}
									<path
										d="M17.94 17.94A10.07 10.07 0 0 1 12 20c-7 0-11-8-11-8a18.45 18.45 0 0 1 5.06-5.94"
									></path>
									<path d="M9.9 4.24A9.12 9.12 0 0 1 12 4c7 0 11 8 11 8a18.5 18.5 0 0 1-2.16 3.19"
									></path>
									<line x1="1" y1="1" x2="23" y2="23"></line>
								{/if}
							</svg>
						</button>
					{/if}
					{#if can.mic}
						<MicButton
							onTranscription={async (text) => {
								await doSend(text);
							}}
							{dictation}
							contextKey={activeConversation?.id}
							surface="chat"
							conversationTarget={openChatTarget}
							elsewhere={!!source.peer}
						/>
					{/if}
				</div>
				<button
					class="send-btn"
					onclick={handleSend}
					disabled={!inputText.trim() && pendingImages.length === 0 && pendingAudio.length === 0}
					title={isGenerating || isCompacting
						? 'Sends to the running turn, which reads it at its next step'
						: undefined}
				>
					Send
				</button>
			</div>
		</div>
	</div>
</div>

<style>
	.summary-divider {
		margin: 12px 0;
		padding: 6px 10px;
		border: 1px solid var(--border);
		border-radius: 8px;
		font-size: 0.85rem;
		color: var(--text-secondary);
	}

	.summary-divider summary {
		cursor: pointer;
	}

	.summary-divider pre {
		margin: 6px 0 0;
		white-space: pre-wrap;
		font-family: inherit;
		font-size: 0.82rem;
	}

	.chat-layout {
		position: relative;
		display: flex;
		flex: 1;
		min-height: 0;
		overflow: hidden;
	}

	/* Chat main */
	.chat-main {
		flex: 1;
		display: flex;
		flex-direction: column;
		min-width: 0;
	}

	.messages {
		flex: 1;
		overflow-y: auto;
		position: relative;
	}

	/* Streaming message inline styles (matching ChatMessage component) */
	.messages .message {
		padding: 12px 16px;
		border-bottom: 1px solid var(--border);
	}

	.messages .message-label {
		font-size: 0.75rem;
		font-weight: 600;
		text-transform: uppercase;
		letter-spacing: 0.05em;
		margin-bottom: 4px;
		color: var(--text-secondary);
	}

	.messages .message-content {
		line-height: 1.6;
		overflow-wrap: break-word;
	}

	.messages .message-content :global(p) {
		margin: 0 0 0.5em 0;
	}

	.messages .message-content :global(p:last-child) {
		margin-bottom: 0;
	}

	.empty-state {
		display: flex;
		flex-direction: column;
		align-items: center;
		justify-content: center;
		height: 100%;
		color: var(--text-secondary);
		text-align: center;
		padding: 32px;
	}

	.empty-state h2 {
		margin: 0 0 8px 0;
		font-size: 1.2rem;
		color: var(--text-primary);
	}

	.empty-state p {
		margin: 0 0 4px 0;
	}

	.hint {
		font-style: italic;
	}

	.error-message {
		padding: 12px 16px;
		background: var(--error-bg);
		color: var(--error-text);
		border-bottom: 1px solid var(--error-border);
		font-size: 0.9rem;
	}

	.error-message p {
		margin: 0;
	}

	.error-actions {
		display: flex;
		align-items: center;
		gap: 8px;
		margin-top: 8px;
	}

	.retry-btn {
		background: var(--error-text);
		color: var(--bg-primary);
		border: 1px solid var(--error-text);
		border-radius: 4px;
		padding: 3px 12px;
		font-size: 0.75rem;
		font-weight: 600;
		cursor: pointer;
	}

	.retry-btn:hover:not(:disabled) {
		opacity: 0.85;
	}

	.retry-btn:disabled {
		opacity: 0.5;
		cursor: not-allowed;
	}

	.copy-debug-btn {
		background: transparent;
		color: var(--error-text);
		border: 1px solid var(--error-border);
		border-radius: 4px;
		padding: 3px 10px;
		font-size: 0.75rem;
		cursor: pointer;
	}

	.copy-debug-btn:hover {
		background: color-mix(in srgb, var(--error-text) 10%, transparent);
	}

	.compacting-indicator {
		padding: 12px 16px;
		color: var(--text-secondary);
		font-size: 0.85rem;
		font-style: italic;
	}

	.diversity-warning {
		margin: 4px 16px 0;
		padding: 6px 10px;
		border: 1px solid var(--border);
		border-left: 3px solid var(--text-secondary);
		border-radius: 4px;
		color: var(--text-secondary);
		font-size: 0.78rem;
		line-height: 1.4;
	}

	.cpu-fallback-banner {
		display: flex;
		align-items: flex-start;
		gap: 12px;
		margin: 8px 16px 0;
		padding: 10px 14px;
		border: 1px solid var(--border);
		border-left: 3px solid var(--warning);
		border-radius: 6px;
		background: color-mix(in srgb, var(--warning) 6%, var(--bg-primary));
		color: var(--text-primary);
		font-size: 0.82rem;
		line-height: 1.45;
	}

	.cpu-fallback-text {
		flex: 1;
		min-width: 0;
	}

	.cpu-fallback-details {
		margin-top: 6px;
		font-size: 0.75rem;
		color: var(--text-secondary);
	}

	.cpu-fallback-details summary {
		cursor: pointer;
		user-select: none;
	}

	.cpu-fallback-details code {
		display: block;
		margin-top: 4px;
		padding: 6px 8px;
		background: var(--code-bg, var(--bg-secondary));
		border-radius: 4px;
		font-family: 'SF Mono', 'Fira Code', 'Consolas', monospace;
		font-size: 0.72rem;
		white-space: pre-wrap;
		word-break: break-all;
	}

	.cpu-fallback-actions {
		display: flex;
		flex-direction: column;
		gap: 6px;
		flex-shrink: 0;
	}

	.cpu-fallback-retry {
		padding: 6px 14px;
		background: var(--bg-primary);
		border: 1px solid var(--border);
		border-radius: 6px;
		cursor: pointer;
		color: var(--text-primary);
		font-size: 0.78rem;
		font-weight: 500;
	}

	.cpu-fallback-retry:hover:not(:disabled) {
		border-color: var(--warning);
	}

	.cpu-fallback-retry:disabled {
		opacity: 0.5;
		cursor: not-allowed;
	}

	.cpu-fallback-dismiss {
		padding: 4px 14px;
		background: none;
		border: 1px solid transparent;
		border-radius: 6px;
		cursor: pointer;
		color: var(--text-secondary);
		font-size: 0.75rem;
	}

	.cpu-fallback-dismiss:hover {
		color: var(--text-primary);
		border-color: var(--border);
	}

	.scroll-btn {
		position: sticky;
		bottom: 8px;
		left: 50%;
		transform: translateX(-50%);
		padding: 6px 16px;
		background: var(--bg-primary);
		border: 1px solid var(--border);
		border-radius: 16px;
		cursor: pointer;
		font-size: 0.8rem;
		color: var(--text-primary);
		box-shadow: 0 2px 8px rgba(0, 0, 0, 0.1);
		z-index: 10;
	}

	/* Input area */
	.input-area {
		border-top: 1px solid var(--border);
		padding: 12px 16px;
		background: var(--bg-primary);
	}
	.input-area.drag-over {
		background: color-mix(in srgb, var(--accent) 12%, var(--bg-primary));
		outline: 2px dashed var(--accent);
		outline-offset: -4px;
	}
	.editing {
		display: flex;
		align-items: center;
		gap: 8px;
		margin-bottom: 6px;
		font-size: 0.8rem;
		color: var(--text-secondary);
	}
	.editing .link-btn {
		background: none;
		border: none;
		padding: 0;
		color: var(--accent);
		cursor: pointer;
		font-size: inherit;
	}
	.attachments {
		display: flex;
		flex-wrap: wrap;
		gap: 8px;
		margin-bottom: 8px;
	}
	.attachment {
		position: relative;
		width: 64px;
		height: 64px;
		border-radius: 6px;
		overflow: hidden;
		border: 1px solid var(--border);
	}
	.attachment img {
		width: 100%;
		height: 100%;
		object-fit: cover;
	}
	.attachment .remove {
		position: absolute;
		top: 1px;
		right: 1px;
		width: 18px;
		height: 18px;
		line-height: 16px;
		padding: 0;
		border: none;
		border-radius: 4px;
		background: rgba(0, 0, 0, 0.6);
		color: white;
		font-size: 14px;
		cursor: pointer;
	}

	.steering {
		display: flex;
		flex-direction: column;
		align-items: flex-end;
		gap: 4px;
		margin-bottom: 6px;
	}

	.steer {
		display: flex;
		align-items: flex-start;
		gap: 8px;
		max-width: 80%;
		padding: 6px 10px;
		border-radius: 10px;
		border: 1px dashed var(--border-strong);
		background: var(--user-bubble);
		font-size: 0.85rem;
		opacity: 0.85;
	}

	.steer-text {
		white-space: pre-wrap;
		overflow-wrap: anywhere;
	}

	.steer .thumbs {
		display: flex;
		flex-wrap: wrap;
		gap: 4px;
	}

	.steer .thumbs img {
		max-height: 40px;
		border-radius: 4px;
	}

	.steer .tag {
		flex-shrink: 0;
		font-size: 0.65rem;
		font-weight: 600;
		letter-spacing: 0.04em;
		text-transform: uppercase;
		color: var(--text-secondary);
		padding-top: 2px;
	}

	.steer.delivered {
		border: 1px solid var(--accent-soft);
		opacity: 1;
	}

	.stop-btn {
		display: block;
		margin: 0 auto 8px;
		padding: 4px 16px;
		background: none;
		border: 1px solid var(--border);
		border-radius: 6px;
		cursor: pointer;
		font-size: 0.8rem;
		color: var(--text-secondary);
	}

	.stop-btn:hover {
		background: var(--error-bg);
		color: var(--error-text);
		border-color: var(--error-border);
	}

	.input-row {
		position: relative;
		display: flex;
		gap: 8px;
		align-items: flex-end;
	}

	textarea {
		flex: 1;
		padding: 10px 12px;
		border: 1px solid var(--border-strong);
		border-radius: 9px;
		resize: none;
		font-family: inherit;
		font-size: 0.95rem;
		line-height: 1.4;
		min-height: 40px;
		max-height: 200px;
		outline: none;
		background: var(--bg-input);
		color: var(--text-primary);
	}

	textarea:focus {
		border-color: var(--accent);
		box-shadow: 0 0 0 2px color-mix(in srgb, var(--accent) 15%, transparent);
	}

	textarea:disabled {
		background: var(--bg-secondary);
		cursor: not-allowed;
	}

	.send-btn {
		padding: 10px 20px;
		background: var(--accent);
		color: var(--accent-contrast);
		border: none;
		border-radius: 9px;
		cursor: pointer;
		font-size: 0.9rem;
		font-weight: 600;
		white-space: nowrap;
	}

	.send-btn:hover:not(:disabled) {
		opacity: 0.9;
	}

	.send-btn:disabled {
		opacity: 0.5;
		cursor: not-allowed;
	}

	/* The composer's toggles stack in two short rows so the textarea keeps
	   its width. Capture and the mic are shared components, sized here. */
	.tool-grid {
		display: grid;
		grid-template-rows: repeat(2, 28px);
		grid-auto-flow: column;
		grid-auto-columns: minmax(28px, max-content);
		gap: 4px;
		flex-shrink: 0;
	}

	.tool-grid > button,
	.tool-grid :global(.capture-btn),
	.tool-grid :global(.mic-btn) {
		width: 28px;
		height: 28px;
	}

	/* The arrow beside the mic on a touch screen. */
	.tool-grid :global(.more) {
		height: 28px;
	}

	.tool-grid :global(svg) {
		width: 16px;
		height: 16px;
	}

	.tool-grid :global(.spinner) {
		width: 12px;
		height: 12px;
	}

	/* A phone: the text gets a row of its own, above the buttons, which are
	   large enough for a finger and fill as many rows as they need. */
	@media (max-width: 720px) {
		.input-row {
			flex-wrap: wrap;
			gap: 6px;
		}

		.input-row textarea {
			box-sizing: border-box;
			flex: 1 0 100%;
		}

		.input-row textarea::placeholder {
			white-space: nowrap;
		}

		.tool-grid {
			display: contents;
		}

		.tool-grid > button,
		.tool-grid :global(.capture-btn),
		.tool-grid :global(.mic-btn) {
			width: 40px;
			height: 40px;
		}

		.tool-grid :global(.more) {
			height: 40px;
		}

		.tool-grid :global(svg) {
			width: 18px;
			height: 18px;
		}

		.send-btn {
			margin-left: auto;
		}

		.send-btn,
		.stop-btn {
			min-height: 40px;
		}
	}

	.open-shell-btn,
	.share-btn {
		width: 40px;
		height: 40px;
		border-radius: 50%;
		border: 1px solid var(--border);
		background: var(--bg-secondary);
		color: var(--text-secondary);
		cursor: pointer;
		display: flex;
		align-items: center;
		justify-content: center;
		flex-shrink: 0;
		transition: all 0.15s;
	}

	.open-shell-btn:hover:not(:disabled),
	.share-btn:hover:not(:disabled) {
		color: var(--text-primary);
		border-color: var(--text-secondary);
	}

	.open-shell-btn:disabled,
	.share-btn:disabled {
		opacity: 0.4;
		cursor: default;
	}

	.research-toggle {
		width: 40px;
		height: 40px;
		border-radius: 50%;
		border: 1px solid var(--border);
		background: var(--bg-secondary);
		color: var(--text-secondary);
		cursor: pointer;
		display: flex;
		align-items: center;
		justify-content: center;
		flex-shrink: 0;
		transition: all 0.15s;
	}

	.research-toggle:hover {
		color: var(--text-primary);
		border-color: var(--text-secondary);
	}

	.research-toggle.active {
		background: color-mix(in srgb, var(--accent) 15%, transparent);
		border-color: var(--accent);
		color: var(--accent);
	}

	.incognito-toggle:disabled {
		opacity: 0.5;
		cursor: default;
	}

	.runs-on {
		display: flex;
		justify-content: center;
		padding: 6px 12px 0;
	}

	.runs-on span {
		padding: 2px 8px;
		font-size: 0.72rem;
		font-weight: 600;
		border: 1px solid var(--border-strong);
		border-radius: 999px;
		color: var(--text-secondary);
	}

	/* A privacy mode you cannot see is a privacy mode you cannot trust, so
	   incognito says so in the conversation itself, not only on the button. */
	.incognito-banner {
		display: flex;
		align-items: center;
		gap: 6px;
		padding: 6px 12px;
		margin: 0 auto 8px;
		border: 1px solid var(--border);
		border-radius: 999px;
		background: var(--bg-secondary);
		color: var(--text-secondary);
		font-size: 0.76rem;
		width: fit-content;
	}
</style>
