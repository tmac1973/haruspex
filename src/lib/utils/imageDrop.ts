/**
 * Svelte action that lets a composer accept dropped image files via Tauri's
 * NATIVE drag-drop event rather than the DOM `drop` event.
 *
 * Why native: with Tauri's native file-drop handler enabled (the default), the
 * webview can never navigate to a dropped file — Tauri intercepts the OS drop
 * before the webview sees it. Relying on the DOM `drop` event (which requires
 * disabling native handling) is fragile on WebKitGTK: an unprevented drop
 * navigates the window to the file:// URL and blanks the app. So we keep native
 * handling on and read the dropped file PATHS from `onDragDropEvent`.
 *
 * The native event is window-global, so each mounted composer hit-tests the
 * drop position against its own bounding rect and only the one under the cursor
 * attaches. Paths are read + resized by the `read_dropped_image` Rust command.
 *
 * Audio files (`AUDIO_DROP_RE`) go to `onAudio` as paths, for the composer to
 * put in the audio cache. A composer without it says it can't take them.
 *
 * A browser (Remote control) has no native drop and no paths: there the DOM
 * `drop` hands over the files, and the page reads the images itself, as it
 * does a pasted one. Audio can't come that way: it needs a path here.
 */

import { getCurrentWebview } from '@tauri-apps/api/webview';
import { invoke } from '@tauri-apps/api/core';
import { AUDIO_DROP_RE } from '#lib/audio/attached.ts';
import { showToast } from '#lib/stores/toasts.svelte.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import { imageFileToDataUrl } from '#lib/utils/image.ts';

const IMAGE_EXT_RE = /\.(png|jpe?g|gif|webp|bmp)$/i;

export interface ImageDropOptions {
	/** Called with resized image data URLs when image files are dropped on the node. */
	onImages: (dataUrls: string[]) => void;
	/** Called with the paths of dropped audio files. */
	onAudio?: (paths: string[]) => void;
	/** Called as a file drag enters/leaves the node's bounds (drives the highlight). */
	onDragChange?: (over: boolean) => void;
}

/** The DOM `drop` in a browser: images read in the page, audio turned away. */
function browserDropTarget(node: HTMLElement, options: ImageDropOptions) {
	let opts = options;
	const hasFiles = (e: DragEvent) => !!e.dataTransfer?.types.includes('Files');
	const over = (e: DragEvent) => {
		if (!hasFiles(e)) return;
		e.preventDefault();
		opts.onDragChange?.(true);
	};
	const leave = (e: DragEvent) => {
		if (e.relatedTarget instanceof Node && node.contains(e.relatedTarget)) return;
		opts.onDragChange?.(false);
	};
	const drop = (e: DragEvent) => {
		if (!hasFiles(e)) return;
		e.preventDefault();
		opts.onDragChange?.(false);
		const files = [...(e.dataTransfer?.files ?? [])];
		if (files.some((f) => AUDIO_DROP_RE.test(f.name))) {
			showToast('Attach audio on the computer Haruspex runs on.');
		}
		const images = files.filter((f) => f.type.startsWith('image/') || IMAGE_EXT_RE.test(f.name));
		void Promise.all(
			images.map((f) =>
				imageFileToDataUrl(f).catch((err: unknown) => {
					console.warn('Could not read the dropped image:', err);
					return null;
				})
			)
		).then((urls) => {
			const ok = urls.filter((u): u is string => !!u);
			if (ok.length) opts.onImages(ok);
		});
	};
	node.addEventListener('dragover', over);
	node.addEventListener('dragleave', leave);
	node.addEventListener('drop', drop);
	return {
		update(next: ImageDropOptions) {
			opts = next;
		},
		destroy() {
			node.removeEventListener('dragover', over);
			node.removeEventListener('dragleave', leave);
			node.removeEventListener('drop', drop);
		}
	};
}

export function imageDropTarget(node: HTMLElement, options: ImageDropOptions) {
	if (!isTauriRuntime()) return browserDropTarget(node, options);
	let opts = options;
	let unlisten: (() => void) | null = null;
	let disposed = false;

	/** Native drag positions are physical pixels; the DOM rect is CSS pixels. */
	function isOverNode(physX: number, physY: number): boolean {
		const dpr = window.devicePixelRatio || 1;
		const x = physX / dpr;
		const y = physY / dpr;
		const r = node.getBoundingClientRect();
		return x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
	}

	async function attach(paths: string[]) {
		const audio = paths.filter((p) => AUDIO_DROP_RE.test(p));
		if (audio.length && opts.onAudio) opts.onAudio(audio);
		else if (audio.length) showToast('Audio can be attached in Chat or the Code tab.');
		const images = paths.filter((p) => IMAGE_EXT_RE.test(p));
		if (!images.length) return;
		const urls: string[] = [];
		for (const path of images) {
			try {
				urls.push(await invoke<string>('read_dropped_image', { path }));
			} catch (e) {
				// The file name, not the path: a home directory names the user.
				console.error('read_dropped_image failed', path.split(/[\\/]/).pop(), e);
			}
		}
		if (urls.length) opts.onImages(urls);
	}

	// getCurrentWebview()/onDragDropEvent only exist inside the Tauri webview;
	// guard so browser dev mode (and tests) don't throw.
	try {
		void getCurrentWebview()
			.onDragDropEvent((event) => {
				if (disposed) return;
				const p = event.payload;
				if (p.type === 'over') {
					opts.onDragChange?.(isOverNode(p.position.x, p.position.y));
				} else if (p.type === 'leave') {
					opts.onDragChange?.(false);
				} else if (p.type === 'drop') {
					opts.onDragChange?.(false);
					if (isOverNode(p.position.x, p.position.y)) void attach(p.paths);
				}
			})
			.then((un) => {
				if (disposed) un();
				else unlisten = un;
			})
			.catch((e) => console.error('onDragDropEvent subscribe failed', e));
	} catch (e) {
		console.error('drag-drop unavailable', e);
	}

	return {
		update(next: ImageDropOptions) {
			opts = next;
		},
		destroy() {
			disposed = true;
			unlisten?.();
		}
	};
}
