/**
 * The Web preview helper: `show_preview` (`#lib/agent/tools/show-preview.ts`)
 * and the tools that look at its window (`#lib/agent/tools/preview.ts`).
 */
import { registerHelper } from '#lib/helpers/registry.ts';

registerHelper({
	id: 'preview',
	label: 'Web preview',
	summary: 'Opens web pages the agent writes in a preview window.',
	tooltip:
		"Serves the session folder on this computer only and reloads the window when the page's files change. The agent can take a picture of the window, read the page and its console, and click, type and scroll in it.",
	tools: ['show_preview', 'preview_screenshot', 'preview_console', 'preview_read', 'preview_act'],
	writes: false,
	defaultOn: true,
	prompt:
		"- show_preview — open an .html file from the project in a preview window the user sees; it reloads when the page's files change. Returns the page's address.\n" +
		'- preview_screenshot — look at the page in that window, as the user sees it, after it loads.\n' +
		"- preview_console — read what the page logged since it last loaded: errors, warnings and files that didn't load.\n" +
		'- preview_read — read the page as text, with a ref like [e3] on each link and control.\n' +
		'- preview_act — click, type, press a key, pick an option or scroll, by ref; the user sees it happen.'
});
