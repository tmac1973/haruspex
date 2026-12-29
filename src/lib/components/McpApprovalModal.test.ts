import { describe, it, expect } from 'vitest';
import { render, screen, fireEvent } from '@testing-library/svelte';
import McpApprovalModal from './McpApprovalModal.svelte';
import { askMcpApproval } from '#lib/stores/mcpApproval.svelte.ts';

const request = {
	serverId: 'at',
	serverLabel: 'App Toolchest',
	toolName: 'app_promote',
	description: null,
	annotations: null,
	args: { app: 'notes', ref: 'abc' }
};

describe('McpApprovalModal', () => {
	it('offers no lasting yes for a tool that asks every time, and says what it does', async () => {
		render(McpApprovalModal);
		const asked = askMcpApproval({
			...request,
			alwaysAsk: true,
			why: 'This publishes commit abc of notes.'
		});
		await screen.findByText('This publishes commit abc of notes.');
		expect(screen.queryByText('Always allow')).toBeNull();
		await fireEvent.click(screen.getByText('Allow once'));
		expect(await asked).toBe('allow_once');

		const usual = askMcpApproval(request);
		await fireEvent.click(await screen.findByText('Always allow'));
		expect(await usual).toBe('allow_always');
	});
});
