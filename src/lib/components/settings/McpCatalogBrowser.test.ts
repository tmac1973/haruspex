import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/svelte';
import type { CatalogEntry } from '#lib/ipc/gen/CatalogEntry.ts';
import McpCatalogBrowser from '#lib/components/settings/McpCatalogBrowser.svelte';

function entry(over: Partial<CatalogEntry>): CatalogEntry {
	return {
		id: 'x',
		name: 'X',
		description: 'd',
		homepage: 'h',
		icon: 'code',
		acquisition: { kind: 'npm', package: 'p', version: '1', bin: 'p/i.js' },
		command: { args: [], env: {}, files: {}, passDisplay: false },
		defaultTools: ['t'],
		setup: [],
		companion: null,
		provenance: null,
		blockedVersions: [],
		...over
	};
}

const ENTRIES: CatalogEntry[] = [
	entry({ id: 'github', name: 'GitHub', description: 'Issues and pull requests.' }),
	entry({
		id: 'notion',
		name: 'Notion',
		description: 'Pages and databases.',
		icon: 'document',
		acquisition: { kind: 'remote', url: 'https://mcp.notion.com/mcp' }
	}),
	entry({
		id: 'blender',
		name: 'Blender',
		description: '3D scenes.',
		icon: 'cube',
		acquisition: { kind: 'pypi', package: 'b', version: '1', entrypoint: 'b' },
		companion: {
			app: 'Blender',
			minVersion: '3.0',
			download: null,
			probe: { kind: 'tcp', host: 'localhost', port: 9876 },
			hint: 'h'
		},
		provenance: { maintainer: 'ahujasid/blender-mcp', license: 'MIT', firstParty: false }
	})
];

function show(oninstall = vi.fn(), installedEntryIds: string[] = []) {
	render(McpCatalogBrowser, {
		props: {
			entries: ENTRIES,
			installedEntryIds,
			runtimes: null,
			progress: null,
			installingId: null,
			oninstall,
			onaddsuite: () => {},
			oncancel: () => {}
		}
	});
	return oninstall;
}

const names = () => screen.queryAllByText(/^(GitHub|Notion|Blender)$/).map((el) => el.textContent);

