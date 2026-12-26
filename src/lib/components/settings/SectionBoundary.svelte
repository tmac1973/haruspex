<script lang="ts">
	/**
	 * Keeps a section that throws while it draws from taking the rest of
	 * Settings with it: its place says what went wrong instead (#2125).
	 */
	import type { Snippet } from 'svelte';
	import ReportIssueButton from '#lib/components/ReportIssueButton.svelte';
	import { debugLog } from '#lib/reportLogs.ts';

	/** `name` is the section's path in Settings: "General", "Integrations → Email". */
	let { name, children }: { name: string; children: Snippet } = $props();

	const where = $derived(`Settings → ${name}`);

	/** In the app this is what `handleError` made of the error, not an `Error`. */
	function messageOf(error: unknown): string {
		const message = (error as { message?: unknown } | null)?.message;
		return typeof message === 'string' ? message : String(error);
	}
</script>

<svelte:boundary onerror={(error) => console.error(`${where} can't be shown: ${messageOf(error)}`)}>
	{@render children()}

	{#snippet failed(error, reset)}
		<section class="settings-section">
			<div class="error-box" role="alert">
				<strong>This section can't be shown.</strong>
				<p>{messageOf(error)}</p>
			</div>
			<div class="actions">
				<button class="btn btn-small" onclick={reset}>Try again</button>
				<ReportIssueButton
					{where}
					error={messageOf(error)}
					log={debugLog('console.error')}
					logTitle="Errors in the debug log"
				/>
			</div>
		</section>
	{/snippet}
</svelte:boundary>

<style>
	.error-box p {
		margin: 4px 0 0;
		overflow-wrap: anywhere;
	}

	.actions {
		display: flex;
		align-items: center;
		gap: 8px;
		margin-top: 10px;
	}
</style>
