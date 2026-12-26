<script lang="ts">
	import PromptOriginLabel from '#lib/components/PromptOriginLabel.svelte';
	import { renderMarkdown } from '#lib/markdown.ts';
	/**
	 * Modal for the reusable ask_user_question primitive. Mounted once in the
	 * root layout — subscribes to the userQuestion store and opens whenever a
	 * question is pending.
	 *
	 * Supports single- or multi-select options (each with an optional description
	 * and a "recommended" highlight) plus an always-present way to type an answer.
	 * In a single-choice question that is a member of the same group (the "Other
	 * (please specify)" pattern): choosing it deselects the options, choosing an
	 * option hides it. In a multi-select question it is one more checkbox, "Add
	 * something else", whose text travels alongside the ticks — "these two, and
	 * also…" is the ordinary answer to a which-of-these question.
	 *
	 * Escape hatch: a "×" in the corner, a "Cancel run" action, and the Esc key
	 * all call `cancelUserQuestion`, which rejects the awaiting caller with an
	 * AbortError — the same break-out a job-cancel triggers. This guarantees the
	 * user is never trapped at a question (e.g. a checkpoint the model keeps
	 * re-asking). Backdrop-click is deliberately NOT wired: cancelling discards
	 * the run, so it must be an intentional click/keypress, not a stray one.
	 */
	import Modal from '#lib/components/Modal.svelte';
	import {
		getPendingQuestion,
		resolveUserQuestion,
		cancelUserQuestion
	} from '#lib/stores/userQuestion.svelte.ts';
	import { isImageViewerOpen, openImageViewer } from '#lib/stores/imageViewer.svelte.ts';

	const pending = $derived(getPendingQuestion());

	let selected = $state<string[]>([]);
	// True when the "Write your own answer" option is chosen — mutually exclusive
	// with the prefilled options.
	let useFreeText = $state(false);
	let freeText = $state('');
	let textareaEl = $state<HTMLTextAreaElement | undefined>();
	// Identity of the question the local form state belongs to; used to reset the
	// form when a different question becomes pending (the modal instance is reused).
	let formFor = $state.raw<unknown>(null);

	$effect(() => {
		if (pending !== formFor) {
			formFor = pending;
			selected = [];
			freeText = '';
			// With nothing to pick, the answer can only be typed.
			useFreeText = pending?.options.length === 0;
		}
	});

	// Focus the text box the moment "Write your own answer" is chosen.
	$effect(() => {
		if (useFreeText) textareaEl?.focus();
	});

	function toggleOption(label: string) {
		const p = pending;
		if (!p) return;
		if (!p.allowMultiple) useFreeText = false;
		if (p.allowMultiple) {
			selected = selected.includes(label)
				? selected.filter((l) => l !== label)
				: [...selected, label];
		} else {
			selected = [label];
		}
	}

	function chooseFreeText() {
		if (pending?.allowMultiple) {
			useFreeText = !useFreeText;
			return;
		}
		useFreeText = true;
		selected = [];
	}

	const typed = $derived(useFreeText ? freeText.trim() : '');
	const canSubmit = $derived(
		pending?.allowMultiple
			? selected.length > 0 || typed.length > 0
			: useFreeText
				? typed.length > 0
				: selected.length > 0
	);

	function submit() {
		if (!pending || !canSubmit) return;
		if (selected.length > 0 && (pending.allowMultiple || !useFreeText)) {
			resolveUserQuestion({
				kind: 'selected',
				labels: selected,
				...(pending.allowMultiple && typed ? { note: typed } : {})
			});
		} else {
			resolveUserQuestion({ kind: 'freeText', text: typed });
		}
	}

	// Esc breaks out of the question (cancels the run/turn). Handled here rather
	// than via Modal's `dismissable` so backdrop-click stays inert.
	// While a picture from the question is enlarged, Escape closes that.
	function onKeydown(e: KeyboardEvent) {
		if (pending && e.key === 'Escape' && !isImageViewerOpen()) {
			e.preventDefault();
			cancelUserQuestion();
		}
	}
</script>

<svelte:window onkeydown={onKeydown} />

