import { defineConfig } from 'vitest/config';
import { sveltekit } from '@sveltejs/kit/vite';
import { svelteTesting } from '@testing-library/svelte/vite';
import kitConfig from './sveltekit.config.js';

export default defineConfig({
	// svelteTesting() resolves Svelte to its client (browser) build under
	// jsdom — without it component mount() fails with SSR lifecycle errors —
	// and auto-cleans the DOM between tests.
	plugins: [sveltekit(kitConfig), svelteTesting()],
	test: {
		include: ['src/**/*.test.ts', 'e2e/fake-llm/**/*.test.ts', 'scripts/drive/**/*.test.ts'],
		environment: 'jsdom',
		globals: true,
		// Repairs `localStorage` when Node's own inert Web Storage global
		// shadows jsdom's (Node >= 24), and mocks `@tauri-apps/api/core` for
		// every file (a file's own vi.mock or vi.unmock wins) — see the file.
		setupFiles: ['./vitest.setup.ts'],
		// The 3D core is a package: transform it, so a test's vi.mock of one
		// of its modules reaches the core's own imports of it.
		server: { deps: { inline: ['3d_model_checker_core'] } },
		// Replay a failing order with --sequence.seed=<the seed Vitest prints>.
		sequence: { shuffle: true }
	}
});
