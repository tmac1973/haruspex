import { invoke } from '@tauri-apps/api/core';
import { rpc } from '#lib/ipc/rpc.ts';
import type { DownloadProgress } from '#lib/ipc/gen/DownloadProgress.ts';
import { downloadModelWithProgress } from '#lib/models/download.ts';
import type { ModelInfo } from '#lib/ipc/gen/ModelInfo.ts';
import type { SidecarStatus } from '#lib/ipc/gen/SidecarStatus.ts';
import { errMessage, isAbortError } from '#lib/utils/error.ts';
import { sleep } from '#lib/utils/async.ts';
import { readSseData } from '#lib/api.ts';
import { fetchModelForDefault } from '#lib/stores/memory.svelte.ts';
import { PORTS, baseUrl } from '#lib/ports.ts';
import { localServerKey, localServerKeyReady } from '#lib/inference/localServerKey.ts';
import { splitServerArgs } from '#lib/inference/serverArgs.ts';
import { activeModelId, recommendLean, type LeanReason } from '#lib/lean/recommend.ts';
import { parseParamsB } from '#lib/agent/mcpBudget.ts';
import {
	getActiveLocalModelFilename,
	getSettings,
	markLeanHinted,
	setActiveLocalModel,
	updateSettings,
	type KvCacheQuant
} from '#lib/stores/settings.ts';

export type SetupStep = 'welcome' | 'hardware' | 'download' | 'test' | 'remote' | 'mode' | 'done';
export type TestResult = 'pending' | 'running' | 'success' | 'error';

export interface HardwareInfo {
	gpu_available: boolean;
	gpu_name: string | null;
	gpu_api: string | null;
	/** For integrated graphics, the system memory Vulkan lets the GPU use. */
	gpu_vram_mb: number | null;
	/** The memory the recommendation was sized for: the VRAM, or on a Mac the
	 *  smaller of Metal's share and the RAM free now. */
	model_memory_mb: number | null;
	/** Shares system memory (integrated graphics or an APU). */
	gpu_integrated: boolean;
	/** Integrated and too slow for a large model, so a small one is recommended. */
	gpu_integrated_slow: boolean;
	total_ram_mb: number;
	available_ram_mb: number;
	recommended_quant: string;
	recommended_context_size: number;
	/** Multi-token prediction stays on, unless its draft context would leave
	 *  the desktop too little VRAM at that context (`models::wizard_mtp_for`). */
	recommended_mtp: boolean;
	/** The recommended model runs with part of itself in system RAM, so
	 *  picking it turns "Let models use system RAM" on
	 *  (`hardware::spill_recommendation`). */
	recommended_spill: boolean;
	/** The context was sized with "Keep the vision projector in system RAM"
	 *  on and this KV cache (`hardware::COMPACT_MODEL`), so picking the
	 *  recommended model sets both. */
	recommended_projector_in_ram: boolean;
	recommended_kv_cache_quant: KvCacheQuant;
	/** A bigger MoE model to offer beside the recommendation. `spill`: with
	 *  its experts in system RAM (`hardware::offload_alternative`); otherwise
	 *  whole, on integrated graphics, where it runs about as fast as the
	 *  small model (`hardware::integrated_alternative`). */
	offload_alternative: { model_id: string; context_size: number; spill: boolean } | null;
}

// ts-rs-generated mirrors of the Rust structs, re-exported so existing
// import paths keep working.
export type { DownloadProgress, ModelInfo };

let step = $state<SetupStep>('welcome');
let hardware = $state<HardwareInfo | null>(null);
let selectedModel = $state('Qwen3.5-9B-IQ4_NL');
// True while the selection is the offload alternative this wizard turned
// "Let models use system RAM" on for. Picking another model turns it back
// off — but only then, so re-running the wizard never clears a switch the
// user set themselves in Settings.
let offloadChosen = $state(false);
let downloadProgress = $state<DownloadProgress | null>(null);
let downloadError = $state<string | null>(null);
let testResult = $state<TestResult>('pending');
let testResponse = $state('');
let testStatusMessage = $state('');
let models = $state<ModelInfo[]>([]);
// The Lean or Full step: what is picked, why lean was recommended, and
// whether the step came from the remote path (which finishes differently).
let leanChoice = $state(false);
let leanReason = $state<LeanReason>(null);
let modeRemote = $state(false);
// The model the step judged, which lean mode is chosen (or not) for.
let modeModelId: string | null = null;
// The model and context this wizard run last started the server with. A
// server already up when the wizard was opened from Settings holds the old
// model and context, so the first test restarts it; later retries don't.
let serverStartedWith: string | null = null;