<Modal open={pending != null} maxWidth={580} labelledBy="user-question-title">
	{#if pending}
		<div class="qbody">
			<button
				type="button"
				class="modal-close cancel-x"
				onclick={() => cancelUserQuestion()}
				aria-label="Cancel and stop the run"
				title="Cancel and stop the run (Esc)"
			>
				×
			</button>
			<!-- Everything except the action row scrolls: a long question (e.g.
			     the guided-planning outline) or a tall option list must never
			     push Submit off-screen. -->
			<div class="scroll-region">
				{#if pending.imageUrl}
					<!-- Above the question, not below it: it is the subject, and a
					     reader who has to scroll past the options to find it has
					     already been asked to decide without it. -->
					<img class="subject" src={pending.imageUrl} alt="" />
				{/if}
				<PromptOriginLabel origin={pending.origin} />
				{#if pending.askedBy}
					<p class="asked-by" title="An MCP server asks this. Your answer goes to it.">
						{pending.askedBy} asks
					</p>
				{/if}
				<h2 id="user-question-title">{pending.question}</h2>
				{#if pending.body}
					<!-- Sanitised by renderMarkdown, as chat answers are. -->
					<div class="qbody-text markdown">{@html renderMarkdown(pending.body)}</div>
				{/if}
				{#if pending.images?.length}
					{@const images = pending.images}
					<!-- Small and capped: a long sequence has dozens of stills, and the
					     options must stay in reach. The viewer shows them full size. -->
					<div class="strip">
						{#each images as img, i (i)}
							<button
								type="button"
								class="thumb"
								title={img.alt}
								aria-label="View {img.alt}"
								onclick={() => openImageViewer(images, i)}
							>
								<img src={img.src} alt={img.alt} />
							</button>
						{/each}
					</div>
					<button type="button" class="view-all" onclick={() => openImageViewer(images, 0)}>
						View {images.length === 1 ? 'still' : `all ${images.length} stills`}
					</button>
				{/if}
				{#if pending.allowMultiple}
					<p class="hint">Tick all that apply.</p>
				{/if}

				{#if pending.options.length > 0}
					<div class="options">
						{#each pending.options as opt (opt.label)}
							<button
								type="button"
								class="option"
								class:selected={(pending.allowMultiple || !useFreeText) &&
									selected.includes(opt.label)}
								aria-pressed={selected.includes(opt.label)}
								onclick={() => toggleOption(opt.label)}
							>
								<span class="marker" class:multi={pending.allowMultiple} aria-hidden="true"></span>
								<span class="body">
									<span class="label">
										{opt.label}
										{#if opt.recommended}<span class="badge">Recommended</span>{/if}
									</span>
									{#if opt.description}<span class="desc">{opt.description}</span>{/if}
								</span>
							</button>
						{/each}

						<!-- "Other". Single choice: an exclusive alternative, round marker.
					     Multi-select: one more checkbox whose text joins the ticks. -->
						<button
							type="button"
							class="option"
							class:selected={useFreeText}
							aria-pressed={useFreeText}
							onclick={chooseFreeText}
						>
							<span class="marker" class:multi={pending.allowMultiple} aria-hidden="true"></span>
							<span class="body">
								{#if pending.allowMultiple}
									<span class="label">Add something else</span>
									<span class="desc">Type an answer of your own, alongside any ticks.</span>
								{:else}
									<span class="label">Write your own answer</span>
									<span class="desc">Type a different answer instead of picking above.</span>
								{/if}
							</span>
						</button>
					</div>
				{/if}

				{#if useFreeText}
					<textarea
						bind:this={textareaEl}
						class="free-input"
						rows="3"
						placeholder="Type your answer…"
						bind:value={freeText}></textarea>
				{/if}
			</div>

			<div class="actions">
				<button type="button" class="cancel" onclick={() => cancelUserQuestion()}>
					Cancel run
				</button>
				<div class="answer">
					{#if pending.decline}
						{@const label = pending.decline}
						<button
							type="button"
							class="cancel"
							title="Turn the question down and go on"
							onclick={() => resolveUserQuestion({ kind: 'selected', labels: [label] })}
						>
							{label}
						</button>
					{/if}
					<button type="button" class="submit" disabled={!canSubmit} onclick={submit}>
						Submit
					</button>
				</div>
			</div>
		</div>
	{/if}
</Modal>

<style>
	.strip {
		display: flex;
		flex-wrap: wrap;
		gap: 6px;
		margin: 0.25rem 0 0.5rem;
		/* Three rows of thumbnails, then the strip scrolls on its own. */
		max-height: calc(3 * 64px + 2 * 6px);
		overflow-y: auto;
	}

	.thumb {
		height: 64px;
		padding: 0;
		border: 1px solid var(--border);
		border-radius: 4px;
		background: none;
		cursor: zoom-in;
		overflow: hidden;
	}

	.thumb:hover,
	.thumb:focus-visible {
		border-color: var(--accent);
	}

	.thumb img {
		display: block;
		height: 100%;
		width: auto;
	}

	.view-all {
		margin-bottom: 0.75rem;
		padding: 6px 12px;
		border: 1px solid var(--border);
		border-radius: 8px;
		background: transparent;
		color: var(--text-primary);
		font-size: 0.85rem;
		cursor: pointer;
	}

	.view-all:hover {
		border-color: var(--accent);
	}

	.qbody-text {
		font-size: 0.9rem;
		font-weight: normal;
		line-height: 1.5;
		margin: 0.25rem 0 0.75rem;
		/* A whole plan document can sit here; it scrolls on its own so the
		   options below stay in reach. */
		max-height: 45vh;
		overflow-y: auto;
	}

	/* Headings inside the body never outrank the question. */
	.qbody-text :global(h1),
	.qbody-text :global(h2),
	.qbody-text :global(h3) {
		font-size: 1rem;
		margin: 0.75rem 0 0.25rem;
	}

	.qbody-text :global(p) {
		margin: 0 0 0.6rem;
	}

	.qbody {
		position: relative;
		display: flex;
		flex-direction: column;
		/* Viewport-bounded (backdrop + modal padding ≈ 96px): the scroll
		   region absorbs the overflow so the actions stay pinned below. */
		max-height: calc(100vh - 100px);
	}

	.scroll-region {
		overflow-y: auto;
		min-height: 0;
		/* Keep option-card hover borders from being clipped by the scrollbar. */
		padding-right: 4px;
		margin-right: -4px;
	}

	/* Position override of the global .modal-close. */
	.cancel-x {
		position: absolute;
		top: -6px;
		right: -8px;
	}

	h2 {
		margin: 0 4px 4px 0;
		/* Leave room for the corner × so a long question doesn't run under it. */
		padding-right: 24px;
		font-size: 1.05rem;
		line-height: 1.35;
		/* Honor the \n line breaks callers put in multi-line questions (e.g. the
		   guided-planning outline) while still collapsing incidental whitespace. */
		white-space: pre-line;
	}

	.hint {
		margin: 0 0 8px;
	}

	.subject {
		display: block;
		width: 100%;
		max-height: 46vh;
		object-fit: contain;
		border-radius: 6px;
		margin-bottom: 0.75rem;
		/* A generated sheet is usually keyed on a flat colour; the checker makes
		   a transparent result distinguishable from a white one. */
		background: repeating-conic-gradient(#3c3c3c 0% 25%, #505050 0% 50%) 50% / 16px 16px;
	}

	.options {
		display: flex;
		flex-direction: column;
		gap: 8px;
		margin-top: 12px;
	}

	.option {
		display: flex;
		align-items: flex-start;
		gap: 10px;
		text-align: left;
		padding: 10px 12px;
		border: 1px solid var(--border);
		border-radius: 8px;
		background: var(--bg-primary);
		color: var(--text-primary);
		cursor: pointer;
		transition:
			border-color 0.15s,
			background 0.15s;
	}

	.option:hover {
		border-color: var(--accent);
	}

	.option.selected {
		border-color: var(--accent);
		background: var(--bg-secondary);
	}

	.marker {
		flex: 0 0 auto;
		width: 16px;
		height: 16px;
		margin-top: 2px;
		border: 1px solid var(--border);
		border-radius: 50%;
		transition:
			border-color 0.15s,
			background 0.15s;
	}

	.marker.multi {
		border-radius: 4px;
	}

	.option.selected .marker {
		border-color: var(--accent);
		background: var(--accent);
		box-shadow: inset 0 0 0 3px var(--bg-primary);
	}

	.body {
		display: flex;
		flex-direction: column;
		gap: 2px;
		min-width: 0;
	}

	.label {
		font-size: 0.92rem;
		font-weight: 500;
	}

	.badge {
		margin-left: 6px;
		padding: 1px 6px;
		border-radius: 999px;
		font-size: 0.68rem;
		font-weight: 600;
		vertical-align: middle;
		color: var(--accent);
		background: var(--bg-secondary);
		border: 1px solid var(--accent);
	}

	.desc {
		font-size: 0.78rem;
		color: var(--text-secondary);
	}

	.free-input {
		width: 100%;
		box-sizing: border-box;
		resize: vertical;
		margin-top: 8px;
		padding: 8px 10px;
		border: 1px solid var(--border);
		border-radius: 8px;
		background: var(--bg-primary);
		color: var(--text-primary);
		font: inherit;
		font-size: 0.86rem;
	}

	.free-input:focus {
		outline: none;
		border-color: var(--accent);
	}

	.actions {
		display: flex;
		/* Three buttons don't fit one row on a phone. */
		flex-wrap: wrap;
		justify-content: space-between;
		align-items: center;
		gap: 12px;
		margin-top: 16px;
		flex-shrink: 0;
	}

	.answer {
		display: flex;
		gap: 8px;
		margin-left: auto;
	}

	.asked-by {
		margin: 0 24px 6px 0;
		font-size: 0.8rem;
		font-weight: 600;
		color: var(--text-secondary);
	}

	.cancel {
		padding: 8px 14px;
		border: 1px solid var(--border);
		border-radius: 8px;
		background: transparent;
		color: var(--text-secondary);
		font-size: 0.88rem;
		cursor: pointer;
	}

	.cancel:hover {
		color: var(--text-primary);
		border-color: var(--text-secondary);
	}

	.submit {
		padding: 8px 18px;
		border: 1px solid var(--accent);
		border-radius: 8px;
		background: var(--accent);
		color: var(--bg-primary);
		font-size: 0.88rem;
		font-weight: 500;
		cursor: pointer;
	}

	.submit:disabled {
		opacity: 0.5;
		cursor: not-allowed;
	}
</style>
