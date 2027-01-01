<script lang="ts">
	/**
	 * An email's HTML in a sandboxed frame: no script runs, nothing loads from
	 * the web (see `emailHtml.ts`), and a link opens in the user's browser.
	 * Links ask for a new window: the app hands that to the browser
	 * (`open_new_windows_in_browser` in Rust), and a browser opens a tab. Not
	 * a click listener: WebKitGTK runs none in a frame without scripts, so the
	 * link's page would load here instead. `pictures` holds the web pictures Rust fetched for
	 * "Show pictures". The frame grows to its content; its box scrolls.
	 */
	import { prepareEmailHtml } from '#lib/home/emailHtml.ts';

	let { html, pictures }: { html: string; pictures?: Record<string, string> } = $props();

	const doc = $derived(prepareEmailHtml(html, pictures));
	let frame = $state<HTMLIFrameElement>();
	let height = $state(200);

	function loaded() {
		// Same origin without scripts: the parent may read; the message can't act.
		const inner = frame?.contentDocument;
		if (!inner) return;
		// The root's own box, not scrollHeight, which is never less than the frame.
		height = Math.max(Math.ceil(inner.documentElement.getBoundingClientRect().height), 40);
	}
</script>

<div class="box">
	<iframe
		bind:this={frame}
		title="Message"
		sandbox="allow-same-origin allow-popups allow-popups-to-escape-sandbox"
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
