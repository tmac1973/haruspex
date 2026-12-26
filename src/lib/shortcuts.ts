/**
 * The app's keyboard shortcuts, as the help window (F1) lists them. The
 * single source of truth: when a binding changes, change it here, and the
 * user guide's `shortcuts` page, which a test holds to this list
 * (src/lib/guide/pages.test.ts).
 */

export interface Shortcut {
	keys: string;
	action: string;
}
export interface ShortcutSection {
	title: string;
	items: Shortcut[];
}

export const SHORTCUTS: ShortcutSection[] = [
	{
		title: 'Global',
		items: [
			{ keys: 'F1', action: 'Show this shortcuts help' },
			{ keys: 'F2 (hold)', action: 'Push-to-talk — voice input, release to send' },
			{
				keys: 'Shift + F2',
				action: 'Constant listening — dictate into the chat box (toggle)'
			},
			{ keys: 'Ctrl + Shift + F2', action: 'Conversation — talk and hear the answers (toggle)' },
			{ keys: 'F3', action: 'Read the last reply aloud (toggle)' },
			{ keys: 'Ctrl / ⌘ + N', action: 'New conversation (Chat tab)' },
			{
				keys: 'Ctrl / ⌘ + 1–6',
				action:
					'Switch to the Home, Chat, Notebooks, Jobs, Shell or Code tab (Chat and Jobs only in lean mode)'
			},
			{ keys: 'Ctrl / ⌘ + + / −', action: 'Zoom the UI in / out' },
			{ keys: 'Ctrl / ⌘ + 0', action: 'Reset UI zoom' },
			{
				keys: 'Ctrl + Shift + I / ⌘ + ⌥ + I',
				action: 'Open the web inspector (devtools, dev builds)'
			}
		]
	},
	{
		title: 'Chat',
		items: [
			{ keys: 'Enter', action: 'Send message' },
			{ keys: 'Shift + Enter', action: 'New line' },
			{ keys: '↑ / ↓', action: 'Recall messages sent in this conversation' },
			{ keys: 'Esc', action: 'Stop generating' }
		]
	},
	{
		title: 'Shell tab',
		items: [
			{
				keys: 'F4',
				action: 'Submit recent shell commands & output to the assistant (no prompt)'
			},
			{ keys: 'Ctrl + Shift + A', action: 'Toggle the assistant sidebar' },
			{ keys: 'Ctrl + `', action: 'Switch focus: terminal ↔ assistant' },
			{ keys: 'Ctrl + Shift + C', action: 'Copy terminal selection' },
			{ keys: 'Ctrl + Shift + V', action: 'Paste into terminal' },
			{ keys: 'Enter', action: 'Send to assistant (Shift + Enter for new line)' },
			{ keys: '↑ / ↓', action: 'Recall questions asked in this tab' },
			{ keys: 'Esc', action: 'Stop the assistant' }
		]
	},
	{
		title: 'Code tab',
		items: [
			{ keys: 'Enter', action: 'Send; while the agent works, queue it as a steering message' },
			{ keys: 'Esc', action: 'Stop the agent' }
		]
	},
	{
		title: 'Editor windows',
		items: [
			{ keys: 'Ctrl / ⌘ + S', action: 'Save the file' },
			{ keys: 'Ctrl / ⌘ + W', action: 'Close the tab' },
			{ keys: 'Ctrl / ⌘ + F', action: 'Find and replace' },
			{ keys: 'Ctrl / ⌘ + G', action: 'Next match (Shift for previous)' },
			{ keys: 'Ctrl / ⌘ + ⌥ + G', action: 'Go to line' },
			{ keys: 'Ctrl / ⌘ + D', action: 'Add the next match to the selection' },
			{ keys: 'Ctrl / ⌘ + ⌥ + ↑ / ↓', action: 'Add a cursor above / below' },
			{ keys: '⌥ + ↑ / ↓', action: 'Move the line up / down (Shift copies it)' },
			{ keys: 'Ctrl / ⌘ + Shift + K', action: 'Delete the line' },
			{ keys: 'Ctrl / ⌘ + /', action: 'Comment or uncomment' },
			{ keys: 'Tab / Shift + Tab', action: 'Indent / outdent (Esc, then Tab, leaves the editor)' },
			{ keys: '↑ / ↓ or ← / →', action: 'Previous / next file in an editor window' }
		]
	},
	{
		title: 'Video transcript',
		items: [
			{ keys: 'Space', action: 'Play or pause the video' },
			{ keys: '← / →', action: 'Previous / next word' },
			{ keys: 'Shift + click', action: 'Select the words up to here' },
			{ keys: 'Delete', action: 'Cut the selected words' },
			{ keys: 'Enter', action: 'Replace the selected words' }
		]
	},
	{
		title: 'Dialogs',
		items: [{ keys: 'Esc', action: 'Close logs, the image viewer, or this help' }]
	},
	{
		title: 'Image viewer',
		items: [{ keys: '← / →', action: 'Previous / next picture, when there are several' }]
	}
];
