import type { BackendOverride } from '#lib/api.ts';
import type { ToolRegistration } from '#lib/agent/tools/types.ts';
import { getSettings } from '#lib/stores/settings.ts';
import { isMcpToolAllowed } from '#lib/agent/tools/_mcpNames.ts';
import { pythonRuntimeMissing } from '#lib/sandbox/availability.ts';
import { CODE_TAB_ONLY, isCodeWriteTool } from '#lib/agent/tools/_codeTabProfile.ts';
import { shellPlatformSupported } from '#lib/shell/platformSupport.ts';
import { getTasks } from '#lib/tasks/store.svelte.ts';
import { helperForTool, type HelperDef } from '#lib/helpers/registry.ts';
import { delegate3dConfig } from '#lib/helpers/three/delegateConfig.ts';
import type { SessionHelperConfig } from '#lib/code/db.ts';

/**
 * Settings → Chat has the Python sandbox on and its runtime is there: the
 * terms `run_python` is offered on, for any text that names it.
 */
export function sandboxOn(): boolean {
	return getSettings().sandboxEnabled && !pythonRuntimeMissing();
}

/**
 * Settings → General → Notebooks tab is on, and lean mode (which hides the
 * tab) is off: the terms the notebook tools, and anything that names a
 * notebook, are offered on.
 */
export function notebooksOn(): boolean {
	return getSettings().notebooksTab && !getSettings().leanMode;
}

/** Settings → Feedback → Model feedback on tools. */
export function feedbackOn(): boolean {
	return getSettings().agentFeedbackEnabled === true;
}

/** The tools that make a picture in Chat, offered and saved alike. */
export const IMAGE_TOOLS: ReadonlySet<string> = new Set([
	'generate_image',
	'edit_image',
	'upscale_image'
]);

/** The tools that make a song, offered and saved alike. */
export const SONG_TOOLS: ReadonlySet<string> = new Set(['generate_music', 'edit_music']);

/** The tools that write what they make into the folder when given a `path`. */
export const SAVING_TOOLS: ReadonlySet<string> = new Set([
	...IMAGE_TOOLS,
	...SONG_TOOLS,
	'generate_video',
	'upscale_video',
	'generate_speech'
]);

/** Read-only filesystem tools exposed to the plain Shell-tab assistant. */
export const SHELL_FS_READS: ReadonlySet<string> = new Set([
	'fs_read_text',
	'fs_list_dir',
	'fs_read_pdf'
]);

/** Lean core Code-tab toolset: read/write/edit/bash + ls/grep/find + web research. */
export const CODE_TOOLS: ReadonlySet<string> = new Set([
	'fs_read_text',
	'fs_list_dir',
	'fs_edit_text',
	'fs_write_text',
	'code_grep',
	'code_glob',
	'run_command',
	'web_search',
	'research_url'
]);

/** Document writers offered in the Code tab (deferred under the documents family). */
export const CODE_DOCUMENT_TOOLS: ReadonlySet<string> = new Set([
	'fs_write_document',
	'fs_write_spreadsheet',
	'fs_write_slides'
]);

/** `fs`-category tools that should only ever appear in Code mode. */
export const CODE_ONLY_FS: ReadonlySet<string> = new Set(['code_grep', 'code_glob']);

/** Interactive PTY-control tools offered only in Shell Code mode. */
export const SHELL_INTERACTIVE_TOOLS: ReadonlySet<string> = new Set([
	'shell_read',
	'shell_input',
	'shell_interrupt',
	'shell_snapshot'
]);

/** Job-owned structured-output categories exposed only via explicit allowlist. */
const ALLOWLIST_ONLY_CATEGORIES: ReadonlySet<string> = new Set([
	'audit',
	'planning',
	'coding',
	'memory',
	'job'
]);

/** Categories always excluded from delegated subtasks. */
const SUBTASK_EXCLUDED_CATEGORIES: ReadonlySet<string> = new Set([
	'speech',
	'video-gen',
	'video',
	'interaction',
	'desktop',
	'camera',
	'job-proposal',
	'mcp'
]);

/** Tool names always excluded from delegated subtasks. */
const SUBTASK_EXCLUDED_NAMES: ReadonlySet<string> = new Set([
	'delegate',
	'delegate_3d',
	'make_asset',
	'save_generated'
]);

