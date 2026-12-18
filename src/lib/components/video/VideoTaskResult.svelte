<script lang="ts">
	/**
	 * What a finished render made, under its task card: the render playing in
	 * place (streamed from its folder by `media_http.rs`) with its check, Open
	 * and Show in folder. A browser plays it from the owner API's
	 * `/api/v1/task/<id>/file`, which serves only a finished render's own
	 * file, and has no Open or Show in folder: they act on the computer
	 * Haruspex runs on.
	 */
	import VideoFrame from '#lib/components/VideoFrame.svelte';
	import { cannotPlay, openMediaRoot } from '#lib/media/mediaRoot.ts';
	import { splitFilePath } from '#lib/editor/openFiles.ts';
	import { invoke } from '@tauri-apps/api/core';
	import { isTauriRuntime } from '#lib/ipc/transport.ts';
	import type { IpcCommand } from '#lib/ipc/commands.ts';
	import { errMessage } from '#lib/utils/error.ts';
	import { describeCheck } from '#lib/tasks/noticeText.ts';
	import { renderFileUrl, renderResult, type BackgroundTask } from '#lib/tasks/types.ts';

	let { task }: { task: BackgroundTask } = $props();

	const render = $derived(renderResult(task));
	let error = $state('');
	let playUrl = $state('');
	let playError = $state('');

	$effect(() => {
		const abs = render?.absPath;
		playUrl = '';
		playError = '';
		if (!abs) return;
		if (!isTauriRuntime()) {
			playUrl = renderFileUrl(task.id);
			return;
		}
		const [dir, name] = splitFilePath(abs);
		let release: (() => void) | null = null;
		let gone = false;
		void openMediaRoot(dir)
			.then(async (root) => {
				release = root.release;
				if (gone) return root.release();
				playUrl = await root.url(name);
			})
			.catch((e: unknown) => {
				if (!gone) playError = `Can't play it here: ${errMessage(e)}`;
			});
		return () => {
			gone = true;
			release?.();
		};
	});

	async function run(command: IpcCommand, args: Record<string, unknown>) {
		error = '';
		try {
			await invoke(command, args);
		} catch (e) {
			error = errMessage(e);
		}
	}
</script>

{#if render}
	{#if playUrl && !playError}
		<div class="player">
			<VideoFrame
				src={playUrl}
				title={render.path}
				onerror={() => (playError = cannotPlay(splitFilePath(render.absPath)[1]))}
			/>
		</div>
	{/if}
	{#if playError}<p class="detail">{playError}</p>{/if}
	<p class="detail" title={render.absPath}>
		{render.path}{render.check ? ` · ${describeCheck(render.check)}` : ''}
	</p>
	<!-- Open and Show in folder act on the computer Haruspex runs on. -->
	{#if isTauriRuntime()}
		<div class="actions">
			<button
				class="btn"
				type="button"
				onclick={() => run('task_open', { id: task.id, folder: false })}
			>
				Open
			</button>
			<button
				class="btn"
				type="button"
				onclick={() => run('task_open', { id: task.id, folder: true })}
			>
				Show in folder
			</button>
		</div>
	{/if}
{/if}
{#if error}<p class="detail bad">{error}</p>{/if}

<style>
	.player {
		max-width: 480px;
	}

	.actions {
		display: flex;
		gap: 8px;
	}

	.detail {
		margin: 0;
		font-size: 0.85em;
		color: var(--text-muted, #888);
	}

	.bad {
		color: var(--error, #c33);
	}
</style>
