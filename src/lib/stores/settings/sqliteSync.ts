/**
 * SQLite-backed settings synchronization via typed `rpc.settings_*` wrappers.
 *
 * Partitions `AppSettings` keys into the same 8 frontend domain sections as
 * `haruspex_core::settings::section_for_app_key`, hydrates `localStorage` from
 * SQLite on Tauri startup before routes load, and persists only dirty sections
 * on every `commit()`.
 */
import { logDebug } from '#lib/debugLog.ts';
import { rpc } from '#lib/ipc/rpc.ts';
import { isTauriRuntime } from '#lib/ipc/transport.ts';
import {
	canChangeSettings,
	getSessionRole,
	isAdminSession,
	personalSettingsOnly
} from '#lib/stores/sessionRole.svelte.ts';
import { personalPart } from '#lib/stores/settings/personalKeys.ts';
import type { SettingsSection } from '#lib/ipc/gen/SettingsSection.ts';
import { errMessage } from '#lib/utils/error.ts';

const DESKTOP_ONLY_KEYS = new Set<string>([
	'peersEnabled',
	'peers',
	'refusedPeers',
	'sandboxEnabled',
	'sandboxApproval',
	'sandboxNetAccess',
	'sandboxTimeoutSeconds',
	'browserPath',
	'videoFfmpegPath',
	'videoFfprobePath',
	'videoMeltPath',
	'videoFfmpegChoice',
	'videoMeltChoice',
	'llamaServerExtraArgs',
	'codeAutoApprove',
	'codeOutsideFolder',
	'codeCommandExec',
	'shellBinary',
	'shellSelection',
	'shellFullAccessDefault',
	'uvPath',
	'pythonPath',
	'ruffPath'
]);

function isDesktopOnlyKey(key: string): boolean {
	return (
		DESKTOP_ONLY_KEYS.has(key) ||
		key.startsWith('ownerApi') ||
		key.startsWith('remoteAccess') ||
		key.endsWith('BinaryPath') ||
		key.endsWith('ExecutablePath')
	);
}

export type FrontendSettingsSection =
	'inference' | 'ui' | 'integrations' | 'media' | 'cameras' | 'remote' | 'code' | 'shell';