export interface ToolFilterOpts {
	hasWorkingDir: boolean;
	interactive: boolean;
	deepResearch: boolean;
	visionSupported: boolean;
	shellMode: boolean;
	codeMode: boolean;
	codeReadOnly: boolean;
	codeRemote: boolean;
	helpers: Set<string>;
	helperConfig: SessionHelperConfig | null;
	mcpServers: Set<string>;
	subtask: boolean;
	subtaskHelpers: Set<string>;
	hasEmail: boolean;
	sandboxEnabled: boolean;
	memoryWritable: boolean;
	hasCalendar: boolean;
	hasContacts: boolean;
	screenCapture: boolean;
	cameras: boolean;
	notebooks: boolean;
	imageGeneration: boolean;
	musicGeneration: boolean;
	videoGeneration: boolean;
	videoTools: boolean;
	sendableEmail: boolean;
	taskOwner?: string;
	lean: boolean;
	leanFileWrites: boolean;
}

export interface ToolSchemaOpts {
	hasWorkingDir: boolean;
	deepResearch?: boolean;
	visionSupported?: boolean;
	shellMode?: boolean;
	codeMode?: boolean;
	codeReadOnly?: boolean;
	codeRemote?: boolean;
	codeHelpers?: string[] | null;
	codeHelperConfig?: SessionHelperConfig | null;
	codeMcpServers?: string[] | null;
	subtask?: boolean;
	subtaskHelpers?: string[];
	interactive?: boolean;
	toolAllowlist?: Iterable<string>;
	skillNames?: string[];
	skillFileNames?: string[];
	harnessFeedback?: boolean;
	hasSkills?: boolean;
	taskOwner?: string;
	backend?: BackendOverride | null;
}

/** A Chat turn with someone at it while lean mode is on. */
export function isLeanTurn(f: ToolFilterOpts): boolean {
	return f.lean && f.interactive && !f.subtask && !f.codeMode && !f.shellMode;
}

/** The Code tab: the code toolset with no live terminal behind it. */
export function isCodeTab(opts: ToolFilterOpts): boolean {
	return opts.codeMode && !opts.shellMode;
}

/** Whether `generate_video` is offered: a backend, someone there, and a task owner. */
export function videoGenOffered(opts: ToolFilterOpts): boolean {
	return opts.videoGeneration && !!opts.taskOwner && !opts.shellMode;
}

/**
 * What a subtask never gets: another subtask, anything that asks the user or
 * opens something for them, anything left running after it ends, and art.
 */
export function subtaskExcludes(reg: ToolRegistration, subtaskHelpers: Set<string>): boolean {
	const name = reg.schema.function.name;
	if (SUBTASK_EXCLUDED_NAMES.has(name) || SONG_TOOLS.has(name) || CODE_TAB_ONLY.has(name)) {
		return true;
	}
	if (SUBTASK_EXCLUDED_CATEGORIES.has(reg.category)) return true;
	const helper = helperForTool(name);
	return helper !== undefined && !subtaskHelpers.has(helper.id);
}

/** Whether a helper's tool is offered in the Code tab. */
export function helperToolOffered(name: string, helper: HelperDef, opts: ToolFilterOpts): boolean {
	if (name === 'delegate_3d' && !delegate3dConfig(opts.helperConfig).backend) return false;
	return isCodeTab(opts) && opts.helpers.has(helper.id) && !(helper.writes && opts.codeReadOnly);
}

export function shouldIncludeShellTool(reg: ToolRegistration, opts: ToolFilterOpts): boolean {
	const name = reg.schema.function.name;
	if (reg.category === 'exec') return false;
	if (reg.category === 'web') return !(opts.deepResearch && name === 'fetch_url');
	if (reg.category === 'fs') return SHELL_FS_READS.has(name);
	if (reg.category === 'interaction') return opts.interactive;
	if (reg.category === 'notebooks') return opts.notebooks;
	return false;
}

function shouldIncludeCodeTabOnlyExtra(reg: ToolRegistration, opts: ToolFilterOpts): boolean {
	const name = reg.schema.function.name;
	if (SONG_TOOLS.has(name)) return opts.musicGeneration;
	if (reg.category === 'speech') return opts.interactive;
	if (reg.category === 'video-gen') return videoGenOffered(opts);
	if (name === 'save_generated') return !opts.codeReadOnly;
	if (reg.category === 'video') return opts.videoTools;
	return (
		name === 'fs_read_image' ||
		name === 'fs_delete' ||
		name === 'fs_move' ||
		CODE_DOCUMENT_TOOLS.has(name)
	);
}

