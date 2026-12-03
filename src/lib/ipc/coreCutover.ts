/**
 * Runtime switch enabling live `haruspex-core` Rust execution for Desktop
 * (Tauri) and Remote Browser sessions while keeping legacy Vitest/E2E mocks
 * intact until Phase 07 deletes the old TS loop.
 */
export function isCoreCutoverActive(): boolean {
	if (typeof window !== 'undefined' && '__e2e' in window) return false;
	return !import.meta.env?.VITEST;
}
