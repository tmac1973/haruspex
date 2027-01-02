/**
 * Where each API key is used, for Settings → API keys' "Used by" line and its
 * delete warning: Settings sections that hold a key id, saved servers, and
 * the jobs and Code sessions that name a key or follow a saved server's.
 */
import { callRpc } from '#lib/ipc/transport.ts';
import type { ApiKeyReference } from '#lib/ipc/gen/ApiKeyReference.ts';
import { getSettings, type AppSettings } from '#lib/stores/settings.ts';
import { findServer, listServers, serverKey, serverLabel } from '#lib/stores/savedServers.ts';

/** A list entry that may hold a key: an image, video or upscaler entry. */
interface KeyedEntry {
	name?: string;
	keyId?: string | null;
}

const entries = (list: unknown): KeyedEntry[] => (Array.isArray(list) ? list : []);

const count = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

function settingsUses(s: AppSettings): [string | null | undefined, string][] {
	const uses: [string | null | undefined, string][] = [];
	for (const e of entries(s.imageModels)) uses.push([e.keyId, `Image generation: ${e.name}`]);
	for (const e of entries(s.videoModels)) uses.push([e.keyId, `Video generation: ${e.name}`]);
	for (const e of entries(s.imageUpscalers)) uses.push([e.keyId, `Image upscaler: ${e.name}`]);
	for (const e of entries(s.videoUpscalers)) uses.push([e.keyId, `Video upscaler: ${e.name}`]);
	for (const e of entries(s.musicModels)) uses.push([e.keyId, `Music generation: ${e.name}`]);
	for (const e of entries(s.soundModels)) uses.push([e.keyId, `Sound effects: ${e.name}`]);
	for (const e of entries(s.model3dModels)) uses.push([e.keyId, `3D generation: ${e.name}`]);
	for (const e of entries(s.rigModels)) uses.push([e.keyId, `Rigging: ${e.name}`]);
	uses.push([s.speechServerApiKeyId, 'Speech engine']);
	const search = s.codeHelperConfig?.search as { rerank?: { keyId?: unknown } } | undefined;
	const rerankKey = search?.rerank?.keyId;
	uses.push([typeof rerankKey === 'string' ? rerankKey : null, 'Search helper']);

	const inf = s.inferenceBackend;
	const active = inf.mode === 'remote' ? serverKey(inf.remoteBaseUrl) : '';
	for (const srv of listServers(inf, { includeHidden: true })) {
		const label = srv.hidden
			? 'OpenRouter'
			: serverKey(srv.url) === active
				? 'Inference'
				: `Server: ${serverLabel(srv)}`;
		uses.push([srv.apiKeyId, label]);
	}
	return uses;
}

/**
 * Each key id's uses, as labels. A job or session counts toward a key when
 * it names it, or names none and runs on a saved server that has it.
 */
export function keyUsageLabels(s: AppSettings, refs: ApiKeyReference[]): Map<string, string[]> {
	const out = new Map<string, string[]>();
	const add = (id: string | null | undefined, label: string) => {
		if (!id) return;
		const list = out.get(id) ?? [];
		if (!list.includes(label)) list.push(label);
		out.set(id, list);
	};
	for (const [id, label] of settingsUses(s)) add(id, label);

	const runs = new Map<string, { jobs: number; sessions: number }>();
	for (const r of refs) {
		const id = r.apiKeyId ?? findServer(s.inferenceBackend, r.baseUrl)?.apiKeyId;
		if (!id) continue;
		const n = runs.get(id) ?? { jobs: 0, sessions: 0 };
		if (r.kind === 'code_session') n.sessions++;
		else n.jobs++;
		runs.set(id, n);
	}
	for (const [id, n] of runs) {
		if (n.jobs) add(id, count(n.jobs, 'job', 'jobs'));
		if (n.sessions) add(id, count(n.sessions, 'Code session', 'Code sessions'));
	}
	return out;
}

/** Every key's uses, reading the jobs and Code sessions from the database. */
export async function allKeyUsages(): Promise<Map<string, string[]>> {
	let refs: ApiKeyReference[] = [];
	try {
		const got = await callRpc<ApiKeyReference[]>('api_key_references');
		if (Array.isArray(got)) refs = got;
	} catch (e) {
		// Settings' own uses still show; the jobs and sessions are left out.
		console.warn('api_key_references failed:', e);
	}
	return keyUsageLabels(getSettings(), refs);
}

/** One key's uses. */
export async function keyUsages(id: string): Promise<string[]> {
	return (await allKeyUsages()).get(id) ?? [];
}