export function shouldIncludeCodeTool(reg: ToolRegistration, opts: ToolFilterOpts): boolean {
	const name = reg.schema.function.name;
	if (reg.requiresVision && !opts.visionSupported) return false;
	if (opts.codeReadOnly && isCodeWriteTool(name)) return false;
	if (CODE_TOOLS.has(name)) return true;
	if (reg.category === 'interaction' || name === 'make_asset') return opts.interactive;
	if (SHELL_INTERACTIVE_TOOLS.has(name)) return opts.shellMode;
	if (reg.category === 'desktop') return opts.screenCapture;
	if (reg.category === 'notebooks') return opts.notebooks;
	if (reg.category === 'mcp') {
		return !(opts.codeReadOnly && reg.readOnly !== true) && isMcpToolAllowed(name, opts.mcpServers);
	}
	return isCodeTab(opts) && shouldIncludeCodeTabOnlyExtra(reg, opts);
}

const CHAT_CATEGORY_GATES: Readonly<Record<string, (opts: ToolFilterOpts) => boolean>> = {
	'memory-write': (o) => o.memoryWritable,
	fs: (o) => o.hasWorkingDir,
	email: (o) => o.hasEmail,
	calendar: (o) => o.hasCalendar,
	contacts: (o) => o.hasContacts,
	desktop: (o) => o.screenCapture,
	camera: (o) => o.cameras,
	notebooks: (o) => o.notebooks,
	image: (o) => o.imageGeneration,
	music: (o) => o.musicGeneration,
	speech: (o) => o.interactive,
	'video-gen': (o) => videoGenOffered(o),
	video: (o) => o.videoTools,
	sandbox: (o) => o.sandboxEnabled
};

export function shouldIncludeChatTool(reg: ToolRegistration, opts: ToolFilterOpts): boolean {
	const name = reg.schema.function.name;
	if (reg.category === 'exec' || ALLOWLIST_ONLY_CATEGORIES.has(reg.category)) return false;
	if (CODE_ONLY_FS.has(name) || name === 'make_asset') return false;
	if (name === 'email_compose' && !opts.sendableEmail) return false;
	if (opts.deepResearch && name === 'fetch_url') return false;
	if (!opts.visionSupported && reg.requiresVision) return false;
	if (reg.category === 'mcp') return isMcpToolAllowed(name, opts.mcpServers);
	const gate = CHAT_CATEGORY_GATES[reg.category];
	return gate ? gate(opts) : true;
}

function shouldIncludeCodeTabOnly(name: string, opts: ToolFilterOpts): boolean {
	if (name === 'open_in_shell' && (shellPlatformSupported() === false || opts.codeRemote)) {
		return false;
	}
	return isCodeTab(opts);
}

function shouldIncludeCrossMode(reg: ToolRegistration, opts: ToolFilterOpts): boolean | undefined {
	if (reg.category === 'tasks') {
		return !!opts.taskOwner && opts.interactive && getTasks(opts.taskOwner).length > 0;
	}
	const name = reg.schema.function.name;
	const helper = helperForTool(name);
	if (helper) return helperToolOffered(name, helper, opts);
	if (reg.category === 'job-proposal') {
		const chat = !opts.codeMode && !opts.shellMode;
		return opts.interactive && !opts.codeRemote && (chat || isCodeTab(opts));
	}
	if (name === 'delegate' && getSettings().codeSubtasks === 'off') return false;
	if (CODE_TAB_ONLY.has(name)) return shouldIncludeCodeTabOnly(name, opts);
	return undefined;
}

export function shouldIncludeTool(reg: ToolRegistration, opts: ToolFilterOpts): boolean {
	if (opts.subtask && subtaskExcludes(reg, opts.subtaskHelpers)) return false;
	const cross = shouldIncludeCrossMode(reg, opts);
	if (cross !== undefined) return cross;
	if (opts.codeMode) return shouldIncludeCodeTool(reg, opts);
	return opts.shellMode ? shouldIncludeShellTool(reg, opts) : shouldIncludeChatTool(reg, opts);
}