export function getStep(): SetupStep {
	return step;
}
export function getHardware(): HardwareInfo | null {
	return hardware;
}
export function getSelectedModel(): string {
	return selectedModel;
}
export function getDownloadProgress(): DownloadProgress | null {
	return downloadProgress;
}
export function getDownloadError(): string | null {
	return downloadError;
}
export function getTestResult(): TestResult {
	return testResult;
}
export function getTestResponse(): string {
	return testResponse;
}
export function getTestStatusMessage(): string {
	return testStatusMessage;
}
export function getModels(): ModelInfo[] {
	return models;
}

export function getLeanChoice(): boolean {
	return leanChoice;
}
export function setLeanChoice(lean: boolean): void {
	leanChoice = lean;
}
export function getLeanReason(): LeanReason {
	return leanReason;
}
export function isModeRemote(): boolean {
	return modeRemote;
}

/**
 * Go to the Lean or Full step, with the recommendation picked. The local
 * path's model is active by now, and runs on this machine; the remote
 * path's is the one in its form, and runs elsewhere, so hardware says
 * nothing about it.
 */
export function enterModeStep(remote: boolean, remoteModelId: string | null = null): void {
	modeModelId = remote ? remoteModelId : activeModelId();
	const rec = recommendLean({ modelId: modeModelId, hardware: remote ? null : hardware });
	leanChoice = rec.lean;
	leanReason = rec.reason;
	modeRemote = remote;
	step = 'mode';
}

/**
 * Largest model (in billions of total parameters) that gets Code & Shell step
 * limits turned on automatically during first-run setup. Small models (4B–12B)
 * are more prone to non-identical wandering; turning the soft checkpoint on
 * once at setup gives them a clean sanity check without overriding later edits.
 */
export const SMALL_MODEL_STEP_LIMIT_MAX_PARAMS_B = 12;

/**
 * Save the step's choice. The offer has been made, so no notice repeats it,
 * and the model it was made for never gets the badge's full-app hint.
 *
 * On first-run setup (`!leanNoticeShown`) with a small model (≤ 12B total
 * params), also enables Code & Shell step limits once so small models get a
 * checkpoint pause by default. Re-running the wizard later leaves the user's
 * step-limit toggles alone.
 */
export function confirmMode(): void {
	const firstRun = !getSettings().leanNoticeShown;
	const params = parseParamsB(modeModelId);
	const enableSmallModelLimits =
		firstRun && params !== null && params <= SMALL_MODEL_STEP_LIMIT_MAX_PARAMS_B;
	markLeanHinted(modeModelId);
	updateSettings({
		leanMode: leanChoice,
		leanNoticeShown: true,
		...(enableSmallModelLimits
			? { codeMaxIterationsEnabled: true, shellMaxIterationsEnabled: true }
			: {})
	});
}

export function setStep(s: SetupStep): void {
	step = s;
}

export function isOffloadChosen(): boolean {
	return offloadChosen;
}

/** The projector and KV-cache settings the recommendation was sized for,
 *  or, for any other model, the defaults back. Only touches them when the
 *  wizard set them, so a choice made before re-running setup stays. */
function applyCompact(on: boolean): void {
	if (!hardware?.recommended_projector_in_ram) return;
	updateSettings(
		on
			? {
					visionProjectorInSystemRam: true,
					kvCacheQuant: hardware.recommended_kv_cache_quant
				}
			: { visionProjectorInSystemRam: false, kvCacheQuant: 'q8_0' }
	);
}

/** Pick the hardware step's alternative: the MoE at its context, with "Let
 *  models use system RAM" on when its experts go there (`spill`). The
 *  integrated-graphics one leaves that switch as it was. */
