/** The files of a transition set, which core draws (`image_ops/texture/`). */

/** A transition set's files: the sheet at `path`, and its JSON map beside it. */
export function transitionFiles(path: string): [string, string] {
	const slash = Math.max(path.lastIndexOf('/'), path.lastIndexOf('\\'));
	const dot = path.lastIndexOf('.');
	const stem = dot > slash ? path.slice(0, dot) : path;
	return [path, `${stem}.json`];
}
