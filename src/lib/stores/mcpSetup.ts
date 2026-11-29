/**
 * Guided-setup progress, and the rules for advancing through it.
 *
 * Split out of the wizard component so the rules are testable without
 * rendering: which step comes next, whether a step has been satisfied, and
 * where to resume.
 *
 * # Why it is resumable
 *
 * Google's OAuth chain sends the user to a browser to create a Cloud project,
 * enable two APIs and download a JSON file. That takes long enough that people
 * close the app mid-way, and re-doing four completed steps to get back to the
 * fifth is the kind of thing that makes someone give up on the integration
 * entirely. Progress is therefore persisted per server, not held in component
 * state.
 */

import type { SetupStep } from '#lib/ipc/gen/SetupStep.ts';
import type { McpServerConfig } from '#lib/ipc/gen/McpServerConfig.ts';
import { asObject, loadJson, saveJson } from '#lib/persist.ts';

/**
 * Everything the wizard needs to decide whether a step is done.
 *
 * `secrets` mirrors the stored config's optional-valued map rather than
 * tightening it: a key that is present-but-undefined and a key that is absent
 * mean the same thing here, and pretending otherwise would need a conversion
 * at every call site.
 */
export interface SetupState {
	secrets: Record<string, string | undefined>;
	/** Secret keys kept in the secret store, whose values are not in `secrets`. */
	storedSecrets: string[];
	/** Filenames already copied into the server's directory. */
	filesPlaced: string[];
	/** Indices of `command` steps that have been run. */
	commandsRun: number[];
	/**
	 * Project directories an `addon` step has been installed into. Read from
	 * the stored config rather than tracked in the wizard: unlike every other
	 * step this one is repeatable, and the settings row offers it again long
	 * after setup finished.
	 */
	addonProjects: string[];
}

const PROGRESS_KEY = 'haruspex.mcp.setupProgress';

/** Per-server setup progress: the index of the first unfinished step. */
type ProgressMap = Record<string, number>;

// Losing progress costs the user a few clicks; refusing to load costs them
// the wizard entirely. Unsaved, the wizard just restarts at step one.
const load = (): ProgressMap => loadJson(PROGRESS_KEY, asObject<ProgressMap>, {});
const save = (map: ProgressMap): void => void saveJson(PROGRESS_KEY, map);

export function savedStepIndex(serverId: string): number {
	const value = load()[serverId];
	return typeof value === 'number' && value >= 0 ? value : 0;
}

export function saveStepIndex(serverId: string, index: number): void {
	const map = load();
	map[serverId] = index;
	save(map);
}

export function clearSetupProgress(serverId: string): void {
	const map = load();
	if (serverId in map) {
		save(Object.fromEntries(Object.entries(map).filter(([id]) => id !== serverId)));
	}
}

/**
 * Whether a step has everything it needs to be considered done.
 *
 * An `instruction` is done as soon as the user has read it and clicked on —
 * there is nothing to verify. A `secret` needs a non-empty value. A `file`
 * needs to have been copied into the server directory. A `command` needs to
 * have been run.
 *
 * Whitespace-only counts as empty for a secret: a token that is a single space
 * would install cleanly and then fail authentication with a message the user
 * cannot connect to what they typed.
 *
 * An optional step is satisfied by definition, whether or not it was done —
 * that is the whole meaning of the flag, and `resolve_env` on the Rust side
 * already drops an optional secret's variable rather than passing an empty one.
 * Without this the wizard tells the user to leave Blender's Sketchfab key blank
 * and then disables Next until they type something.
 */
export function isStepSatisfied(step: SetupStep, state: SetupState, index: number): boolean {
	if (step.kind !== 'instruction' && step.optional) return true;
	switch (step.kind) {
		case 'instruction':
			return true;
		case 'secret':
			return (
				(state.secrets[step.key] ?? '').trim().length > 0 || state.storedSecrets.includes(step.key)
			);
		case 'file':
			return state.filesPlaced.includes(step.filename);
		case 'command':
			return state.commandsRun.includes(index);
		case 'addon':
			// One project is enough to finish setup. A user with several adds
			// the rest from Settings → MCP when they get to them.
			return state.addonProjects.length > 0;
	}
}

/**
 * Where to resume. The saved index, clamped into range, and never past a step
 * that is not actually satisfied — a saved position that has outrun the data
 * (settings edited elsewhere, a secret cleared) would otherwise let the user
 * "finish" a setup that is missing something.
 */
export function resumeIndex(steps: SetupStep[], serverId: string, state: SetupState): number {
	const saved = Math.min(savedStepIndex(serverId), steps.length);
	for (let i = 0; i < saved; i++) {
		if (!isStepSatisfied(steps[i], state, i)) return i;
	}
	return saved;
}

/** Whether every step is satisfied, i.e. the server is ready to start. */
export function isSetupComplete(steps: SetupStep[], state: SetupState): boolean {
	return steps.every((step, i) => isStepSatisfied(step, state, i));
}

/** A short label for a step, for the wizard's progress list. */
export function stepLabel(step: SetupStep): string {
	switch (step.kind) {
		case 'instruction':
			return step.title;
		case 'secret':
		case 'file':
		case 'command':
		case 'addon':
			return step.label;
	}
}

/**
 * What a catalog entry will ask of the user, in one sentence, shown **before**
 * they commit to installing.
 *
 * Disclosing a Google-Cloud-project detour after the download has finished is a
 * bad experience — the point of installing was to get a working integration,
 * and finding out afterwards that it needs twenty minutes of console work is
 * the moment someone abandons it half-configured.
 */
export function describeSetup(steps: SetupStep[]): string | null {
	if (steps.length === 0) return null;
	const secrets = steps.filter((s) => s.kind === 'secret').length;
	const files = steps.filter((s) => s.kind === 'file').length;
	const addons = steps.filter((s) => s.kind === 'addon').length;
	// A command is whatever its label says (a sign-in, a download, an add-on
	// install), so it is named by that rather than guessed at.
	const commands = steps.flatMap((s) => (s.kind === 'command' ? [s.label] : []));
	const asks: string[] = [];
	if (secrets) asks.push(secrets === 1 ? 'a credential' : `${secrets} credentials`);
	if (files) asks.push(files === 1 ? 'a file from your computer' : `${files} files`);
	if (addons) asks.push('a folder to add a plugin to');
	const runs = commands.length ? `runs: ${joinAnd(commands)}` : null;
	if (asks.length === 0 && !runs) return `${steps.length} setup steps to read through.`;
	if (asks.length === 0) return `Setup ${runs}.`;
	return runs
		? `Setup asks for ${asks.join(', ')} and ${runs}.`
		: `Setup asks for ${joinAnd(asks)}.`;
}

/** "a", "a and b", "a, b and c". */
function joinAnd(items: string[]): string {
	return items.length === 1
		? items[0]
		: `${items.slice(0, -1).join(', ')} and ${items[items.length - 1]}`;
}

/** The state a wizard reads out of a stored server config. */
export function setupStateOf(
	config: McpServerConfig,
	filesPlaced: string[],
	commandsRun: number[]
): SetupState {
	return {
		secrets: config.secrets,
		storedSecrets: config.storedSecrets ?? [],
		filesPlaced,
		commandsRun,
		addonProjects: config.addonProjects ?? []
	};
}
