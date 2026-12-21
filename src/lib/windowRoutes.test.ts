import { describe, expect, it } from 'vitest';
import { isDetachedRoute, isPageOnlyRoute, rendersAgentModals } from './windowRoutes';

describe('window routes', () => {
	it('treats detached Shell, Code and editor windows as detached', () => {
		for (const id of ['/shell/[id]', '/code/[id]', '/editor', '/preview', '/print'])
			expect(isDetachedRoute(id)).toBe(true);
		for (const id of ['/', '/settings', null]) expect(isDetachedRoute(id)).toBe(false);
	});

	it('shows approval modals in detached Shell and Code windows, not editors', () => {
		expect(rendersAgentModals('/shell/[id]')).toBe(true);
		expect(rendersAgentModals('/code/[id]')).toBe(true);
		expect(rendersAgentModals('/editor')).toBe(false);
		expect(rendersAgentModals('/preview')).toBe(false);
	});

	it('starts nothing in preview and print windows, which run no agent', () => {
		expect(isPageOnlyRoute('/preview')).toBe(true);
		expect(isPageOnlyRoute('/print')).toBe(true);
		for (const id of ['/', '/editor', '/shell/[id]', '/code/[id]', null])
			expect(isPageOnlyRoute(id)).toBe(false);
	});
});
