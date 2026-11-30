import { describe, it, expect, vi } from 'vitest';

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore({}, '')
);
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings: () => ({ proxy: { mode: 'none', url: '', bypass: '' } }),
		hasEnabledEmailAccount: () => false,
		hasEnabledCalendarAccount: () => false,
		hasEnabledContactsAccount: () => false
	})
);

import { ensureUrlScheme, isToolErrorResult, toolInvokeError, writeOutsideLimit } from './_helpers';
import { toolError } from './types';

describe('isToolErrorResult', () => {
	it('detects the toolError JSON envelope', () => {
		expect(isToolErrorResult(toolError('fs_write_slides failed: boom'))).toBe(true);
		expect(isToolErrorResult('{"error":"Parent directory does not exist"}')).toBe(true);
	});

	it('detects Error: and lint-failure prefixes', () => {
		expect(isToolErrorResult('Error: NameError: x is not defined')).toBe(true);
		expect(isToolErrorResult('Lint failed before running (ruff caught 1 issue)...')).toBe(true);
	});

	it('detects fetch failure prefixes', () => {
		expect(isToolErrorResult('Failed to fetch https://x: timeout')).toBe(true);
		expect(isToolErrorResult('Paywalled: subscription required')).toBe(true);
	});

	it('does not flag successful results', () => {
		expect(isToolErrorResult('Wrote: deck.pptx')).toBe(false);
		expect(isToolErrorResult('{"images":[]}')).toBe(false);
		expect(isToolErrorResult('Stdout:\nhello')).toBe(false);
		expect(isToolErrorResult(undefined)).toBe(false);
		expect(isToolErrorResult('')).toBe(false);
	});

	it('does not flag prose that merely mentions errors', () => {
		expect(isToolErrorResult('The page discusses Error: handling in Rust')).toBe(false);
	});
});

describe('ensureUrlScheme', () => {
	it('prepends https:// to scheme-less host URLs', () => {
		expect(ensureUrlScheme('example.com/page')).toBe('https://example.com/page');
		expect(ensureUrlScheme('www.nytimes.com/2026/01/01/x.html')).toBe(
			'https://www.nytimes.com/2026/01/01/x.html'
		);
		expect(ensureUrlScheme('sub.domain.co.uk')).toBe('https://sub.domain.co.uk');
	});

	it('leaves URLs with a scheme untouched', () => {
		expect(ensureUrlScheme('https://example.com')).toBe('https://example.com');
		expect(ensureUrlScheme('http://localhost:8080/x')).toBe('http://localhost:8080/x');
	});

	it('leaves non-URL-shaped strings untouched', () => {
		expect(ensureUrlScheme('not a url')).toBe('not a url');
		expect(ensureUrlScheme('filename.txt')).toBe('https://filename.txt'); // host-shaped — backend rejects
		expect(ensureUrlScheme('')).toBe('');
	});
});

describe('unknown-tool nearest-match hint', () => {
	it('suggests the closest registered tool name', async () => {
		// Side-effect import registers the email tools in the shared registry.
		await import('./email');
		const { executeTool } = await import('./registry');
		const out = await executeTool('email_list_recents', {}, {
			workingDir: null,
			shellMode: false
		} as never);
		expect(out.result).toContain('Unknown tool: email_list_recents');
		expect(out.result).toContain('Did you mean email_list_recent?');
	});

	it('stays silent when nothing is close', async () => {
		const { executeTool } = await import('./registry');
		const out = await executeTool('launch_rocket', {}, {
			workingDir: null,
			shellMode: false
		} as never);
		expect(out.result).toContain('Unknown tool: launch_rocket');
		expect(out.result).not.toContain('Did you mean');
	});
});

describe('toolInvokeError', () => {
	const error = (e: unknown) => JSON.parse(toolInvokeError('fs_read_text', e)).error as string;

	it('passes an ordinary failure through as it is', () => {
		expect(error(new Error('disk full'))).toBe('fs_read_text failed: disk full');
	});

	it('says what to tell the user when a path is outside the working directory', () => {
		const msg = error('path escapes working directory');
		expect(msg).toMatch(
			/^fs_read_text failed: path escapes working directory\. File tools only reach/
		);
		expect(msg).toContain('copy the file into the working directory');
		expect(msg).toContain('the folder icon in the chat box');
		// #1116: a job's own scratch files have somewhere to go.
		expect(msg).toContain('goes in the scratch folder your instructions name');
	});
});

describe('writeOutsideLimit', () => {
	const limited = (writablePaths?: string[]) => ({
		workingDir: '/proj',
		shellMode: false,
		writablePaths
	});
	const refusal = (path: string) =>
		`You may write only: assets/crate.js, assets/crate.glb. Write ${path}'s content into one of those instead.`;
	const two = limited(['assets/crate.js', './assets/crate.glb']);

	it('allows anything when the turn has no limit', () => {
		expect(writeOutsideLimit(limited(), 'src/main.ts')).toBeNull();
	});

	it('allows a path on the list, however it is spelled', () => {
		expect(writeOutsideLimit(two, 'assets/crate.js')).toBeNull();
		expect(writeOutsideLimit(two, './assets/crate.js')).toBeNull();
		expect(writeOutsideLimit(two, 'assets/crate.glb')).toBeNull();
		expect(writeOutsideLimit(two, 'assets/../assets/crate.js')).toBeNull();
		expect(writeOutsideLimit(two, '/proj/assets/crate.glb')).toBeNull();
	});

	it('refuses a sibling, a parent folder and another extension', () => {
		const list = limited(['assets/crate.js', 'assets/crate.glb']);
		expect(writeOutsideLimit(list, 'assets/barrel.js')).toBe(refusal('assets/barrel.js'));
		expect(writeOutsideLimit(list, 'assets')).toBe(refusal('assets'));
		expect(writeOutsideLimit(list, 'assets/crate.ts')).toBe(refusal('assets/crate.ts'));
		expect(writeOutsideLimit(list, 'Assets/crate.js')).toBe(refusal('Assets/crate.js'));
	});

	it('refuses a path outside the folder', () => {
		expect(writeOutsideLimit(two, '../other/assets/crate.js')).not.toBeNull();
		expect(writeOutsideLimit(two, '/etc/crate.js')).not.toBeNull();
	});
});
