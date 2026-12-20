<script lang="ts">
	/**
	 * An email's HTML in a sandboxed frame: no script runs, nothing loads from
	 * the web (see `emailHtml.ts`), and a click on a link opens it in the
	 * user's browser. `pictures` holds the web pictures Rust fetched for
	 * "Show pictures". The frame grows to its content; its box scrolls.
	 */
	import { linkTarget, prepareEmailHtml } from '#lib/home/emailHtml.ts';
	import { openInBrowser } from '#lib/utils/openInBrowser.ts';

	let { html, pictures }: { html: string; pictures?: Record<string, string> } = $props();

	const doc = $derived(prepareEmailHtml(html, pictures));
	let frame = $state<HTMLIFrameElement>();
	let height = $state(200);

	function loaded() {
		// Same origin without scripts: the parent may read and listen; the message can't act.
		const inner = frame?.contentDocument;
		if (!inner) return;
		// The root's own box, not scrollHeight, which is never less than the frame.
		height = Math.max(Math.ceil(inner.documentElement.getBoundingClientRect().height), 40);
		inner.addEventListener('click', (e) => {
			const url = linkTarget(e.target);
			if (!(e.target as Element | null)?.closest?.('a')) return;
			e.preventDefault();
			if (url) void openInBrowser(url);
		});
	}
</script>

<div class="box">
	<iframe
		bind:this={frame}
		title="Message"
		sandbox="allow-same-origin"
		srcdoc={doc}
		style:height={`${height}px`}
		onload={loaded}
	></iframe>
</div>

<style>
	.box {
		max-height: 60vh;
		overflow-y: auto;
		border-radius: 4px;
		background: #fff;
	}

	iframe {
		display: block;
		width: 100%;
		border: none;
	}
</style>