export function chooseOffloadAlternative(): void {
	const alt = hardware?.offload_alternative;
	if (!alt) return;
	selectedModel = alt.model_id;
	offloadChosen = true;
	applyCompact(false);
	updateSettings(
		alt.spill
			? { allowSpillToSystemRam: true, contextSize: alt.context_size }
			: { contextSize: alt.context_size }
	);
}

export async function setSelectedModel(id: string): Promise<void> {
	selectedModel = id;
	if (offloadChosen) {
		offloadChosen = false;
		if (hardware?.offload_alternative?.spill) updateSettings({ allowSpillToSystemRam: false });
	}
	// Sized for RAM spill, which `recommended_context_size` (GPU only) can't redo.
	if (hardware?.recommended_spill) {
		const {
			recommended_quant: rec,
			recommended_context_size: ctx,
			recommended_mtp: mtp
		} = hardware;
		updateSettings({ allowSpillToSystemRam: id === rec });
		if (id === rec) return updateSettings({ contextSize: ctx, mtpEnabled: mtp });
	}
	// Sized for the compact settings, which `recommended_context_size` can't redo.
	if (hardware?.recommended_projector_in_ram) {
		const rec = hardware.recommended_quant;
		applyCompact(id === rec);
		if (id === rec) {
			return updateSettings({
				contextSize: hardware.recommended_context_size,
				mtpEnabled: hardware.recommended_mtp
			});
		}
	}
	// Re-derive the recommended context for the newly chosen model — picking a
	// larger model than the hardware recommendation needs a smaller context to
	// stay within VRAM, so we can't keep the recommended model's value.
	await applyRecommendedContext(id);
}

/** Compute the recommended context for `modelId` against detected VRAM and
 * persist it as the active context size. Falls back silently on error. */
async function applyRecommendedContext(modelId: string): Promise<void> {
	try {
		const ctx = await invoke<number>('recommended_context_size', {
			modelId,
			vramMb: hardware?.model_memory_mb ?? null
		});
		const mtpEnabled = await rpc.models_wizard_mtp({
			modelId,
			vramMb: hardware?.model_memory_mb ?? null,
			contextSize: ctx
		});
		updateSettings({ contextSize: ctx, mtpEnabled });
	} catch (e) {
		console.warn('Context recommendation failed:', e);
	}
}

export async function detectHardware(): Promise<void> {
	try {
		hardware = await invoke<HardwareInfo>('hardware_detect');
		selectedModel = hardware.recommended_quant;
		updateSettings({
			contextSize: hardware.recommended_context_size,
			mtpEnabled: hardware.recommended_mtp,
			...(hardware.recommended_spill ? { allowSpillToSystemRam: true } : {})
		});
		applyCompact(true);
		models = await invoke<ModelInfo[]>('list_models');
	} catch (e) {
		console.error('Hardware detection failed:', e);
	}
}

export async function startDownload(): Promise<void> {
	downloadProgress = { downloaded: 0, total: 0, speed_bps: 0, stage: 'Starting...' };
	downloadError = null;

	try {
		const path = await downloadModelWithProgress(selectedModel, (p) => (downloadProgress = p));
		// Test the model just fetched, not whichever was active before.
		setActiveLocalModel(path);
		step = 'test';
		void runTestQuery();
	} catch (e) {
		const msg = errMessage(e);
		if (msg.includes('cancelled')) {
			downloadProgress = null;
		} else {
			downloadError = msg;
		}
	}
}

/** Skip the download for a model already on disk: make it the active one
 *  and go straight to the test. */
export async function useDownloadedModel(): Promise<void> {
	const model = models.find((m) => m.id === selectedModel);
	if (!model) return;
	const path = await invoke<string | null>('get_active_model_path', {
		preferredFilename: model.filename
	});
	if (path) setActiveLocalModel(path);
	step = 'test';
	void runTestQuery();
}

export async function cancelDownload(): Promise<void> {
	try {
		await invoke('cancel_download');
	} catch {
		// ignore
	}
	downloadProgress = null;
}

