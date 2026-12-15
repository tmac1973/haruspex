import type { CodeSessionView } from '#lib/code/sessionView.ts';
import { activeBackgroundSubtasks } from '#lib/stores/code/coreSubtasks.ts';

/**
 * What closing `view` would stop, as the close prompt's line, or null when
 * nothing runs in the background. Only a session of this computer's stops
 * its subtasks when it closes; another computer's carries on there.
 */
export function closeWarning(
	view: Pick<CodeSessionView, 'background' | 'searchSteps' | 'messageSteps' | 'stopSubtask'>
): string | null {
	const parts: string[] = [];
	if (view.background.some((p) => p.running)) parts.push('its background processes');
	const subtasks = view.stopSubtask ? activeBackgroundSubtasks(view).length : 0;
	if (subtasks === 1) parts.push('a background subtask');
	else if (subtasks > 1) parts.push(`${subtasks} background subtasks`);
	return parts.length ? `Closing it stops ${parts.join(' and ')}.` : null;
}
