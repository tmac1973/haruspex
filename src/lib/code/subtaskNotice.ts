/** The fixed opening of a notification turn for finished background subtasks. */
export function subtaskNotificationHead(count: number): string {
	return count === 1
		? 'A subtask you started in the background has finished.'
		: `${count} subtasks you started in the background have finished.`;
}

/** The notification turn's text for the results core sent (`SubtaskCard.notice`). */
export function buildSubtaskNotification(notices: string[]): string {
	return [subtaskNotificationHead(notices.length), ...notices.map((n) => `\n${n}`)].join('\n');
}

/**
 * Whether a user-role message is a subtask notification, not something the
 * user typed. Matched on the fixed opening line, so saved threads work too.
 */
export function isSubtaskNotification(text: string): boolean {
	return /^(A subtask you started in the background has finished\.|\d+ subtasks you started in the background have finished\.)/.test(
		text
	);
}
