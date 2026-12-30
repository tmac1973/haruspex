<script lang="ts">
	/**
	 * The question whether to trust App Toolchest's own certificate, by its
	 * fingerprint. Nothing is saved or sent to it before the answer.
	 */
	import type { AppToolchestCertificate } from '#lib/ipc/gen/AppToolchestCertificate.ts';

	interface Props {
		certificate: AppToolchestCertificate;
		/** The server's own pages, `https://host:port`. */
		address: string;
	}
	let { certificate, address }: Props = $props();
</script>

{#if certificate.replaces}
	<p class="help">Trusted before:</p>
	<code>{certificate.replaces}</code>
	<p class="help">Offered now:</p>
{:else}
	<p class="help">This server uses its own certificate, with this SHA-256 fingerprint:</p>
{/if}
<code>{certificate.fingerprint}</code>
<p
	class="help"
	title="Look on the server's own computer: whoever can replace the certificate can replace that page too."
>
	Trust it only if App Toolchest shows the same one, on its
	<a href="{address}/certificate" target="_blank" rel="noreferrer">certificate page</a>
	or at the end of its installer's output.
</p>

<style>
	code {
		display: block;
		margin-top: 4px;
		font-size: 0.8rem;
		overflow-wrap: anywhere;
	}

	.help {
		margin: 8px 0 0;
		font-size: 0.85rem;
		color: var(--text-secondary);
	}
</style>
