/**
 * The two lists Settings → 3D generation keeps, each one model on one server
 * in the order its tool tries them: editing them, and asking a model's server
 * about it.
 */

import { createGenerationEntryStore } from '#lib/generation/entryStore.ts';
import { getSettings, updateSettings } from '#lib/stores/settings.ts';
import { toolchestServer } from '#lib/toolchest/kind.ts';
import type { ToolchestInstance } from '#lib/toolchest/models.ts';
import type { ProbeResult } from '#lib/image/backend.ts';
import type {
	Model3dBackendKind,
	Model3dCaps,
	Model3dEntry,
	Model3dKind
} from '#lib/model3d/types.ts';

export const MODEL3D_BACKEND_LABEL: Record<Model3dBackendKind, string> = {
	'llama-toolchest': 'llama-toolchest'
};

/** Each list's store. */
export const model3dStores = {
	'3d': createGenerationEntryStore<Model3dBackendKind, Model3dCaps>({
		read: () => getSettings().model3dModels,
		write: (model3dModels) => updateSettings({ model3dModels }),
		defaultName: (e) => e.model.trim() || '3D model'
	}),
	rig: createGenerationEntryStore<Model3dBackendKind, Model3dCaps>({
		read: () => getSettings().rigModels,
		write: (rigModels) => updateSettings({ rigModels }),
		defaultName: (e) => e.model.trim() || 'Rigging model'
	})
};

/** What an instance's `/v1/models` entry says it makes. */
export function model3dCapsOf(i: ToolchestInstance | undefined): Model3dCaps {
	return {
		maxResolution: i?.model3d?.maxResolution ?? null,
		boneNames: i?.model3d?.boneNames ?? null
	};
}

const BONE_NAMES: Record<string, string> = { mixamo: 'Mixamo', godot: 'Godot' };

/** "Up to resolution 1536" or "Mixamo or Godot bone names", for the list. */
export function model3dCapabilityLine(caps: Model3dCaps): string | null {
	const parts: string[] = [];
	if (caps.maxResolution) parts.push(`Up to resolution ${caps.maxResolution}`);
	const names = (caps.boneNames ?? []).flatMap((n) => BONE_NAMES[n] ?? []);
	if (names.length) parts.push(`${names.join(' or ')} bone names`);
	return parts.length ? parts.join(', ') : null;
}

/** Ask an entry's server about it; `caps` only when it answered. */
export async function probeModel3dEntry(
	kind: Model3dKind,
	entry: Model3dEntry
): Promise<{ result: ProbeResult; instances: ToolchestInstance[]; caps: Model3dCaps | null }> {
	const server = toolchestServer(kind, () => ({
		baseUrl: entry.url,
		keyId: entry.keyId,
		modelId: entry.model
	}));
	const result = await server.probe();
	return {
		result,
		instances: server.seen(),
		caps: result.ok ? model3dCapsOf(server.chosen()) : null
	};
}
