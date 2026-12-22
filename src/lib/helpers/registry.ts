/**
 * Helpers: tools the Code tab's agent runs with no model behind them, such
 * as building and rendering a 3D model to check it. Each helper owns some
 * tools and has a switch in Settings → Code → Helpers, off unless it says
 * `defaultOn`, and a
 * Code session can turn each on or off for itself (`sessionHelpers`); the
 * tool filter offers a helper's tools only while the session has it on.
 *
 * Imports only the settings store, so the tool registry and the Code tab
 * profile can read it without an import cycle.
 */
import type { Component } from 'svelte';
import { getSettings } from '#lib/stores/settings.ts';
import type { SessionHelperConfig } from '#lib/code/db.ts';

/** A helper's own settings, stored as plain JSON under its id (`codeHelperConfig`). */
export interface HelperSettings<T> {
	/** Cleans whatever is stored (absent, old or hand-edited) into a valid T. */
	parse(raw: unknown): T;
	/** The editor shown under the switch while the helper is on. */
	component: () => Promise<{ default: Component<{ helperId: string }> }>;
}

export interface HelperDef {
	id: string;
	/** The card row's name. */
	label: string;
	/** One short sentence under the name. */
	summary: string;
	/** The row's `title` tooltip: what it does in more detail. */
	tooltip: string;
	/** The tools it owns, by name. */
	tools: string[];
	/** Its tools write into the project (the writer lease; refused when read-only). */
	writes: boolean;
	/**
	 * Its line in the Code system prompt's TOOLS list (`- tool — …`), while a
	 * session offers it, or a function that picks it from the helper's settings
	 * (and the session's own, `session`) as each turn starts. Without one the
	 * model has only the tool's schema.
	 */
	prompt?: string | ((session: SessionHelperConfig | null) => string);
	/** Its own settings, if it has any. A lazy component, so this file pulls in no Svelte. */
	settings?: HelperSettings<unknown>;
	/** On until the user switches it off (most helpers start off). */
	defaultOn?: boolean;
	/**
	 * Settings decides for a session whose own list doesn't mention it. For a
	 * helper added once sessions had lists: its absence from an old one is not
	 * a choice, so a session that unticks it stores `-id` (`storedHelperIds`).
	 * Core keeps the same list (`settings_gates.rs`'s `FOLLOWS_SETTINGS`).
	 */
	followsSettings?: boolean;
	/** What it can't work without, when that isn't set up yet; else null. */
	missing?: () => string | null;
	/** Its tools run in the app's own window, so a turn a browser starts has none of them. */
	needsWindow?: boolean;
}

const registered = new Map<string, HelperDef>();
const byTool = new Map<string, HelperDef>();

export function registerHelper(def: HelperDef): void {
	if (registered.has(def.id)) throw new Error(`Helper '${def.id}' is already registered.`);
	for (const tool of def.tools) {
		const owner = byTool.get(tool);
		if (owner) throw new Error(`Tool '${tool}' already belongs to helper '${owner.id}'.`);
	}
	registered.set(def.id, def);
	for (const tool of def.tools) byTool.set(tool, def);
}

/** Every registered helper, in registration order. */
export function helpers(): HelperDef[] {
	return [...registered.values()];
}

/** The helper that owns `tool`, if any. */
export function helperForTool(tool: string): HelperDef | undefined {
	return byTool.get(tool);
}

/** Whether `id` is switched on: the user's choice, else the helper's default. */
export function helperOn(id: string): boolean {
	const stored = getSettings().codeHelpers?.[id];
	if (typeof stored === 'boolean') return stored;
	return registered.get(id)?.defaultOn === true;
}

/**
 * The helpers a Code session offers, in registration order: the ids it
 * stored, or with none stored, the ones switched on in Settings (as for a
 * `followsSettings` helper its list doesn't mention). An id no helper has any
 * more is ignored.
 */
export function sessionHelpers(stored: string[] | null | undefined): HelperDef[] {
	if (stored === null || stored === undefined) return helpers().filter((h) => helperOn(h.id));
	const said = new Set(stored);
	return helpers().filter(
		(h) => said.has(h.id) || (h.followsSettings === true && !said.has(`-${h.id}`) && helperOn(h.id))
	);
}

/** The list a session stores to have exactly the helpers in `on`. */
export function storedHelperIds(on: ReadonlySet<string>): string[] {
	return helpers().flatMap((h) => {
		if (on.has(h.id)) return [h.id];
		return h.followsSettings ? [`-${h.id}`] : [];
	});
}

/** Helper `id`'s settings, parsed; `undefined` when it has none. */
export function helperConfig<T>(id: string): T | undefined {
	const def = registered.get(id);
	if (!def?.settings) return undefined;
	return def.settings.parse(getSettings().codeHelperConfig?.[id]) as T;
}

/** Helper `def`'s TOOLS line for a turn starting now, in a session with `session`'s settings. */
export function helperPrompt(
	def: Pick<HelperDef, 'prompt'>,
	session: SessionHelperConfig | null = null
): string | undefined {
	return typeof def.prompt === 'function' ? def.prompt(session) : def.prompt;
}

/**
 * The TOOLS lines of a turn's helpers. A read-only turn is offered no writing
 * helper's tools (the tool filter's rule), so it gets none of their lines.
 */
export function helperPrompts(
	defs: HelperDef[],
	readOnly: boolean | undefined,
	session: SessionHelperConfig | null = null
): { id: string; prompt?: string }[] {
	return defs.map((h) => ({
		id: h.id,
		prompt: readOnly && h.writes ? undefined : helperPrompt(h, session)
	}));
}

/** For tests: forget every helper. */
export function _resetHelpersForTests(): void {
	registered.clear();
	byTool.clear();
}
