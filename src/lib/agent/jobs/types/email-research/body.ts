/** A request's subject as Home's card shows it. */

/** The subject without the trigger phrase, or "Re:", and the separators left around it. */
export function stripPhrase(subject: string, phrase: string): string {
	let s = subject.trim();
	const p = phrase.trim();
	if (p) {
		const at = s.toLowerCase().indexOf(p.toLowerCase());
		if (at >= 0) s = s.slice(0, at) + ' ' + s.slice(at + p.length);
	}
	s = s.replace(/^(\s*(re|fwd?)\s*:\s*)+/i, '');
	return s
		.replace(/\s{2,}/g, ' ')
		.replace(/^[\s:–—-]+|[\s:–—-]+$/g, '')
		.trim();
}