export async function importModel(path: string): Promise<boolean> {
	try {
		await invoke('import_model', { path });
		return true;
	} catch (e) {
		downloadError = errMessage(e);
		return false;
	}
}

/** The extra-arguments setting as `start_server` takes it. */
function extraArgsOrNull(text: string): string[] | null {
	const args = splitServerArgs(text);
	return args.length > 0 ? args : null;
}

export async function runTestQuery(): Promise<void> {
	// Every local path through the wizard lands here; the remote path calls
	// it from finishRemoteSetup.
	void fetchModelForDefault();
	testResult = 'running';
	testResponse = '';
	testStatusMessage = 'Looking for model...';

	try {
		const modelPath = await invoke<string | null>('get_active_model_path', {
			preferredFilename: getActiveLocalModelFilename() || null
		});
		if (!modelPath) {
			testStatusMessage = 'No model found.';
			testResult = 'error';
			return;
		}
		setActiveLocalModel(modelPath);

		// Only start the server if it isn't already running what this run
		// chose. start_server always stops-and-restarts, which on slow
		// integrated graphics means 1-2 minutes of model loading per retry —
		// that turned every retry into another wait + timeout cycle.
		const settings = getSettings();
		const wanted = `${modelPath}|${settings.contextSize}`;
		const initialStatus = await invoke<SidecarStatus>('get_server_status');
		const alreadyReady = initialStatus.type === 'Ready' && serverStartedWith === wanted;
		if (!alreadyReady) {
			testStatusMessage = 'Starting the AI model (this may take a minute)...';
			serverStartedWith = wanted;
			// Same preferences every later start passes, so the first run
			// loads the model the way the app will from then on.
			await invoke('start_server', {
				modelPath,
				ctxSize: settings.contextSize,
				mtp: settings.mtpEnabled,
				mmprojOnCpu: settings.visionProjectorInSystemRam,
				ramOffload: settings.allowSpillToSystemRam,
				parallel: settings.localParallelSlots,
				kvCacheQuant: settings.kvCacheQuant,
				extraArgs: extraArgsOrNull(settings.llamaServerExtraArgs)
			});
		}

		const ready = await waitForServerReady(alreadyReady);
		if (!ready.ok) {
			testStatusMessage = ready.message;
			testResult = 'error';
			return;
		}

		testStatusMessage = 'Model loaded! Sending test message...';
		await streamTestMessage();
	} catch (e) {
		testStatusMessage = `Error: ${errMessage(e)}`;
		testResult = 'error';
	}
}

type ServerReadyOutcome = { ok: true } | { ok: false; message: string };

/**
 * Poll get_server_status every 500ms (up to 5 minutes) until the model
 * reports Ready, surfacing an elapsed-time message each tick. Returns
 * immediately when `alreadyReady`. The generous timeout matches glacial
 * prompt eval on slow integrated GPUs.
 */
async function waitForServerReady(alreadyReady: boolean): Promise<ServerReadyOutcome> {
	if (alreadyReady) return { ok: true };
	for (let i = 0; i < 600; i++) {
		await sleep(500);
		const status = await invoke<SidecarStatus>('get_server_status');
		if (status.type === 'Ready') return { ok: true };
		if (status.type === 'Error') {
			return { ok: false, message: `Server error: ${status.message || 'unknown'}` };
		}
		// Update message with elapsed time.
		const elapsed = Math.floor((i + 1) / 2);
		testStatusMessage = `Loading model... (${elapsed}s)`;
	}
	return { ok: false, message: 'Server took too long to start.' };
}

/**
 * Send the streaming test completion and record the result.
 *
 * Uses a STREAMING request so the test works on slow integrated GPUs
 * where generating 200 tokens can easily take several minutes. We see
 * the first token as soon as the model starts emitting and reset an
 * idle-timeout watchdog on each chunk, so the test only fails if the
 * model truly stops producing output.
 *
 * The first chunk can take a long time on slow hardware: prompt eval
 * (processing the system prompt + warming up KV cache) runs before any
 * token is generated. On an Intel UHD iGPU this can be 60-180 seconds.
 * We use a generous 5-minute initial timeout that applies until first
 * byte, then a 30s idle timeout once tokens start flowing.
 */
