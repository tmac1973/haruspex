/**
 * Reading `/haruspex <verb> [notes]` out of an issue comment, and the hidden
 * markers Haruspex puts in its own comments. Every comment Haruspex posts
 * carries an HTML comment starting `<!-- haruspex`, so a poll can tell its
 * own claims and results from the owner's triggers, even when one quotes a
 * trigger back.
 */

/** In every comment Haruspex posts. */
export const MARKER = '<!-- haruspex -->';
const MARKER_PREFIX = '<!-- haruspex';

const CLAIM_RE = /<!-- haruspex claim:(\d+) nonce:([\w-]+) -->/;
const POST_RE = /<!-- haruspex post:([\w-]+) -->/;
const TRIGGER_RE = /^\/haruspex(?=\s|$)/i;
const FENCE_RE = /^(`{3,}|~{3,})/;

/** Marks a "picked up" comment: which trigger it claims, and which computer's run posted it. */
export function claimMarker(commentId: number, nonce: string): string {
	return `<!-- haruspex claim:${commentId} nonce:${nonce} -->`;
}

/** Marks a result comment, so a retried post can find the one that landed. */
export function postMarker(nonce: string): string {
	return `<!-- haruspex post:${nonce} -->`;
}

export function parseClaim(body: string): { commentId: number; nonce: string } | null {
	const m = CLAIM_RE.exec(body);
	return m ? { commentId: Number(m[1]), nonce: m[2] } : null;
}

export function parsePost(body: string): string | null {
	return POST_RE.exec(body)?.[1] ?? null;
}

/** One of Haruspex's own comments. These are never triggers. */
export function isHaruspexComment(body: string): boolean {
	return body.includes(MARKER_PREFIX);
}

export interface Trigger {
	/** The word after `/haruspex`, lowercased; `''` when there is none. */
	verb: string;
	/** The rest of the trigger line and the rest of the comment, trimmed. */
	notes: string;
}

/**
 * The comment's trigger: the first line that starts with `/haruspex`
 * (any case, after trimming) outside a fenced code block and a `>` quote.
 * Null when there is none, or when the comment is one of Haruspex's own.
 */
export function parseTrigger(body: string): Trigger | null {
	if (isHaruspexComment(body)) return null;
	const lines = body.split(/\r?\n/);
	let fence: string | null = null;
	for (let i = 0; i < lines.length; i++) {
		const line = lines[i].trim();
		const open = FENCE_RE.exec(line)?.[1];
		if (fence) {
			if (open && open[0] === fence[0] && open.length >= fence.length) fence = null;
			continue;
		}
		if (open) {
			fence = open;
			continue;
		}
		if (line.startsWith('>') || !TRIGGER_RE.test(line)) continue;
		const rest = line.slice('/haruspex'.length).trim();
		const word = rest.split(/\s+/)[0];
		const sameLine = rest.slice(word.length).trim();
		const others = [...lines.slice(0, i), ...lines.slice(i + 1)].join('\n');
		const notes = [sameLine, others.trim()].filter((p) => p !== '').join('\n\n');
		return { verb: word.toLowerCase(), notes };
	}
	return null;
}