const KEY_TO_SECTION: Record<string, FrontendSettingsSection> = {
	// inference
	contextSize: 'inference',
	allowSpillToSystemRam: 'inference',
	visionProjectorInSystemRam: 'inference',
	localParallelSlots: 'inference',
	kvCacheQuant: 'inference',
	llamaServerExtraArgs: 'inference',
	maxResponseTokens: 'inference',
	maxResponseTokensFileWrite: 'inference',
	maxResponseTokensFileWriteDefaulted: 'inference',
	keepRecentToolResults: 'inference',
	activeLocalModelFilename: 'inference',
	localModelReasoning: 'inference',
	thinkingEnabled: 'inference',
	mtpEnabled: 'inference',
	reasoningEffort: 'inference',
	reasoningEffortDefaulted: 'inference',
	customSystemPrompt: 'inference',
	inferenceBackend: 'inference',
	// integrations
	searchProvider: 'integrations',
	braveApiKey: 'integrations',
	braveApiKeySaved: 'integrations',
	searxngUrl: 'integrations',
	browserPath: 'integrations',
	searchRecency: 'integrations',
	apiKeys: 'integrations',
	integrations: 'integrations',
	proxy: 'integrations',
	searchProxy: 'integrations',
	memoryEnabled: 'integrations',
	memoryConfirmWrites: 'integrations',
	sandboxEnabled: 'integrations',
	sandboxApproval: 'integrations',
	sandboxTimeoutSeconds: 'integrations',
	sandboxNetAccess: 'integrations',
	// media
	ttsVoice: 'media',
	ttsReadTablesByColumn: 'media',
	speechBackendKind: 'media',
	speechServerBaseUrl: 'media',
	speechServerApiKeyId: 'media',
	speechServerModelId: 'media',
	audioOutputDevice: 'media',
	audioInputDevice: 'media',
	speechModel: 'media',
	speechLanguage: 'media',
	conversationVoice: 'media',
	conversationReadAll: 'media',
	musicModels: 'media',
	musicDefaultDurationSec: 'media',
	soundModels: 'media',
	model3dModels: 'media',
	rigModels: 'media',
	generationServers: 'media',
	imageModels: 'media',
	videoModels: 'media',
	imageUpscalers: 'media',
	videoUpscalers: 'media',
	upscalersSeeded: 'media',
	videoEditingEnabled: 'media',
	videoFfmpegChoice: 'media',
	videoMeltChoice: 'media',
	videoFfmpegPath: 'media',
	videoFfprobePath: 'media',
	videoMeltPath: 'media',
	videoPreset: 'media',
	videoEditor: 'media',
	videoIntroPath: 'media',
	videoOutroPath: 'media',
	videoEncoder: 'media',
	// cameras
	cameras: 'cameras',
	cameraTrustedServers: 'cameras',
	cameraEventRetentionDays: 'cameras',
	cameraAlerts: 'cameras',
	// remote
	remoteAccessEnabled: 'remote',
	remoteAccessPort: 'remote',
	remoteAccessToken: 'remote',
	remoteAccessTokenSaved: 'remote',
	remoteAccessMode: 'remote',
	remoteAccessTrustedHosts: 'remote',
	remoteAccessLinkHost: 'remote',
	ownerApiEnabled: 'remote',
	ownerApiPort: 'remote',
	ownerApiBindAll: 'remote',
	ownerApiLinkBase: 'remote',
	ownerApiAccess: 'remote',
	ownerApiTrustedHosts: 'remote',
	ownerApiTrustedSettings: 'remote',
	ownerApiAllowShell: 'remote',
	peersEnabled: 'remote',
	peers: 'remote',
	refusedPeers: 'remote',
	// code
	codeCustomSystemPrompt: 'code',
	skills: 'code',
	codeAutoApprove: 'code',
	codeOutsideFolder: 'code',
	codePrFixTries: 'code',
	codeRunCommandTimeoutSecs: 'code',
	codeCommandExec: 'code',
	commandMemoryLimitPercent: 'code',
	codeHelpers: 'code',
	codeHelperConfig: 'code',
	codeMaxIterations: 'code',
	codeMaxIterationsEnabled: 'code',
	codeBgLogCapMb: 'code',
	codeSubtasks: 'code',
	codeSubtaskMaxRounds: 'code',
	codeStorePowershell: 'code',
	codeLastRoot: 'code',
	codeLastWslDistro: 'code',
	codeNewWorktree: 'code',
	codeProjectsFolder: 'code',
	codeProjectsWslDistro: 'code',
	codeNewSessionMode: 'code',
	codeLastDeploy: 'code',
	codeLastTemplate: 'code',
	codeSidebarWidth: 'code',
	codeSidebarOpen: 'code',
	deployMaxAppsPerUser: 'code',
	// shell
	shellBinary: 'shell',
	shellSelection: 'shell',
	shellHistoryTurnsForPrompt: 'shell',
	shellIncludeHistoryFile: 'shell',
	shellMaxBytesPerCapture: 'shell',
	shellSidebarWidth: 'shell',
	shellFullAccessDefault: 'shell',
	shellMaxIterations: 'shell',
	shellMaxIterationsEnabled: 'shell'
};

export function sectionForKey(key: string): FrontendSettingsSection {
	return KEY_TO_SECTION[key] ?? 'ui';
}

/**
 * This page, for the event of what it saves: each other page follows the
 * change, this one made it.
 */
export const PAGE_ID = crypto.randomUUID();

/**
 * Settings changed in this browser that the host doesn't take. They stay as
 * they are here while the page follows the host's (`mergeServed`).
 */
const keptHere = new Set<string>();

function canSyncSqlite(): boolean {
	if ((globalThis as { isTauri?: boolean }).isTauri === true) return true;
	if (import.meta.env?.VITEST) return false;
	return typeof window !== 'undefined' && !('__e2e' in window);
}

/**
 * A browser whose every settings change the host refuses: a device paired
 * without the Settings permission. What it changes stays in this browser.
 */
