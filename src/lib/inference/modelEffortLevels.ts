import { modelTraitsFromId } from '#lib/inference/descriptor.ts';
import type { RemoteReasoningCaps } from '#lib/stores/settings.ts';

/** A model's effort levels for its reasoning list: probed, else known by its id or file name. */
export function modelEffortLevels(
	modelId: string,
	caps: RemoteReasoningCaps | null | undefined
): string[] {
	const probed = caps?.supported ? (caps.effort_levels ?? []) : [];
	return probed.length > 0 ? probed : (modelTraitsFromId(modelId)?.effort?.levels ?? []);
}
