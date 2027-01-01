/**
 * Tauri IPC for the UI end-to-end tests, which run the frontend in a plain
 * browser. Loaded only in the `e2e` Vite mode, from `hooks.client.ts`.
 *
 * Each command the covered flows use answers from the table below with
 * fixture data. A command not in the table throws with its name, so a flow
 * that starts calling something new fails saying what to add, instead of
 * running on an `undefined` nobody chose.
 *
 * Tests reach in through `window.__e2e`: the calls made so far, and `mock()`
 * to replace one command's answer for the rest of the page's life.
 *
 * With `window.__e2eRuns` set to `browser`, the page is one on Remote control:
 * the same table answers its web API, and there is no Tauri.
 */
import { mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import type { CoreEvent } from '#lib/ipc/gen/CoreEvent.ts';
import { JOBS_DB } from '#lib/e2e/jobsDb.ts';
import { CODE_DB } from '#lib/e2e/codeDb.ts';
import { HOME_DB } from '#lib/e2e/homeDb.ts';
import { EMAIL_DB } from '#lib/e2e/emailDb.ts';
import { NOTEBOOKS_DB } from '#lib/e2e/notebooksDb.ts';

type Args = Record<string, unknown> | undefined;
type Handler = (args: Args) => unknown;
type Answer = (cmd: string, args: unknown) => unknown;

interface E2eHooks {
	calls: { cmd: string; args: Args }[];
	/** Answer `cmd` with `value` from now on. */
	mock: (cmd: string, value: unknown) => void;
	/** Send a browser page a core event. */
	tell: (event: CoreEvent) => void;
}

declare global {
	interface Window {
		__e2e?: E2eHooks;
		/** Set by a test before the page loads; the window when it isn't. */
		__e2eRuns?: 'window' | 'browser';
		/** Who is signed in, for a browser page: what the session route answers. */
		__e2eSession?: Record<string, unknown>;
	}
}

const none: Handler = () => null;

/** The machine the mock terminal says it runs on. */
const SHELL_CONTEXT = {
	os: 'linux',
	kernel: '6.0',
	distroId: null,
	distroName: null,
	distroVersion: null,
	shellPath: '/bin/bash',
	shellName: 'bash',
	shellVersion: null,
	home: '/home/e2e',
	hostname: null
};
let messageId = 0;
let partId = 0;
let shellTurns = 0;
const empty: Handler = () => [];

/** Answers for the commands the covered flows make. */
/** The OpenRouter spend count core keeps, empty. */
function spendCount() {
	return { usd: 0, pictures: 0, clips: 0, unpriced: 0, since: '2026-01-01T00:00:00.000Z' };
}

const TABLE: Record<string, Handler> = {
	// Boot, in remote mode: no local server, nothing persisted yet.
	'plugin:app|version': () => '0.0.0-e2e',
	'plugin:webview|set_webview_zoom': none,
	'plugin:window|set_title': none,
	get_server_status: () => ({ type: 'Stopped' }),
	get_cpu_fallback_state: none,
	// Asked for on every chat request; unused in remote mode.
	get_llama_api_key: () => 'e2e-key',
	inference_release_window: none,
	settings_load_all: () => ({ schemaVersion: 1, sections: {} }),
	settings_get_section: none,
	// What OpenRouter has cost: nothing in these tests.
	generation_spend_get: spendCount,
	generation_spend_record: spendCount,
	generation_spend_adopt: spendCount,
	generation_spend_reset: spendCount,
	settings_update_section: none,
	settings_reset_defaults: none,
	core_attach_webview: none,
	core_reset_python: none,
	core_run_python: () => ({
		ok: true,
		stdout: '',
		stderr: '',
		exitCode: 0,
		createdFiles: [],
		imageDataUrls: []
	}),
	core_external_tool_reply: none,
	core_external_tool_progress: none,
	core_interaction_reply: none,
	browser_prompts_open: empty,
	shell_platform_supported: () => true,
	// The startup remote model check: read the fake LLM's own model list, as
	// the Rust probe's OpenAI-compatible path does.
	probe_inference_server: async (a) => {
		const baseUrl = String(a?.baseUrl ?? '').replace(/\/+$/, '');
		const res = await fetch(`${baseUrl}/v1/models`).catch(() => null);
		if (!res?.ok) throw `Couldn't detect a supported inference server at ${baseUrl}.`;
		const { data } = (await res.json()) as { data: { id: string; context_length?: number }[] };
		return {
			base_url: baseUrl,
			kind: 'openai-compat',
			models: data.map((m) => ({
				id: m.id,
				display_name: m.id,
				context_size: m.context_length ?? null,
				vision_supported: null,
				loaded: null,
				parallel: null,
				reasoning: null,
				sampling: null
			})),
			default_context_size: null,
			notes: '',
			engine: null
		};
	},
	// The engine (plan/archive/remote-api/) stays off: the UI flows drive the UI.
	engine_enabled: () => false,
	// Settings → Remote control, off.
	owner_api_apply: () => ({
		running: false,
		port: null,
		bindAll: false,
		address: null,
		hostname: null
	}),
	owner_api_status: () => ({
		running: false,
		port: null,
		bindAll: false,
		address: null,
		hostname: null
	}),
	owner_clients_list: empty,
	// Settings → General → Background: tray and start at login both off.
	background_get: () => ({ tray: false, startAtLogin: false }),
	owner_trusted_hosts: empty,
	// Settings → Remote control → Other computers: none trusted, none found.
	peers_apply: none,
	peers_found: empty,
	peers_status: empty,
	instance_identity: () => ({ id: 'e2e', name: 'e2e' }),
	remote_stop: () => ({
		running: false,
		port: null,
		bind_all: false,
		sessions: 0,
		fingerprint: null
	}),
	db_list_conversations: empty,
	db_recover_orphan_runs: () => 0,

	// Chat: persistence is write-only here, and the queue admits at once.
	db_create_conversation: none,
	// Core takes a browser's turn; the test says what comes of it (`tell`).
	chat_send_turn: (a) => {
		const { conversationId } = (a as { req: { conversationId: string } }).req;
		return { conversationId, turnId: 'turn-1' };
	},
	chat_turns_active: empty,
	chat_turn_live: none,
	chat_turn_running: () => false,
	conversation_memory_cursor: none,
	db_rename_conversation: none,
	conversation_set_working_dir: none,
	conversation_adopt_working_dir: none,
	db_save_message: () => ++messageId,
	inference_queue_snapshot: empty,
	inference_acquire: (a) => ({
		id: a?.reqId,
		consumer: a?.consumer,
		state: 'running',
		enqueued_at: Date.now()
	}),
	inference_heartbeat: none,
	inference_cancel: none,
	inference_release: none,

	// Settings sections, each loading its own data.
	hardware_detect: () => ({
		gpu_available: true,
		gpu_name: 'E2E GPU',
		gpu_api: 'Vulkan',
		gpu_vram_mb: 16384,
		model_memory_mb: 16384,
		gpu_integrated: false,
		gpu_integrated_slow: false,
		total_ram_mb: 32768,
		available_ram_mb: 24576,
		recommended_quant: 'Q4_K_M',
		recommended_context_size: 32768,
		recommended_mtp: true,
		recommended_spill: false
	}),
	recommended_context_size: () => 32768,
	models_wizard_mtp: () => true,
	models_ram_offload_context: () => null,
	memory_model_present: () => false,
	memory_count: () => 0,
	list_audio_output_devices: empty,
	voices_list: empty,
	list_audio_input_devices: empty,
	email_list_providers: empty,
	// Email: files are staged by id and sending always succeeds; the specs
	// read what was sent from the recorded calls.
	email_part_stage: () => `part-${++partId}`,
	email_part_drop: none,
	email_send: () => ({ messageId: 'e2e@example.com' }),
	dav_contact_addresses: () => ({
		addresses: [
			{ name: 'Sam Lee', email: 'sam@example.com', accountLabel: 'Google' },
			{ name: 'Samantha Ortiz', email: 'sortiz@example.com', accountLabel: 'Google' }
		],
		problems: []
	}),
	// Print: the window opens on a fixed page, and printing does nothing.
	print_open: none,
	print_document: () => ({ title: 'Sample', html: '<h1>Sample</h1><p>Printed text.</p>' }),
	print_run: none,
	secret_available: () => true,
	secret_store_kind: () => 'keychain',
	api_key_references: () => [],
	// No OAuth client in a test build, so Settings → Calendar offers no Google sign-in.
	// No skills installed: chat turns list none, Settings → Skills shows an empty list.
	skills_list: empty,
	skills_user_dir: () => '/e2e/skills',
	skills_shipped: empty,
	// The log viewer: nothing logged yet.
	get_app_logs: empty,
	image_engine_logs: empty,
	whisper_video_logs: empty,
	comfy_logs: empty,
	// Settings → Image generation asks whether to offer the bundled engine.
	image_engine_status: () => ({ status: { type: 'Stopped' }, model: null, available: true }),
	// No restore ran at this start (Settings → General → Backups).
	backup_restore_outcome: none,
	// A Back up job's Test connection: a server that takes files and holds none.
	backup_sftp_probe: (a) => ({
		hostKey: 'SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s',
		dir: `/home/${a?.user as string}/${a?.path as string}`,
		backups: 0
	}),
	// An SFTP job's backups on its server: one.
	backup_sftp_list: (a) => [
		{
			file: `${a?.path as string}/haruspex-backup-20261221-030000.tar.gz`,
			createdAt: '2026-12-21T03:00:00+00:00',
			appVersion: '0.3.2',
			withModels: false,
			secrets: 2,
			bytes: 412_000_000,
			encrypted: false
		}
	],
	backup_s3_probe: (a) => ({ place: `${a?.bucket as string} on s3.example.com`, backups: 0 }),
	// An S3 job's backups in its bucket: one.
	backup_s3_list: (a) => [
		{
			file: `${a?.prefix as string}/haruspex-backup-20261221-040000.tar.gz`,
			createdAt: '2026-12-21T04:00:00+00:00',
			appVersion: '0.3.2',
			withModels: false,
			secrets: null,
			bytes: 398_000_000,
			encrypted: false
		}
	],
	backup_drive_sign_in: () => ({ account: 'you@example.com' }),
	backup_drive_sign_in_cancel: () => null,
	backup_drive_probe: (a) => ({
		place: `${(a?.folder as string | null) ?? 'Haruspex backups'} in you@example.com's Google Drive`,
		account: 'you@example.com',
		backups: 0
	}),
	// A Drive job's backups in its folder: one, encrypted.
	backup_drive_list: () => [
		{
			file: 'haruspex-backup-20261221-050000.tar.gz.enc',
			createdAt: '2026-12-21T05:00:00+00:00',
			appVersion: '',
			withModels: false,
			secrets: null,
			bytes: 405_000_000,
			encrypted: true
		}
	],
	// Settings → General → Backups: two backups in every Back up job's folder.
	backup_list: (a) =>
		['20261220-030000', '20261219-030000'].map((stamp, i) => ({
			file: `${a?.path as string}/haruspex-backup-${stamp}.tar.gz`,
			createdAt: `2026-12-${20 - i}T03:00:00+00:00`,
			appVersion: '0.3.2',
			withModels: false,
			secrets: i === 0 ? 2 : null,
			bytes: 48_000_000,
			encrypted: false
		})),
	// Not in a repo: the guided-planning skill picker lists only user skills.
	skills_project_root: none,
	secret_get: none,
	mcp_catalog: empty,
	app_toolchest_probe: () => {
		throw new Error('Nothing answers at http://localhost:8080.');
	},
	// The connection a test puts in the settings: up at once.
	mcp_update_recover: empty,
	mcp_server_status: () => ({ type: 'Ready' }),
	mcp_connection_info: none,
	mcp_probe_companion: none,
	mcp_list_tools: empty,
	app_toolchest_status: () => ({ state: 'ready', detail: null }),
	deploy_templates: () => [
		{
			id: 'web-pocketbase',
			title: 'Web + PocketBase',
			description: 'With accounts and data.',
			supports_empty: true
		},
		{
			id: 'static',
			title: 'Static',
			description: 'A frontend with no backend.',
			supports_empty: true
		}
	],
	deploy_apps: () => ({ apps: ['game', 'notes'], limit: null, used: 0 }),
	deploy_provision_cancel: none,
	deploy_folder: () => ({
		repository: true,
		target: null,
		remote: null,
		branch: 'main',
		defaultBranch: 'main',
		branches: ['main']
	}),
	// Projects deploy nowhere until a test says so.
	deploy_state: none,
	deploy_publish_cancel: none,
	deploy_changes: () => ({ files: [], blocked: null }),
	mcp_runtimes_available: () => ({ node: true, npm: true, uv: true }),
	// No ffmpeg or melt in the e2e world: the video tools stay off.
	video_binaries_status: () => ({ ffmpeg: null, ffprobe: null, melt: null, hints: [] }),
	// Nothing bundled to put on the shell's PATH.
	media_shims_set: () => false,
	// Settings → Music generation: no songs kept yet.
	audio_cache_size: () => 0,
	// No cameras: none is watching.
	camera_watch_status: () => ({ running: [], errors: {} }),
	task_list: empty,
	task_take_notices: empty,
	whisper_video_model_path: none,
	// Push-to-talk, which always hears the same words.
	start_recording: none,
	stop_recording: () => ({ wav: [], silent: false }),
	speech_to_text_transcribe: () => ({ text: 'Add a table of hotels.', notice: null }),
	// Reading an answer aloud: silent, and over at once.
	tts_is_initialized: () => true,
	tts_synthesize_and_play: none,
	tts_is_playing: () => false,
	// Constant listening: a session that never hears anything.
	voice_listen_start: () => 1,
	voice_listen_stop: none,
	voice_listen_hold: none,
	// A spoken conversation, with everything it needs in place: the same.
	speech_to_text_ready: none,
	voice_turn_model_path: () => '/e2e/turn.onnx',
	pocket_tts_status: () => ({ unavailable: null, canCopy: false, copied: [] }),
	pocket_tts_download: () => true,
	tts_initialize: none,
	voice_conversation_start: () => 1,
	voice_conversation_stop: none,
	voice_conversation_say: none,
	voice_conversation_hush: none,
	voice_conversation_resume: none,
	voice_conversation_hold: none,
	download_status: none,
	remote_status: () => ({
		running: false,
		port: null,
		bind_all: false,
		sessions: 0,
		fingerprint: null
	}),
	remote_lan_address: none,

	comfy_model_catalogue: empty,
	comfy_can_install_directly: () => false,
	// ComfyUI, answered per path: one GPU and one SD checkpoint.
	comfy_json: (a) => {
		const path = (a?.call as { path?: string } | undefined)?.path ?? '';
		const loaders: Record<string, [string, string[]]> = {
			'/object_info/CheckpointLoaderSimple': ['ckpt_name', ['e2e-sd15.safetensors']],
			'/object_info/UNETLoader': ['unet_name', []]
		};
		if (path === '/system_stats') return { devices: [{ name: 'E2E GPU' }] };
		const loader = loaders[path];
		if (loader) {
			const cls = path.split('/').pop()!;
			return { [cls]: { input: { required: { [loader[0]]: [loader[1]] } } } };
		}
		throw new Error(`e2e: comfy_json has no fixture for ${path}`);
	},

	// Jobs: an in-memory database, so a job made in a test can be run.
	...JOBS_DB,
	jobs_list_active: empty,
	...HOME_DB,
	...EMAIL_DB,
	...NOTEBOOKS_DB,

	// The Code tab: an in-memory session table and a scripted project.
	...CODE_DB,

	// A terminal that spawns, draws one marked prompt, and takes writes: enough
	// for the Code tab's Open in Shell to paste into a new Shell tab, and for
	// the Shell's Open in Code to read its folder.
	shell_list_shells: empty,
	shell_spawn: () => ({ sessionId: 1, context: SHELL_CONTEXT }),
	// The assistant reads these each turn, and a detached shell window takes
	// over a PTY with its stashed chat and scrollback.
	shell_get_recent_history: empty,
	shell_pending_command: () => null,
	shell_take_chat: () => null,
	shell_take_scrollback: () => null,
	shell_get_scrollback: () => '',
	shell_get_recent_commands: empty,
	shell_mark_ready: none,
	shell_resize: none,
	// The assistant: as a Code session's agent.
	shell_send_turn: (a) => {
		const { sessionId } = (a as { req: { sessionId: string } }).req;
		return { sessionId, turnId: `shell-turn-${++shellTurns}` };
	},
	shell_steer_turn: () => true,
	shell_cancel_turn: () => true,
	shell_turn_outcome: none,
	shell_write: none,
	shell_get_context: () => ({
		context: SHELL_CONTEXT,
		current_cwd: '/e2e/project',
		marker_count: 2,
		completed_commands: 0,
		completed_total: 0,
		marker_total: 2,
		output_total: 0
	}),

	// Saved settings (persist.ts): no file yet, so the page's own
	// localStorage seeds it.
	webview_store_load: () => null,
	webview_store_seed: (args) => args?.items ?? {},
	webview_store_set: () => null,

	// Tools.
	proxy_search: () => [
		{
			title: 'Liver of Piacenza',
			url: 'https://en.wikipedia.org/wiki/Liver_of_Piacenza',
			snippet: 'A life-sized bronze model of a sheep’s liver covered in Etruscan inscriptions.'
		}
	]
};

/** The window's `invoke`, answered by `answer`. */
function installWindow(answer: Answer): void {
	mockWindows('main');
	// The flag the real runtime sets; code that picks IPC over `fetch` when
	// it is inside Tauri reads it (the ComfyUI client does).
	(globalThis as { isTauri?: boolean }).isTauri = true;
	mockIPC(answer, { shouldMockEvents: true });
}

/** The web API that Remote control serves, as far as the flows use it. */
function installHost(answer: Answer): E2eHooks['tell'] {
	const { fetch } = window;
	const streams = new Set<EventTarget>();
	let seq = 0;
	window.fetch = async (input, init) => {
		const { pathname } = new URL(input instanceof Request ? input.url : input, location.href);
		if (pathname === '/api/v1/session') {
			return Response.json(window.__e2eSession ?? { role: 'owner' });
		}
		if (pathname === '/api/v1/voice/ready') return Response.json({ ready: true, reason: null });
		const [, cmd] = /^\/api\/v1\/rpc\/(\w+)$/.exec(pathname) ?? [];
		if (!cmd) return fetch(input, init);
		try {
			const result = await answer(cmd, JSON.parse(String(init?.body ?? '{}')));
			return Response.json(result ?? null);
		} catch (e) {
			return Response.json({ error: String(e) }, { status: 500 });
		}
	};
	window.EventSource = class extends EventTarget {
		constructor() {
			super();
			streams.add(this);
			setTimeout(() => this.dispatchEvent(new MessageEvent('ready')));
		}
		close() {
			streams.delete(this);
		}
	} as unknown as typeof EventSource;
	return (event) => {
		const data = JSON.stringify({ seq: ++seq, event });
		for (const stream of streams) stream.dispatchEvent(new MessageEvent('core-event', { data }));
	};
}

export function installMocks(): void {
	const calls: E2eHooks['calls'] = [];
	const overrides = new Map<string, unknown>();
	const answer: Answer = (cmd, args) => {
		calls.push({ cmd, args: args as Args });
		if (overrides.has(cmd)) return overrides.get(cmd);
		const handler = TABLE[cmd];
		if (!handler) {
			const message = `e2e: no mock for IPC command "${cmd}" (src/lib/e2e/installMocks.ts)`;
			// Logged as well as thrown: app code often catches IPC errors and
			// carries on, and the fixture fails the test on this line.
			console.error(message);
			throw new Error(message);
		}
		return handler(args as Args);
	};
	let tell: E2eHooks['tell'] = () => {
		throw new Error('e2e: only a browser page has a stream of core events');
	};
	if (window.__e2eRuns === 'browser') tell = installHost(answer);
	else installWindow(answer);
	window.__e2e = { calls, mock: (cmd, value) => overrides.set(cmd, value), tell };
}
