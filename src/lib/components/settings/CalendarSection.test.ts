import { describe, it, expect, vi, beforeEach } from 'vitest';
import { render, screen, fireEvent, waitFor } from '@testing-library/svelte';
import { invoke } from '@tauri-apps/api/core';
import CalendarSection from './CalendarSection.svelte';
import { getSettings, setDavAccounts } from '#lib/stores/settings.ts';
import { invokeRouter } from '#lib/testing/invoke.ts';
import type { DavAccount } from '#lib/ipc/gen/DavAccount.ts';

const savedGoogle: DavAccount = {
	id: 'dav-g',
	kind: 'google',
	label: 'Google',
	enabled: true,
	address: 'me@gmail.com',
	username: 'me@gmail.com',
	password: '',
	passwordRef: 'dav:dav-g',
	calendarUrl: null,
	contactsUrl: null,
	hasCalendars: true,
	hasContacts: true
};

beforeEach(() => {
	vi.clearAllMocks();
	localStorage.clear();
	setDavAccounts([]);
	vi.mocked(invoke).mockImplementation(
		invokeRouter({ secret_store_kind: 'keychain', google_sign_out: null }, undefined)
	);
});

describe('Google, now that Sign in with Google is retired', () => {
	it('is not offered, and the section says where Google went', async () => {
		render(CalendarSection);
		await screen.findByText('Add a calendar link');
		expect(screen.queryByText('Sign in with Google')).toBeNull();
		screen.getByText(/add Google Workspace in Settings → MCP servers/);
	});

	it('shows a saved Google account moved, with no Check, and Remove revokes it', async () => {
		setDavAccounts([savedGoogle]);
		render(CalendarSection);
		await screen.findByText(/Sign in with Google has moved/);
		expect(screen.queryByRole('button', { name: 'Check' })).toBeNull();

		await fireEvent.click(screen.getByRole('button', { name: 'Remove' }));
		await waitFor(() => expect(getSettings().integrations.dav.accounts).toHaveLength(0));
		expect(vi.mocked(invoke).mock.calls.map((c) => c[0])).toContain('google_sign_out');
	});
});
