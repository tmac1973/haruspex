/**
 * What a Code session is named from. Core does the naming once the session's
 * first real turn ends (`haruspex-core`'s `code::session_title`), so a session
 * started from a page that closed still gets a name; the page only says what
 * to name it from (`CodeSendTurnRequest.nameFrom`).
 */

/** True when a message is a slash command (`/init`), which never names a session as typed. */
export function isSlashCommand(text: string): boolean {
	return text.trim().startsWith('/');
}

/**
 * What a session is named from when its first turn runs a skill (`/init`,
 * `/review the diff`): the skill, and whatever was typed after the command.
 */
export function skillNamingText(skill: string, typed: string): string {
	const rest = typed.trim().replace(/^\/\S*\s*/, '');
	return rest ? `Run the ${skill} skill: ${rest}` : `Run the ${skill} skill`;
}
