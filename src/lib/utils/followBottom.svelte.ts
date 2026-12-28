// Within this many pixels of the bottom counts as at the bottom.
const SLACK = 48;

/** How far down `node` scrolls. */
const lowest = (node: HTMLElement) => node.scrollHeight - node.clientHeight;

/** Whether a scroller between `target` and `outer` takes an upward wheel itself. */
function innerScrollerTakes(target: EventTarget | null, outer: HTMLElement): boolean {
	for (let el = target as HTMLElement | null; el && el !== outer; el = el.parentElement) {
		if (el.scrollTop > 0 && el.scrollHeight > el.clientHeight) return true;
	}
	return false;
}

/** The child of `outer` that `target` is in, or null when it is in none. */
function childWith(target: EventTarget | null, outer: HTMLElement): HTMLElement | null {
	let el = target as HTMLElement | null;
	while (el && el.parentElement !== outer) el = el.parentElement;
	return el;
}

/**
 * Keeps a scrolling transcript at its newest line, whatever makes it longer:
 *
 *   const follow = new BottomFollower();
 *   <div {@attach follow.attach}>
 *
 * It watches the height of what is inside rather than being told what can
 * grow, since a list of that always misses something (tool steps, the bar a
 * paused turn asks with). It stops the moment the reader scrolls up, or opens
 * something that no longer fits, and resumes once they are back at the bottom.
 */
export class BottomFollower {
	following = $state(true);
	#node: HTMLElement | null = null;
	/** Where it was, and how far down it went, when last looked at. */
	#top = 0;
	#lowest = 0;

	attach = (node: HTMLElement) => {
		this.#node = node;
		this.resume();

		// Called after layout and before paint, so reading the height is free.
		const sizes = new ResizeObserver((entries) => {
			for (const { target } of entries) {
				if (target !== node && target.parentElement !== node) sizes.unobserve(target);
			}
			if (this.following) this.#pin();
		});
		// Its own height too: a message box that grows takes from it.
		sizes.observe(node);
		for (const child of node.children) sizes.observe(child);
		const children = new MutationObserver((records) => {
			for (const { addedNodes } of records) {
				for (const added of addedNodes) if (added instanceof Element) sizes.observe(added);
			}
		});
		children.observe(node, { childList: true });

		const onScroll = () => {
			const top = node.scrollTop;
			const end = lowest(node);
			if (top >= this.#top) {
				if (end - top < SLACK) this.following = true;
			} else if (end === this.#lowest && end - top > 1) {
				// Only the reader moves it up while its height stays the same. When
				// that changed, a line that got shorter may have moved it before the
				// next one came, all since the last pin.
				this.following = false;
			}
			this.#look();
		};
		// Before the scroll it causes, which the next pin could take back.
		const onWheel = (e: WheelEvent) => {
			if (e.deltaY >= 0 || node.scrollTop <= 0) return;
			if (!innerScrollerTakes(e.target, node)) this.following = false;
		};
		const onClick = (e: MouseEvent) => {
			const child = childWith(e.target, node);
			if (!child) return;
			const height = child.offsetHeight;
			// The next frame has what the click opened or closed, not yet pinned.
			requestAnimationFrame(() => {
				if (child.parentElement !== node || child.offsetHeight === height) return;
				this.following = lowest(node) - node.scrollTop < SLACK;
			});
		};
		node.addEventListener('scroll', onScroll);
		node.addEventListener('wheel', onWheel, { passive: true });
		// On the way down: a step keeps its clicks to itself.
		node.addEventListener('click', onClick, true);

		return () => {
			sizes.disconnect();
			children.disconnect();
			node.removeEventListener('scroll', onScroll);
			node.removeEventListener('wheel', onWheel);
			node.removeEventListener('click', onClick, true);
			if (this.#node === node) this.#node = null;
		};
	};

	/** Go to the newest line, and follow it from there. */
	resume() {
		this.following = true;
		this.#pin();
	}

	/** Resume when the user's own message is added. Call it as the component is set up. */
	resumeOnSend(messages: () => readonly { role: string }[]) {
		let seen = 0;
		$effect(() => {
			const now = messages();
			if (now.length > seen && now[now.length - 1].role === 'user') this.resume();
			seen = now.length;
		});
	}

	#pin() {
		if (!this.#node) return;
		this.#node.scrollTop = this.#node.scrollHeight;
		this.#look();
	}

	#look() {
		if (!this.#node) return;
		this.#top = this.#node.scrollTop;
		this.#lowest = lowest(this.#node);
	}
}
