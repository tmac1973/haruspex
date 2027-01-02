// Presentation helpers for SearchStep: the icon and human label shown for
// each agent tool step, and what a spoken conversation calls it. Kept out of
// the .svelte component so they're unit-testable and so adding a tool is a
// one-line map entry, not a switch arm.

import { AGENT_CHECK_STEP } from '#lib/agent/steps.ts';
import { parseMcpToolName } from '#lib/agent/tools/_mcpNames.ts';

/** Tools whose query is shown quoted (`<prefix>: "<query>"`). */
const QUOTED_LABEL_PREFIX: Record<string, string> = {
	web_search: 'Searching',
	image_search: 'Searching images',
	search_code: 'Searching code'
};

/** Tool → label prefix for the rest (`<prefix>: <query>`). */
const STEP_LABEL_PREFIX: Record<string, string> = {
	fetch_url: 'Reading',
	research_url: 'Researching',
	fs_list_dir: 'Listing',
	fs_read_text: 'Reading',
	fs_read_pdf: 'Reading PDF',
	fs_read_pdf_pages: 'Rendering PDF pages',
	fs_read_docx: 'Reading docx',
	fs_read_xlsx: 'Reading xlsx',
	fs_read_image: 'Viewing image',
	fs_write_text: 'Writing',
	fs_write_document: 'Writing document',
	fs_write_spreadsheet: 'Writing spreadsheet',
	fs_write_slides: 'Writing slides',
	// The per-format writers they replaced, for steps in older conversations.
	fs_write_docx: 'Writing docx',
	fs_write_pdf: 'Writing pdf',
	fs_write_xlsx: 'Writing xlsx',
	fs_write_odt: 'Writing odt',
	fs_write_ods: 'Writing ods',
	fs_write_pptx: 'Writing pptx',
	fs_write_odp: 'Writing odp',
	fs_edit_text: 'Editing',
	fetch_url_images: 'Scanning page for images',
	fs_download_url: 'Downloading',
	check_3d: 'Checking 3D',
	draw_texture: 'Drawing texture',
	make_asset: 'Making',
	generate_3d_model: 'Making 3D model',
	rig_3d_model: 'Rigging',
	copy_skill_files: 'Copying from a skill',
	deploy_push: 'Pushing to the preview',
	todo_write: 'To-do list'
};

/** Human-readable label for a running/done tool step. */
export function stepLabel(toolName: string, query: string): string {
	if (toolName === AGENT_CHECK_STEP) return query;
	// An MCP tool's label names the tool and its server; its registered name
	// carries the server's id, which means nothing to a reader.
	const mcp = parseMcpToolName(toolName);
	if (mcp) return query && query !== toolName ? query : mcp.toolName;
	const quoted = QUOTED_LABEL_PREFIX[toolName];
	if (quoted) return `${quoted}: "${query}"`;
	const prefix = STEP_LABEL_PREFIX[toolName];
	return prefix ? `${prefix}: ${query}` : `${toolName}: ${query}`;
}

/** What a tool is doing, as a voice says it: never a path or a web address. */
const SPOKEN: Record<string, string> = {
	web_search: 'searching the web',
	image_search: 'searching for pictures',
	search_code: 'searching the code',
	code_grep: 'searching the code',
	code_glob: 'searching the code',
	fetch_url: 'reading a web page',
	research_url: 'reading a web page',
	fetch_url_images: 'looking for pictures on a web page',
	fs_list_dir: 'looking through a folder',
	fs_read_text: 'reading a file',
	fs_read_pdf: 'reading a PDF',
	fs_read_pdf_pages: 'looking at the pages of a PDF',
	fs_read_docx: 'reading a document',
	fs_read_xlsx: 'reading a spreadsheet',
	fs_read_image: 'looking at a picture',
	fs_write_text: 'writing a file',
	fs_write_document: 'writing a document',
	fs_write_spreadsheet: 'writing a spreadsheet',
	fs_write_slides: 'writing slides',
	fs_edit_text: 'editing a file',
	fs_download_url: 'downloading a file',
	check_3d: 'checking a 3D model',
	draw_texture: 'drawing a texture',
	make_asset: 'making an asset',
	generate_3d_model: 'making a 3D model',
	rig_3d_model: 'rigging a 3D model',
	copy_skill_files: 'copying files from a skill',
	deploy_push: 'pushing to the preview',
	todo_write: 'updating its to-do list',
	// Not above, but the ones that take long.
	run_command: 'running a command',
	run_python: 'running some Python',
	generate_image: 'making a picture',
	edit_image: 'editing a picture',
	upscale_image: 'enlarging a picture',
	generate_music: 'making music',
	edit_music: 'editing music',
	generate_speech: 'making speech',
	generate_video: 'making a video',
	video_render: 'rendering a video',
	video_transcribe: 'writing down what a video says',
	transcribe_audio: 'writing down a recording'
};

/** A query that is longer than this isn't read out. */
const SPOKEN_QUERY = 60;
/** What a path, a web address or `site:` has in it. */
const UNSPEAKABLE = /[/\\]|\w[.:]\w/;

/** What a running step is doing, in words to be heard ("searching the web for cats"), or null. */
export function spokenStep(toolName: string, query: string): string | null {
	const words = query.trim();
	const speakable = words !== '' && words.length <= SPOKEN_QUERY && !UNSPEAKABLE.test(words);
	if (toolName === AGENT_CHECK_STEP) {
		return speakable ? words[0].toLowerCase() + words.slice(1) : null;
	}
	if (parseMcpToolName(toolName)) return 'using a connected tool';
	const doing = SPOKEN[toolName] ?? null;
	if (!speakable || words === toolName) return doing;
	if (toolName === 'web_search') return `${doing} for ${words}`;
	return toolName === 'image_search' ? `searching for pictures of ${words}` : doing;
}

/** Emoji icon for a tool step. */
export function stepIcon(toolName: string): string {
	if (toolName === AGENT_CHECK_STEP) return '\u{1F504}'; // counterclockwise arrows
	if (toolName === 'web_search') return '\u{1F50D}'; // magnifying glass
	if (toolName === 'image_search') return '\u{1F5BC}️'; // framed picture
	if (toolName === 'research_url') return '\u{1F9D0}'; // face with monocle
	if (toolName === 'fs_download_url') return '\u{2B07}️'; // down arrow
	if (toolName === 'todo_write') return '\u{2611}️'; // ticked box
	if (toolName.startsWith('fs_write')) return '\u{1F4DD}'; // memo
	if (toolName.startsWith('fs_list')) return '\u{1F4C2}'; // open folder
	if (toolName.startsWith('fs_edit')) return '✏️'; // pencil
	return '\u{1F4C4}'; // generic document
}