function settingsRefused(): boolean {
	return !isTauriRuntime() && !canChangeSettings() && !personalSettingsOnly();
}

/** Partition a flat settings record into per-section payloads. */
export function partitionSettings(
	flat: Record<string, unknown>
): Record<FrontendSettingsSection, Record<string, unknown>> {
	const out: Record<FrontendSettingsSection, Record<string, unknown>> = {
		inference: {},
		ui: {},
		integrations: {},
		media: {},
		cameras: {},
		remote: {},
		code: {},
		shell: {}
	};
	for (const [k, v] of Object.entries(flat)) {
		if (v !== undefined) out[sectionForKey(k)][k] = v;
	}
	return out;
}

const pendingSections = new Map<FrontendSettingsSection, Record<string, unknown>>();
let flushing = false;
let flushed: Promise<void> = Promise.resolve();

async function sendPendingSections(): Promise<void> {
	flushing = true;
	try {
		while (pendingSections.size > 0) {
			const [section, payload] = pendingSections.entries().next().value as [
				FrontendSettingsSection,
				Record<string, unknown>
			];
			pendingSections.delete(section);
			try {
				await rpc.settings_update_section({
					section: section as SettingsSection,
					payload,
					...(isTauriRuntime() ? {} : { by: PAGE_ID })
				});
			} catch (e) {
				logDebug('settings', 'Saving settings section to SQLite failed', {
					section,
					error: errMessage(e)
				});
			}
		}
	} finally {
		flushing = false;
	}
}

function flushSections(): void {
	// One that runs takes what was added meanwhile too.
	if (!flushing) flushed = sendPendingSections();
}

/**
 * Resolves once every change made so far is saved, or has failed: for a turn
 * that goes by a setting just changed, which core reads for itself.
 */
export function settingsSaved(): Promise<void> {
	return flushed;
}

/**
 * What of a section this browser sends: a browser leaves out what core keeps
 * on the computer, unless it administers a server with no window, where it
 * stands in for the window; a server user without the Settings scope keeps
 * only their own keys, and core leaves out the rest.
 */
function sendablePart(
	section: Record<string, unknown>,
	remoteBrowser: boolean,
	ownOnly: boolean
): Record<string, unknown> {
	const kept = remoteBrowser
		? Object.fromEntries(Object.entries(section).filter(([k]) => !isDesktopOnlyKey(k)))
		: section;
	return ownOnly ? personalPart(kept) : kept;
}

/** Remember what of `next` a browser changed and couldn't send. */
function keepUnsent(
	prev: Record<string, unknown> | null,
	next: Record<string, unknown>,
	isSent: (key: string) => boolean
): void {
	if (isTauriRuntime() || !prev) return;
	for (const key of new Set([...Object.keys(prev), ...Object.keys(next)])) {
		if (!isSent(key) && JSON.stringify(prev[key]) !== JSON.stringify(next[key])) keptHere.add(key);
	}
}

/**
 * Persist only the sections whose serialized payload changed between `prev`
 * and `next` to SQLite `app_settings`.
 */
export function persistDirtySections(
	prev: Record<string, unknown> | null,
	next: Record<string, unknown>
): void {
	if (!canSyncSqlite()) return;
	if (settingsRefused()) return keepUnsent(prev, next, () => false);
	const remoteBrowser = !isTauriRuntime() && !isAdminSession();
	const ownOnly = personalSettingsOnly();
	const nextParts = partitionSettings(next);
	const prevParts = prev ? partitionSettings(prev) : null;
	keepUnsent(prev, next, (key) => key in sendablePart({ [key]: true }, remoteBrowser, ownOnly));
	let queued = false;
	for (const section of Object.keys(nextParts) as FrontendSettingsSection[]) {
		if (remoteBrowser && section === 'remote') continue;
		const sent = sendablePart(nextParts[section], remoteBrowser, ownOnly);
		if (ownOnly && Object.keys(sent).length === 0) continue;
		const before = prevParts ? sendablePart(prevParts[section], remoteBrowser, ownOnly) : null;
		if (JSON.stringify(sent) !== (before ? JSON.stringify(before) : null)) {
			pendingSections.set(section, sent);
			queued = true;
		}
	}
	if (queued) flushSections();
}

