/**
 * Shared test fixture builders for `asset-generation/*.test.ts`.
 */

import type { AssetEntry, AssetSpec, NormalizeProfile } from '#lib/assets/spec/types.ts';

export function makeProfile(over: Partial<NormalizeProfile> = {}): NormalizeProfile {
	return {
		target_size: 32,
		upscale: 16,
		palette_size: 16,
		palette: [],
		background: {
			color: 0xff00ffff,
			tolerance: 40,
			hue_tolerance_deg: 20,
			min_saturation: 90,
			min_value: 60,
			auto_detect: true
		},
		crop: { enabled: true, margin: 1, min_island_fraction: 0.05 },
		outline: { enabled: true, color: 0x1a1a1aff, width: 2 },
		checks: { alpha_min: 0.05, alpha_max: 0.95, entropy_min: 1, palette_distance_max: 0.15 },
		by_kind: {},
		...over
	} as NormalizeProfile;
}

export function makeEntry(id: string, over: Partial<AssetEntry> = {}): AssetEntry {
	return { id, kind: 'sprite', prompt: `a ${id}`, out: `out/${id}.png`, ...over };
}

export function makeSpec(over: Partial<AssetSpec> = {}): AssetSpec {
	return {
		version: 1,
		style: { prompt: 'flat pixel art' },
		anchor: { image: 'a/anchor.png', recipe: 'a/anchor.json' },
		normalize: makeProfile(),
		entries: [],
		...over
	};
}
