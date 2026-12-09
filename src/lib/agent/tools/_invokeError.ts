/**
 * A failed call's words for the model, kept apart from `_helpers.ts` so the
 * office builder Node runs (`#lib/office/build.ts`) can use them.
 */
import { errMessage } from '#lib/utils/error.ts';

/** What Rust says when a path leaves the folder the file tools are confined to. */
const OUTSIDE_FOLDER = 'path escapes working directory';

/**
 * The model's next step after `OUTSIDE_FOLDER`. On its own the error left a
 * model to try relative paths and Python before telling the user anything
 * (#687): it is a boundary, so say so, and say what the user can do about it.
 * A job has no user to tell, and a model there looped on putting its own
 * probe scripts and logs in /tmp (#1116), so it says where those go too: the
 * scratch folder (`scratch.ts`).
 */
const OUTSIDE_FOLDER_HINT =
	'File tools only reach the working directory and what is inside it, so another spelling of the path will not get there either. ' +
	"A file of your own, such as a probe script, a command's captured output or a commit message, goes in the scratch folder your instructions name, by its absolute path: leave it there, the app clears it. " +
	"For a file of the user's, tell the user: they can copy the file into the working directory, or choose a folder that contains it (in Chat, the folder icon in the chat box; in the Code tab, a session on that folder). " +
	'In a job run, with no one to ask, carry on without it.';

/**
 * `<command> failed: <reason>`, with the next step when the path left the
 * folder. Pulls `e.message` when available so DOMException / Error instances
 * surface a clean string instead of `[object Object]`.
 */
export function invokeFailure(command: string, e: unknown): string {
	const reason = errMessage(e);
	const hint = reason.includes(OUTSIDE_FOLDER) ? `. ${OUTSIDE_FOLDER_HINT}` : '';
	return `${command} failed: ${reason}${hint}`;
}