/** The sections a page holds; core keeps others for itself. */
export const FRONTEND_SECTIONS: ReadonlySet<string> = new Set<FrontendSettingsSection>([
	'inference',
	'ui',
	'integrations',
	'media',
	'cameras',
	'remote',
	'code',
	'shell'
]);

export function readLocalSettingsObject(storageKey: string): Record<string, unknown> {
	try {
		const raw = localStorage.getItem(storageKey);
		if (!raw) return {};
		const parsed: unknown = JSON.parse(raw);
		return parsed && typeof parsed === 'object' && !Array.isArray(parsed)
			? (parsed as Record<string, unknown>)
			: {};
	} catch {
		return {};
	}
}

/**
 * The settings a page starts from: `served` (the sections SQLite holds) over
 * what this page kept (`existing`). The window merges them, so a section not
 * yet written keeps its keys. A browser takes the server's as they are, bar
 * the desktop-only keys it keeps for itself: whoever used this browser
 * before may have been another of a server's users, and a setting they had
 * and the user now signed in hasn't (a Code folder, a voice) must not carry
 * over to them.
 */
export function hydratedSettings(
	existing: Record<string, unknown>,
	served: Record<string, unknown>,
	browser: boolean
): Record<string, unknown> {
	if (!browser) return { ...existing, ...served };
	const own = Object.fromEntries(Object.entries(existing).filter(([k]) => isDesktopOnlyKey(k)));
	return { ...own, ...served };
}

/**
 * `stored` with each section of `served` as the host has it now. What the
 * host has no value for is back to its default, but for the keys a browser
 * keeps for itself. What was changed here and not taken stays as `held`, this
 * page's own settings, has it: another tab may have stored the host's.
 */
export function mergeServed(
	stored: Record<string, unknown>,
	served: Partial<Record<FrontendSettingsSection, Record<string, unknown>>>,
	held: Record<string, unknown>
): Record<string, unknown> {
	const next = Object.fromEntries(
		Object.entries(stored).filter(
			([key]) => !(sectionForKey(key) in served) || isDesktopOnlyKey(key)
		)
	);
	Object.assign(next, ...Object.values(served));
	for (const key of keptHere) next[key] = held[key];
	return next;
}

/**
 * Hydrate `localStorage['haruspex-settings']` from SQLite `app_settings` on
 * startup before any Svelte route loads. Merges SQLite sections on top of any
 * existing `localStorage` object so partial SQLite updates never wipe out
 * keys from sections not yet written to SQLite. No-op in a browser that isn't
 * signed in as the owner, or if SQLite has no stored frontend keys yet.
 */
export async function hydrateSettingsFromSqlite(storageKey = 'haruspex-settings'): Promise<void> {
	if (!canSyncSqlite() || getSessionRole().status !== 'owner') return;
	try {
		const snap = await rpc.settings_load_all();
		const merged: Record<string, unknown> = {};
		for (const [section, payload] of Object.entries(snap.sections)) {
			if (!FRONTEND_SECTIONS.has(section)) continue;
			if (payload && typeof payload === 'object' && !Array.isArray(payload)) {
				Object.assign(merged, payload);
			}
		}
		const browser = !isTauriRuntime();
		if (browser || Object.keys(merged).length > 0) {
			const existing = readLocalSettingsObject(storageKey);
			const next = hydratedSettings(existing, merged, browser);
			localStorage.setItem(storageKey, JSON.stringify(next));
			// What was changed here and not taken has given way to the host's.
			keptHere.clear();
		}
	} catch (e) {
		logDebug('settings', 'Could not hydrate settings from SQLite; falling back to localStorage', {
			error: errMessage(e)
		});
	}
}

/** Reset all frontend-visible settings sections in SQLite back to defaults. */
export async function resetSqliteSettings(): Promise<void> {
	if (!canSyncSqlite()) return;
	pendingSections.clear();
	try {
		await rpc.settings_reset_defaults();
	} catch (e) {
		logDebug('settings', 'Resetting SQLite settings failed', { error: errMessage(e) });
	}
}