async function streamTestMessage(): Promise<void> {
	const controller = new AbortController();
	const FIRST_CHUNK_TIMEOUT_MS = 5 * 60 * 1000; // 5 minutes for first byte
	const IDLE_TIMEOUT_MS = 30 * 1000; // 30s between chunks once flowing
	let firstChunkSeen = false;
	let idleTimer = setTimeout(() => controller.abort(), FIRST_CHUNK_TIMEOUT_MS);
	const resetIdleTimer = () => {
		clearTimeout(idleTimer);
		const ms = firstChunkSeen ? IDLE_TIMEOUT_MS : FIRST_CHUNK_TIMEOUT_MS;
		idleTimer = setTimeout(() => controller.abort(), ms);
	};

	try {
		await localServerKeyReady();
		const response = await fetch(`${baseUrl(PORTS.llama)}/v1/chat/completions`, {
			method: 'POST',
			headers: {
				'Content-Type': 'application/json',
				Authorization: `Bearer ${localServerKey() ?? ''}`
			},
			body: JSON.stringify({
				model: 'default',
				messages: [
					{
						role: 'user',
						content: 'Hello! Can you introduce yourself in one sentence?'
					}
				],
				stream: true,
				stream_options: { include_usage: true },
				max_tokens: 200
			}),
			signal: controller.signal
		});

		if (!response.ok) {
			clearTimeout(idleTimer);
			testStatusMessage = `Server returned error ${response.status}`;
			testResult = 'error';
			return;
		}

		const collected = await readSseContent(
			response.body!.getReader(),
			() => {
				firstChunkSeen = true;
				resetIdleTimer();
			},
			() => {
				testStatusMessage = 'Model is responding...';
			}
		);
		clearTimeout(idleTimer);

		testResponse = collected;
		testResult = collected ? 'success' : 'error';
		if (!collected) {
			testStatusMessage = 'Model returned an empty response.';
		}
	} catch (e) {
		clearTimeout(idleTimer);
		if (isAbortError(e)) {
			testStatusMessage =
				'The model is responding very slowly. This is normal for integrated graphics — you can skip the test and try chatting normally.';
		} else {
			testStatusMessage = `Error: ${errMessage(e)}`;
		}
		testResult = 'error';
	}
}

/**
 * Read an OpenAI-style SSE completion stream to completion and return the
 * concatenated content. As soon as ANY content (text or reasoning) is
 * seen the model is known to be working — `onChunk` fires per network
 * chunk (to reset the idle watchdog) and `onFirstToken` fires once the
 * first non-empty delta arrives. Malformed chunks are ignored.
 */
async function readSseContent(
	reader: ReadableStreamDefaultReader<Uint8Array>,
	onChunk: () => void,
	onFirstToken: () => void
): Promise<string> {
	let collected = '';
	let firstTokenSeen = false;
	for await (const data of readSseData(reader, onChunk)) {
		const text = parseSseDelta(data);
		if (text) {
			collected += text;
			if (!firstTokenSeen) {
				firstTokenSeen = true;
				onFirstToken();
			}
		}
	}
	return collected;
}

/**
 * Extract the delta content (text or reasoning) from one SSE `data:`
 * payload, or null for empty deltas and malformed JSON. Framing (keep-alives,
 * `[DONE]`, non-data lines) is handled by `readSseData`.
 */
function parseSseDelta(data: string): string | null {
	try {
		const parsed = JSON.parse(data);
		const delta = parsed.choices?.[0]?.delta;
		return delta?.content || delta?.reasoning_content || null;
	} catch {
		// ignore malformed chunks
		return null;
	}
}

export function resetSetup(): void {
	step = 'welcome';
	hardware = null;
	selectedModel = 'Qwen3.5-9B-IQ4_NL';
	offloadChosen = false;
	downloadProgress = null;
	downloadError = null;
	testResult = 'pending';
	testResponse = '';
	testStatusMessage = '';
	serverStartedWith = null;
	leanChoice = false;
	leanReason = null;
	modeRemote = false;
	modeModelId = null;
}
