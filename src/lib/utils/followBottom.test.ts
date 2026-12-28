import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { BottomFollower } from './followBottom.svelte.ts';

/** The observers made since the test began. */
let observers: { seen: Set<Element>; tell: (...targets: Element[]) => void }[];

beforeEach(() => {
	observers = [];
	vi.stubGlobal(
		'ResizeObserver',
		class {
			seen = new Set<Element>();
			constructor(private readonly told: (entries: { target: Element }[]) => void) {
				observers.push(this);
			}
			observe = (el: Element) => this.seen.add(el);
			unobserve = (el: Element) => this.seen.delete(el);
			disconnect = () => this.seen.clear();
			tell = (...targets: Element[]) => this.told(targets.map((target) => ({ target })));
		}
	);
	vi.stubGlobal('requestAnimationFrame', (run: () => void) => queueMicrotask(run));
});
afterEach(() => vi.unstubAllGlobals());

const settle = () => new Promise<void>((r) => setTimeout(r));

/** A followed transcript with one child, `content` px tall in a 100 px window. */
function transcript(content: number) {
	const node = document.createElement('div');
	const child = node.appendChild(document.createElement('div'));
	let top = 0;
	Object.defineProperties(node, {
		clientHeight: { value: 100 },
		scrollHeight: { get: () => content },
		scrollTop: {
			get: () => top,
			set: (to: number) => (top = Math.max(0, Math.min(to, content - 100)))
		}
	});
	Object.defineProperty(child, 'offsetHeight', { get: () => content });
	const follow = new BottomFollower();
	const detach = follow.attach(node);
	return {
		node,
		child,
		follow,
		detach,
		/** The content's height changes, and the browser keeps the position within it. */
		size(to: number) {
			content = to;
			node.scrollTop = top;
		},
		/** The browser has laid the page out. */
		laidOut: () => observers[0].tell(child),
		scrolled: () => node.dispatchEvent(new Event('scroll')),
		/** The reader moves it to `to`. */
		scroll(to: number) {
			node.scrollTop = to;
			node.dispatchEvent(new Event('scroll'));
		}
	};
}

describe('BottomFollower', () => {
	it('starts at the bottom, and stays there as the transcript grows', () => {
		const t = transcript(500);
		expect(t.node.scrollTop).toBe(400);
		t.size(800);
		t.laidOut();
		expect(t.node.scrollTop).toBe(700);
	});

	it('watches what is added, and lets go of what is taken out', async () => {
		const t = transcript(500);
		const added = t.node.appendChild(document.createElement('div'));
		await settle();
		expect(observers[0].seen).toEqual(new Set([t.node, t.child, added]));
		added.remove();
		observers[0].tell(added);
		expect(observers[0].seen).toEqual(new Set([t.node, t.child]));
		t.detach();
		expect(observers[0].seen.size).toBe(0);
	});

	it('stops once the reader scrolls up, and resumes at the bottom', () => {
		const t = transcript(500);
		t.scroll(100);
		expect(t.follow.following).toBe(false);
		t.size(800);
		t.laidOut();
		expect(t.node.scrollTop).toBe(100);

		t.scroll(680);
		expect(t.follow.following).toBe(true);
		t.size(900);
		t.laidOut();
		expect(t.node.scrollTop).toBe(800);
	});

	it('stops at the first few pixels up', () => {
		const t = transcript(500);
		t.scroll(390);
		expect(t.follow.following).toBe(false);
	});

	it('stops on an upward wheel, before it has scrolled', () => {
		const t = transcript(500);
		t.node.dispatchEvent(new WheelEvent('wheel', { deltaY: -40 }));
		expect(t.follow.following).toBe(false);
	});

	it('takes no notice of an upward wheel while there is nothing above', () => {
		const t = transcript(80);
		t.node.dispatchEvent(new WheelEvent('wheel', { deltaY: -40 }));
		t.size(500);
		t.laidOut();
		expect(t.node.scrollTop).toBe(400);
	});

	it('goes on when more came before the scroll event of its own move', () => {
		const t = transcript(500);
		t.size(800);
		t.scrolled();
		expect(t.follow.following).toBe(true);
	});

	// WebKit: a step's row is a pixel shorter once it is done, and the next
	// step came before the event for the move that made.
	it('goes on when a line got shorter and the next one came at once', () => {
		const t = transcript(500);
		t.size(499);
		expect(t.node.scrollTop).toBe(399);
		t.size(527);
		t.scrolled();
		expect(t.follow.following).toBe(true);
		t.laidOut();
		expect(t.node.scrollTop).toBe(427);
	});

	it('stays with what a click opened, and resumes once it is closed', async () => {
		const t = transcript(500);
		t.child.addEventListener('click', (e) => {
			e.stopPropagation();
			t.size(900);
		});
		t.child.click();
		await settle();
		t.laidOut();
		expect(t.node.scrollTop).toBe(400);
		expect(t.follow.following).toBe(false);

		t.child.addEventListener('click', () => t.size(500));
		t.child.click();
		await settle();
		expect(t.follow.following).toBe(true);
	});

	it('goes on after a click that opens nothing', async () => {
		const t = transcript(500);
		t.child.click();
		await settle();
		expect(t.follow.following).toBe(true);
	});
});
