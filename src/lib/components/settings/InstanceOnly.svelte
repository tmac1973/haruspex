<script lang="ts">
	/**
	 * Settings the whole server shares, inside a section a user may otherwise
	 * change: off for a user who has only their own settings
	 * (`personalSettingsOnly`).
	 */
	import type { Snippet } from 'svelte';
	import { personalSettingsOnly } from '#lib/stores/sessionRole.svelte.ts';

	let { children }: { children: Snippet } = $props();
	const off = $derived(personalSettingsOnly());
</script>

<fieldset
	class="instance-only"
	disabled={off}
	title={off ? 'Only an admin can change this: it applies to everyone on this server.' : undefined}
>
	{@render children()}
</fieldset>

<style>
	.instance-only {
		border: 0;
		margin: 0;
		padding: 0;
		min-width: 0;
	}

	.instance-only:disabled {
		opacity: 0.5;
	}
</style>