describe('the catalog browser', () => {
	it('opens the settings of a server the user runs, rather than adding it', async () => {
		const toolchest = entry({
			id: 'app-toolchest',
			name: 'App Toolchest',
			acquisition: { kind: 'selfHosted', defaultUrl: 'http://localhost:8080' }
		});
		const oninstall = vi.fn();
		render(McpCatalogBrowser, {
			props: {
				entries: [toolchest],
				installedEntryIds: [],
				runtimes: null,
				progress: null,
				installingId: null,
				oninstall,
				onaddsuite: () => {},
				oncancel: () => {}
			}
		});
		expect(screen.getByText('Your own server')).toBeTruthy();
		await fireEvent.click(screen.getByRole('button', { name: 'Set up' }));
		expect(oninstall).toHaveBeenCalledWith(toolchest);
	});

	it("shows a service's terms with a link to them", () => {
		render(McpCatalogBrowser, {
			props: {
				entries: [
					entry({
						id: 'suno',
						name: 'Suno',
						acquisition: { kind: 'remote', url: 'https://api.suno.com/mcp' },
						terms: {
							text: 'Songs from the free plan are for non-commercial use only.',
							url: 'https://suno.com/terms'
						}
					})
				],
				installedEntryIds: [],
				runtimes: null,
				progress: null,
				installingId: null,
				oninstall: () => {},
				onaddsuite: () => {},
				oncancel: () => {}
			}
		});
		screen.getByText(/Songs from the free plan are for non-commercial use only\./);
		expect(screen.getByRole('link', { name: 'Terms' }).getAttribute('href')).toBe(
			'https://suno.com/terms'
		);
	});

	it('lists every entry with what adding it takes', () => {
		show();
		expect(names()).toEqual(['GitHub', 'Notion', 'Blender']);
		screen.getByText('Runs here');
		screen.getByText('Needs Blender');
		screen.getByText('Needs Blender 3.0+ installed and running.');
		// A hosted entry says where what the assistant sends it goes.
		screen.getByText('Runs on mcp.notion.com. Sign in when you start it.');
		screen.getByText('Community · ahujasid/blender-mcp · MIT');
	});

	it('narrows by name or description', async () => {
		show();
		await fireEvent.input(screen.getByRole('searchbox'), { target: { value: 'pages' } });
		expect(names()).toEqual(['Notion']);
		await fireEvent.input(screen.getByRole('searchbox'), { target: { value: 'nothing like it' } });
		expect(names()).toEqual([]);
		screen.getByText(/No server matches/);
	});

	it('filters by what adding an entry takes', async () => {
		show();
		await fireEvent.click(screen.getByRole('button', { name: 'Needs an app' }));
		expect(names()).toEqual(['Blender']);
		await fireEvent.click(screen.getByRole('button', { name: 'Runs on this computer' }));
		expect(names()).toEqual(['GitHub']);
		const all = screen.getByRole('button', { name: 'All' });
		await fireEvent.click(all);
		expect(all.getAttribute('aria-pressed')).toBe('true');
		expect(names()).toHaveLength(3);
	});

	it('adds the entry whose button was pressed, and says which are added', async () => {
		const oninstall = show(vi.fn(), ['github']);
		const buttons = screen.getAllByRole('button', { name: /^Add/ });
		expect(buttons.map((b) => b.textContent?.trim())).toEqual(['Add another', 'Add', 'Add']);
		await fireEvent.click(buttons[1]);
		expect(oninstall).toHaveBeenCalledWith(ENTRIES[1]);
	});

	describe('a suite', () => {
		const google = (id: string, name: string, editable = true) =>
			entry({
				id,
				name,
				icon: 'layers',
				acquisition: {
					kind: 'remote',
					url: `https://${id}mcp.googleapis.com/mcp/v1`,
					scopes: [`${id}.readonly`],
					signInFirst: true,
					...(editable ? { editScopes: [id] } : {})
				}
			});
		const SUITE: CatalogEntry[] = [
			entry({
				id: 'google',
				name: 'Google Workspace',
				description: 'Google, with one sign-in.',
				acquisition: {
					kind: 'suite',
					members: ['drive', 'calendar', 'gmail'],
					unticked: ['gmail']
				},
				defaultTools: []
			}),
			google('drive', 'Google Drive'),
			google('calendar', 'Google Calendar'),
			google('gmail', 'Gmail'),
			entry({ id: 'old-google', name: 'Old Google', replacedBy: 'google' })
		];

		function showSuite(onaddsuite = vi.fn(), installedEntryIds: string[] = []) {
			render(McpCatalogBrowser, {
				props: {
					entries: SUITE,
					installedEntryIds,
					runtimes: null,
					progress: null,
					installingId: null,
					oninstall: () => {},
					onaddsuite,
					oncancel: () => {}
				}
			});
			return onaddsuite;
		}

		it('is one card, without its members or the entry it replaces', () => {
			showSuite();
			screen.getByText('Google Workspace');
			expect(screen.queryByText('Google Drive')).toBeNull();
			expect(screen.queryByText('Old Google')).toBeNull();
			screen.getByText('Runs on googleapis.com. One sign-in for all you pick.');
		});

		it('is found by a member it adds', async () => {
			showSuite();
			await fireEvent.input(screen.getByRole('searchbox'), { target: { value: 'calendar' } });
			screen.getByText('Google Workspace');
		});

		it('adds the members picked, at the access picked', async () => {
			const onaddsuite = showSuite();
			await fireEvent.click(screen.getByRole('button', { name: 'Add' }));
			// All but Gmail picked to begin with; reading is the default.
			expect((screen.getByLabelText('Gmail') as HTMLInputElement).checked).toBe(false);
			await fireEvent.click(screen.getByLabelText('Google Drive'));
			await fireEvent.click(screen.getByLabelText('Read and edit'));
			await fireEvent.click(screen.getByRole('button', { name: 'Add 1' }));
			expect(onaddsuite).toHaveBeenCalledWith(SUITE[0], [SUITE[2]], 'edit');
			expect(screen.queryByLabelText('Google Calendar')).toBeNull();
		});

		it('adds nothing with nothing picked, and says when a member is added', async () => {
			const onaddsuite = showSuite(vi.fn(), ['calendar']);
			await fireEvent.click(screen.getByRole('button', { name: 'Add another' }));
			await fireEvent.click(screen.getByLabelText('Google Drive'));
			await fireEvent.click(screen.getByLabelText('Google Calendar'));
			expect((screen.getByRole('button', { name: 'Add 0' }) as HTMLButtonElement).disabled).toBe(
				true
			);
			await fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
			expect(onaddsuite).not.toHaveBeenCalled();
			screen.getByText('added');
		});
	});
});
