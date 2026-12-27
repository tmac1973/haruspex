<script lang="ts">
	/**
	 * The composer's camera button, shared by Chat, Shell and Code: the whole
	 * screen, one window, or a region dragged out of the screen. Chat and Code
	 * attach it to the message being written; Shell sends it at once.
	 *
	 * A person pressing this is not the Settings → Screen question, which is
	 * about the assistant asking. Window… is a list of open windows on macOS and
	 * Windows, in a modal; on Linux it is a click on the window (KDE Plasma) or
	 * else a region.
	 *
	 * A browser on Remote control can't take that computer's screen. There the
	 * button attaches pictures from the device it runs on: a phone offers its
	 * camera and its gallery.
	 */
	import { invoke } from '@tauri-apps/api/core';
	import RegionSelector from '#lib/components/RegionSelector.svelte';
	import WindowPickerModal from '#lib/components/WindowPickerModal.svelte';
	import type { CaptureRect } from '#lib/ipc/gen/CaptureRect.ts';
	import type { CaptureWindow } from '#lib/ipc/gen/CaptureWindow.ts';
	import type { ScreenCapture } from '#lib/ipc/gen/ScreenCapture.ts';
	import { isRemoteBrowser } from '#lib/ipc/transport.ts';
	import { finishRegionCapture, startRegionCapture } from '#lib/shell/captureRegion.ts';
	import { captureWindowImage, clickWindow, windowsToPick } from '#lib/shell/captureWindow.ts';
	import { showToast } from '#lib/stores/toasts.svelte.ts';
	import { errMessage } from '#lib/utils/error.ts';
	import { onDestroy } from 'svelte';

	let {
		onCapture,
		onFiles,
		disabled = false,
		title = 'Attach a screenshot to this message',
		label = 'Attach a screenshot'
	}: {
		onCapture: (dataUrl: string) => void | Promise<void>;
		/** In a browser: pictures chosen there, to attach to the message being written. */
		onFiles: (files: File[]) => void | Promise<void>;
		disabled?: boolean;
		title?: string;
		label?: string;
	} = $props();

	const inBrowser = isRemoteBrowser();
	let fileInput = $state<HTMLInputElement>();
	let busy = $state(false);
	let menuOpen = $state(false);
	let windowChoices = $state<CaptureWindow[] | null>(null);
	/** The screen to drag a region on, between the capture and the crop. */
	let regionPreview = $state<ScreenCapture | null>(null);

	function chosen(input: HTMLInputElement) {
		const files = Array.from(input.files ?? []);
		// The same picture can be chosen again.
		input.value = '';
		if (files.length > 0) void onFiles(files);
	}

	/** Run one capture, reporting a failure (or a cancelled portal) as a toast. */
	async function run(work: () => Promise<void>) {
		menuOpen = false;
		if (busy || disabled) return;
		busy = true;
		try {
			await work();
		} catch (e) {
			showToast(errMessage(e), { kind: 'error' });
		} finally {
			busy = false;
		}
	}

	const screen = () =>
		run(async () => {
			const capture = await invoke<ScreenCapture>('capture_screen', { target: 'screen' });
			await onCapture(capture.dataUrl);
		});

	const oneWindow = () =>
		run(async () => {
			const windows = await windowsToPick();
			if (windows.length > 0) {
				windowChoices = windows;
				return;
			}
			const picked = await clickWindow();
			if (picked.kind === 'captured') await onCapture(picked.dataUrl);
			else if (picked.kind === 'region') regionPreview = picked.preview;
		});

	function pickWindow(id: number) {
		windowChoices = null;
		void run(async () => onCapture(await captureWindowImage(id)));
	}

	const region = () =>
		run(async () => {
			regionPreview = await startRegionCapture();
		});

	function regionDone(rect: CaptureRect | null) {
		regionPreview = null;
		void run(async () => {
			const url = await finishRegionCapture(rect);
			if (url) await onCapture(url);
		});
	}

	// Leaving the chat mid-selection must not leave the frame held in Rust.
	onDestroy(() => {
		if (regionPreview) void finishRegionCapture(null).catch(() => {});
	});
</script>

<svelte:window
	onkeydown={(e) => {
		if (menuOpen && e.key === 'Escape') menuOpen = false;
	}}
/>

<WindowPickerModal
	windows={windowChoices}
	onPick={pickWindow}
	onCancel={() => (windowChoices = null)}
/>
{#if regionPreview}
	<RegionSelector preview={regionPreview} onDone={regionDone} />
{/if}
<span class="capture">
	{#if menuOpen}
		<div class="capture-menu" role="menu" aria-label="Capture">
			<button role="menuitem" onclick={screen} title="The whole primary display">Screen</button>
			<button role="menuitem" onclick={oneWindow} title="One window you pick">Window…</button>
			<button
				role="menuitem"
				onclick={region}
				title="Haruspex hides while the screen is taken, then you drag out the part to attach"
			>
				Region…
			</button>
		</div>
	{/if}
	{#if inBrowser}
		<input
			bind:this={fileInput}
			type="file"
			accept="image/*"
			multiple
			hidden
			onchange={(e) => chosen(e.currentTarget)}
		/>
		<button
			class="capture-btn"
			onclick={() => fileInput?.click()}
			{disabled}
			title="Attach pictures from this device"
			aria-label="Attach pictures"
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
					d="M21.44 11.05l-9.19 9.19a6 6 0 0 1-8.49-8.49l9.19-9.19a4 4 0 0 1 5.66 5.66l-9.2 9.19a2 2 0 0 1-2.83-2.83l8.49-8.48"
				></path>
			</svg>
		</button>
	{:else}
		<button
			class="capture-btn"
			onclick={() => (menuOpen = !menuOpen)}
			disabled={disabled || busy}
			{title}
			aria-label={label}
			aria-haspopup="menu"
			aria-expanded={menuOpen}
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
				<path d="M23 19a2 2 0 0 1-2 2H3a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h4l2-3h6l2 3h4a2 2 0 0 1 2 2z"
				></path>
				<circle cx="12" cy="13" r="4"></circle>
			</svg>
		</button>
	{/if}
</span>

<style>
	.capture {
		position: relative;
		display: flex;
		flex-shrink: 0;
	}

	.capture-btn {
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
		transition: all 0.15s;
	}

	.capture-btn:hover:not(:disabled) {
		color: var(--text-primary);
		border-color: var(--text-secondary);
	}

	.capture-btn:disabled {
		opacity: 0.4;
		cursor: default;
	}

	.capture-menu {
		position: absolute;
		bottom: calc(100% + 4px);
		left: 50%;
		transform: translateX(-50%);
		z-index: 10;
		display: flex;
		flex-direction: column;
		min-width: 110px;
		border: 1px solid var(--border);
		border-radius: 6px;
		background: var(--bg-secondary);
		overflow: hidden;
	}

	.capture-menu button {
		text-align: left;
		padding: 6px 10px;
		border: none;
		background: none;
		color: var(--text-primary);
		cursor: pointer;
		font-size: 0.85rem;
	}

	.capture-menu button + button {
		border-top: 1px solid var(--border);
	}

	.capture-menu button:hover {
		background: var(--bg-primary);
	}
</style>
