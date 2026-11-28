/**
 * Svelte action that moves its node to the end of `document.body`, and
 * removes it from there when the node is destroyed. For a dialog opened
 * from inside a form row: left where it is, it would sit inside that row's
 * `<label>` (whose clicks go to the labelled control) or a wrapper's `title`
 * (whose tooltip would cover the dialog).
 *
 * ```svelte
 * <div use:portal>…</div>
 * ```
 */
export function portal(node: HTMLElement) {
	document.body.appendChild(node);
	return {
		destroy() {
			node.remove();
		}
	};
}
