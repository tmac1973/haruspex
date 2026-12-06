/**
 * Whether a user-role message is a subtask notification, not something the
 * user typed. Saved threads from before subtasks ran in `haruspex-core` hold
 * them. Matched on the fixed opening line.
 */
export function isSubtaskNotification(text: string): boolean {
	return /^(A subtask you started in the background has finished\.|\d+ subtasks you started in the background have finished\.)/.test(
		text
	);
}
