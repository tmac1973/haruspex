<!-- A section that throws while it draws, for SettingsPanel.broken.test.ts:
     two names alike repeat an each key, as a real section's did in #2125. -->
<script module lang="ts">
	export const list = $state({ names: ['twin', 'twin'] });
</script>

<section class="settings-section">
	{#each list.names as name (name)}
		<p>{name}</p>
	{/each}
</section>
