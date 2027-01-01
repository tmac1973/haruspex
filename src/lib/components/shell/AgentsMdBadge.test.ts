import { afterEach, describe, it, expect, vi } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/svelte';
import { __setTransportRuntimeForTest } from '#lib/ipc/transport.ts';

import AgentsMdBadge from './AgentsMdBadge.svelte';

const agentsMd = { files: ['AGENTS.md'], text: 'x', truncated: false, totalBytes: 1 };

afterEach(() => __setTransportRuntimeForTest(null));

describe('AgentsMdBadge', () => {
	it('opens to show the repo, and stops using it on request', async () => {
		const onIgnore = vi.fn();
		render(AgentsMdBadge, { agentsMd, root: '/code/repo', onIgnore });
		expect(screen.queryByRole('dialog')).toBeNull();

		await fireEvent.click(screen.getByText('AGENTS.md'));
		screen.getByText('/code/repo');
		await fireEvent.click(screen.getByText("Stop using this repo's instructions"));
		expect(onIgnore).toHaveBeenCalledOnce();
		expect(screen.queryByRole('dialog')).toBeNull();
	});

	it('only says where to turn it off in a page that cannot keep the answer', async () => {
		__setTransportRuntimeForTest('browser');
		render(AgentsMdBadge, { agentsMd, root: '/code/repo', onIgnore: vi.fn() });
		await fireEvent.click(screen.getByText('AGENTS.md'));
		screen.getByText('In Haruspex, Settings → Skills → Repos turns them off.');
		expect(screen.queryByText("Stop using this repo's instructions")).toBeNull();
	});

	it('closes on Escape and on a click elsewhere', async () => {
		render(AgentsMdBadge, { agentsMd, root: '/code/repo', onIgnore: vi.fn() });
		await fireEvent.click(screen.getByText('AGENTS.md'));
		await fireEvent.keyDown(window, { key: 'Escape' });
		expect(screen.queryByRole('dialog')).toBeNull();

		await fireEvent.click(screen.getByText('AGENTS.md'));
		await fireEvent.click(document.body);
		expect(screen.queryByRole('dialog')).toBeNull();
	});
});
