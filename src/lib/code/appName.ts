/**
 * Names of App Toolchest apps. An app's name is part of its address and of
 * its container's name, so the server takes only some
 * (`packages/manager/src/apps/app-name.ts` there). It has the last word: this
 * is for a suggestion, and for saying what is wrong while the user types.
 */

const MAX = 32;
const PATTERN = /^[a-z][a-z0-9-]{1,30}[a-z0-9]$/;
const RESERVED = ['toolchest', 'localhost', 'www', 'api'];

/** A name for the app of the project called `project`; '' when nothing in it can be used. */
export function appNameFor(project: string): string {
	return (
		project
			// Letters without their accents.
			.normalize('NFKD')
			.replace(/\p{M}/gu, '')
			.toLowerCase()
			.replace(/[^a-z0-9]+/g, '-')
			.replace(/^[^a-z]+/, '')
			.slice(0, MAX)
			.replace(/-+$/, '')
	);
}

/** What is wrong with `name`, or null when it can be an app's. */
export function appNameProblem(name: string): string | null {
	if (name.length < 3 || name.length > MAX) return `Use 3 to ${MAX} characters.`;
	if (!PATTERN.test(name)) {
		return 'Use lowercase letters, digits and dashes, starting with a letter and not ending in a dash.';
	}
	if (RESERVED.includes(name) || name.endsWith('-preview')) {
		return 'App Toolchest keeps this name for itself.';
	}
	return null;
}
