<script lang="ts">
	import { onMount, tick } from 'svelte';
	import { persistItem } from '#lib/persist.ts';
	import GeneralSection from '#lib/components/settings/GeneralSection.svelte';
	import InferenceSection from '#lib/components/settings/InferenceSection.svelte';
	import ApiKeysSection from '#lib/components/settings/ApiKeysSection.svelte';
	import ChatSection from '#lib/components/settings/ChatSection.svelte';
	import NotebooksSection from '#lib/components/settings/NotebooksSection.svelte';
	import MemorySection from '#lib/components/settings/MemorySection.svelte';
	import SkillsSection from '#lib/components/settings/SkillsSection.svelte';
	import AudioSection from '#lib/components/settings/AudioSection.svelte';
	import SearchSection from '#lib/components/settings/SearchSection.svelte';
	import NetworkSection from '#lib/components/settings/NetworkSection.svelte';
	import EmailSection from '#lib/components/settings/EmailSection.svelte';
	import McpSection from '#lib/components/settings/McpSection.svelte';
	import CalendarSection from '#lib/components/settings/CalendarSection.svelte';
	import DesktopSection from '#lib/components/settings/DesktopSection.svelte';
	import CamerasSection from '#lib/components/settings/CamerasSection.svelte';
	import ShellSection from '#lib/components/settings/ShellSection.svelte';
	import CodeSection from '#lib/components/settings/CodeSection.svelte';
	import ImageSection from '#lib/components/settings/ImageSection.svelte';
	import MusicSection from '#lib/components/settings/MusicSection.svelte';
	import Model3dSection from '#lib/components/settings/Model3dSection.svelte';
	import SoundSection from '#lib/components/settings/SoundSection.svelte';
	import VideoGenSection from '#lib/components/settings/VideoGenSection.svelte';
	import VideoEditingSection from '#lib/components/settings/VideoEditingSection.svelte';
	import RemoteSection from '#lib/components/settings/RemoteSection.svelte';
	import OwnerApiSection from '#lib/components/settings/OwnerApiSection.svelte';
	import UsersSection from '#lib/components/settings/UsersSection.svelte';
	import FeedbackSection from '#lib/components/settings/FeedbackSection.svelte';
	import LicencesSection from '#lib/components/settings/LicencesSection.svelte';
	import SectionBoundary from '#lib/components/settings/SectionBoundary.svelte';
	import type { Category } from '#lib/components/settings/categories.ts';
	import { isTauriRuntime } from '#lib/ipc/transport.ts';
	import {
		canChangeSettings,
		isAdminSession,
		personalSettingsOnly
	} from '#lib/stores/sessionRole.svelte.ts';
	import { getSettingsNav, settingsNavHandled } from '#lib/stores/settingsNav.svelte.ts';
	import { mcpAttentionCount } from '#lib/stores/mcpUpdate.svelte.ts';

	// Rendered as an overlay over the main page (so the Shell tab's PTY stays
	// mounted underneath). `onclose` dismisses the overlay; the page never
	// navigates away.
	let { onclose }: { onclose: () => void } = $props();

	interface CategoryDef {
		id: Category;
		label: string;
		subtitle: string;
		/** 15×15 feather-style icon, stroke = currentColor. */
		icon: string;
		/** Things in the section that need the user; a count beside the label. */
		badge?: () => number;
		/** Whether the rail lists it at all; always, without this. */
		shown?: () => boolean;
	}

	interface CategoryGroup {
		label: string;
		items: CategoryDef[];
	}

	const groups: CategoryGroup[] = [
		{
			label: 'Core',
			items: [
				{
					id: 'general',
					label: 'General',
					subtitle:
						'Appearance, running in the background, reply format, lean mode and tool loading.',
					icon: '<circle cx="12" cy="12" r="3"></circle><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 0 1 0 2.83 2 2 0 0 1-2.83 0l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-2 2 2 2 0 0 1-2-2v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 0 1-2.83 0 2 2 0 0 1 0-2.83l.06-.06A1.65 1.65 0 0 0 4.68 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1-2-2 2 2 0 0 1 2-2h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 0 1 0-2.83 2 2 0 0 1 2.83 0l.06.06A1.65 1.65 0 0 0 9 4.68a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 2-2 2 2 0 0 1 2 2v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 0 1 2.83 0 2 2 0 0 1 0 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 2 2 2 2 0 0 1-2 2h-.09a1.65 1.65 0 0 0-1.51 1z"></path>'
				},
				{
					id: 'inference',
					label: 'Inference',
					subtitle: 'Where inference runs, how big the context is, and model defaults.',
					icon: '<rect x="4" y="4" width="16" height="16" rx="2" ry="2"></rect><rect x="9" y="9" width="6" height="6"></rect><line x1="9" y1="1" x2="9" y2="4"></line><line x1="15" y1="1" x2="15" y2="4"></line><line x1="9" y1="20" x2="9" y2="23"></line><line x1="15" y1="20" x2="15" y2="23"></line><line x1="20" y1="9" x2="23" y2="9"></line><line x1="20" y1="14" x2="23" y2="14"></line><line x1="1" y1="9" x2="4" y2="9"></line><line x1="1" y1="14" x2="4" y2="14"></line>'
				},
				{
					id: 'apiKeys',
					label: 'API keys',
					subtitle: 'Keys for remote servers and cloud services; each section picks one by name.',
					icon: '<path d="M21 2l-2 2m-7.61 7.61a5.5 5.5 0 1 1-7.778 7.778 5.5 5.5 0 0 1 7.777-7.777zm0 0L15.5 7.5m0 0l3 3L22 7l-3-3m-3.5 3.5L19 4"></path>'
				},
				{
					id: 'chat',
					label: 'Chat',
					subtitle: 'How the Chat tab researches, runs code, and adds pictures to answers.',
					icon: '<polygon points="13 2 3 14 12 14 11 22 21 10 12 10 13 2"></polygon>'
				},
				{
					id: 'memory',
					label: 'Memory',
					subtitle: 'What the assistant remembers between chats.',
					icon: '<path d="M12 2a5 5 0 0 0-5 5v1a4 4 0 0 0 0 8v1a4 4 0 0 0 8 0"></path><path d="M12 2a5 5 0 0 1 5 5v1a4 4 0 0 1 0 8v1a4 4 0 0 1-8 0"></path><line x1="12" y1="7" x2="12" y2="17"></line>'
				},
				{
					id: 'notebooks',
					label: 'Notebooks',
					subtitle: 'Searching and backing up your notebooks.',
					icon: '<path d="M4 19.5A2.5 2.5 0 0 1 6.5 17H20"></path><path d="M6.5 2H20v20H6.5A2.5 2.5 0 0 1 4 19.5v-15A2.5 2.5 0 0 1 6.5 2z"></path>'
				},
				{
					id: 'skills',
					label: 'Skills',
					subtitle: 'Instructions the assistant can load for specific tasks.',
					icon: '<path d="M2 3h6a4 4 0 0 1 4 4v14a3 3 0 0 0-3-3H2z"></path><path d="M22 3h-6a4 4 0 0 0-4 4v14a3 3 0 0 1 3-3h7z"></path>'
				}
			]
		},
		{
			label: 'Capabilities',
			items: [
				{
					id: 'audio',
					label: 'Audio',
					subtitle: 'Voice input and spoken replies.',
					icon: '<polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"></polygon><path d="M19.07 4.93a10 10 0 0 1 0 14.14M15.54 8.46a5 5 0 0 1 0 7.07"></path>'
				},
				{
					id: 'search',
					label: 'Search',
					subtitle: 'Which provider answers web queries.',
					icon: '<circle cx="11" cy="11" r="8"></circle><line x1="21" y1="21" x2="16.65" y2="16.65"></line>'
				},
				{
					id: 'network',
					label: 'Network',
					subtitle: 'Proxy settings for all network connections.',
					icon: '<circle cx="12" cy="12" r="10"></circle><line x1="2" y1="12" x2="22" y2="12"></line><path d="M12 2a15.3 15.3 0 0 1 4 10 15.3 15.3 0 0 1-4 10 15.3 15.3 0 0 1-4-10 15.3 15.3 0 0 1 4-10z"></path>'
				},
				{
					id: 'integrations',
					label: 'Integrations',
					subtitle: 'Email and calendar.',
					icon: '<path d="M4 4h16c1.1 0 2 .9 2 2v12c0 1.1-.9 2-2 2H4c-1.1 0-2-.9-2-2V6c0-1.1.9-2 2-2z"></path><polyline points="22,6 12,13 2,6"></polyline>'
				},
				{
					id: 'mcp',
					label: 'MCP servers',
					subtitle: 'Tools from MCP servers, on this computer or your network.',
					badge: mcpAttentionCount,
					icon: '<rect x="2" y="2" width="20" height="8" rx="2" ry="2"></rect><rect x="2" y="14" width="20" height="8" rx="2" ry="2"></rect><line x1="6" y1="6" x2="6.01" y2="6"></line><line x1="6" y1="18" x2="6.01" y2="18"></line>'
				},
				{
					id: 'screen',
					label: 'Screen',
					subtitle: 'Whether the assistant can see your screen.',
					icon: '<rect x="2" y="3" width="20" height="14" rx="2" ry="2"></rect><line x1="8" y1="21" x2="16" y2="21"></line><line x1="12" y1="17" x2="12" y2="21"></line>'
				},
				{
					id: 'cameras',
					label: 'Cameras',
					subtitle: 'Cameras the assistant can look and listen through.',
					icon: '<path d="M23 19a2 2 0 0 1-2 2H3a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h4l2-3h6l2 3h4a2 2 0 0 1 2 2z"></path><circle cx="12" cy="13" r="4"></circle>'
				},
				{
					id: 'shell',
					label: 'Shell',
					subtitle: 'Terminal and the shell assistant.',
					icon: '<polyline points="4 17 10 11 4 5"></polyline><line x1="12" y1="19" x2="20" y2="19"></line>'
				},
				{
					id: 'code',
					label: 'Code',
					subtitle: 'How the coding agent runs commands.',
					icon: '<polyline points="16 18 22 12 16 6"></polyline><polyline points="8 6 2 12 8 18"></polyline>'
				},
				{
					id: 'image',
					label: 'Image generation',
					subtitle: 'Where pictures are generated, if anywhere.',
					icon: '<rect x="3" y="3" width="18" height="18" rx="2" ry="2"></rect><circle cx="8.5" cy="8.5" r="1.5"></circle><polyline points="21 15 16 10 5 21"></polyline>'
				},
				{
					id: 'music',
					label: 'Music generation',
					subtitle: 'Where songs are made, if anywhere.',
					icon: '<path d="M9 18V5l12-2v13"></path><circle cx="6" cy="18" r="3"></circle><circle cx="18" cy="16" r="3"></circle>'
				},
				{
					id: 'sound',
					label: 'Sound effects',
					subtitle: 'Where sound effects are made, if anywhere.',
					icon: '<polygon points="11 5 6 9 2 9 2 15 6 15 11 19 11 5"></polygon><path d="M15.54 8.46a5 5 0 0 1 0 7.07"></path><path d="M19.07 4.93a10 10 0 0 1 0 14.14"></path>'
				},
				{
					id: 'model3d',
					label: '3D generation',
					subtitle: 'Where 3D models are made and rigged, if anywhere.',
					icon: '<path d="M21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16z"></path><polyline points="3.27 6.96 12 12.01 20.73 6.96"></polyline><line x1="12" y1="22.08" x2="12" y2="12"></line>'
				},
				{
					id: 'videoGen',
					label: 'Video generation',
					subtitle: 'Where clips are generated, if anywhere.',
					icon: '<polygon points="23 7 16 12 23 17 23 7"></polygon><rect x="1" y="5" width="15" height="14" rx="2" ry="2"></rect>'
				},
				{
					id: 'videoEditing',
					label: 'Video editing',
					subtitle: 'The programs that cut and render your videos.',
					icon: '<circle cx="6" cy="6" r="3"></circle><circle cx="6" cy="18" r="3"></circle><line x1="20" y1="4" x2="8.12" y2="15.88"></line><line x1="14.47" y1="14.48" x2="20" y2="20"></line><line x1="8.12" y1="8.12" x2="12" y2="12"></line>'
				},
				{
					id: 'remote',
					label: 'Guest chat',
					subtitle: 'Let other people on your network chat with this Haruspex.',
					icon: '<circle cx="12" cy="12" r="10"></circle><line x1="2" y1="12" x2="22" y2="12"></line><path d="M12 2a15.3 15.3 0 0 1 4 10 15.3 15.3 0 0 1-4 10 15.3 15.3 0 0 1-4-10 15.3 15.3 0 0 1 4-10z"></path>'
				},
				{
					id: 'remoteControl',
					label: 'Remote control',
					subtitle: 'Use this Haruspex from your other devices.',
					icon: '<rect x="5" y="2" width="14" height="20" rx="2" ry="2"></rect><line x1="12" y1="18" x2="12.01" y2="18"></line>'
				},
				{
					id: 'users',
					label: 'Users',
					subtitle: 'Who signs in to this server.',
					icon: '<path d="M17 21v-2a4 4 0 0 0-4-4H5a4 4 0 0 0-4 4v2"></path><circle cx="9" cy="7" r="4"></circle><path d="M23 21v-2a4 4 0 0 0-3-3.87"></path><path d="M16 3.13a4 4 0 0 1 0 7.75"></path>',
					// A server's, for its admins: the desktop has no users.
					shown: () => !isTauriRuntime() && isAdminSession()
				}
			]
		},
		{
			label: 'About',
			items: [
				{
					id: 'feedback',
					label: 'Feedback',
					subtitle: 'Report a bug or request a feature.',
					icon: '<path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"></path>'
				},
				{
					id: 'licences',
					label: 'Licences',
					subtitle: 'The open-source software Haruspex ships.',
					icon: '<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"></path><polyline points="14 2 14 8 20 8"></polyline><line x1="8" y1="13" x2="16" y2="13"></line><line x1="8" y1="17" x2="16" y2="17"></line>'
				}
			]
		}
	];

	const categories = groups.flatMap((g) => g.items);

	const STORAGE_KEY = 'haruspex-settings-category';

	let activeCategory = $state<Category>('general');

	onMount(() => {
		try {
			// Settings → Agent became Settings → Chat.
			const stored = localStorage.getItem(STORAGE_KEY);
			const saved = (stored === 'agent' ? 'chat' : stored) as Category | null;
			if (
				saved &&
				!getSettingsNav().category &&
				categories.some((c) => c.id === saved && (c.shown?.() ?? true))
			) {
				activeCategory = saved;
			}
		} catch {
			// localStorage may be unavailable in some webviews
		}
	});

	// A caller that opened Settings at a section (`openSettings`) wins over
	// the one remembered from last time, and its anchor is scrolled into view.
	$effect(() => {
		const { category, anchor } = getSettingsNav();
		if (!category) return;
		selectCategory(category);
		settingsNavHandled();
		if (anchor) {
			void tick().then(() => document.getElementById(anchor)?.scrollIntoView({ block: 'center' }));
		}
	});

	function selectCategory(id: Category) {
		activeCategory = id;
		try {
			persistItem(STORAGE_KEY, id);
		} catch {
			// ignore
		}
	}

	const activeDef = $derived(categories.find((c) => c.id === activeCategory));

	/** Sections a browser (Remote control) may not change: core refuses their settings. */
	const HOST_ONLY: ReadonlySet<Category> = new Set<Category>([
		'apiKeys',
		'network',
		'integrations',
		'mcp',
		'skills',
		'cameras',
		'remote'
	]);

	/**
	 * Of those, what an administrator's browser on a server with no window may
	 * change: there it stands in for the window.
	 */
	const ADMIN_OPEN: ReadonlySet<Category> = new Set<Category>([
		'apiKeys',
		'network',
		'integrations',
		'mcp',
		'remote',
		'skills',
		'cameras'
	]);

	/**
	 * Of those, what a server user who isn't an admin has of their own: their
	 * email and calendar accounts, with passwords under their own prefix, the
	 * remote MCP servers they add, and their skills with the repos they trust.
	 * Core keeps each user's apart and refuses what applies to everyone.
	 */
	const USER_OPEN: ReadonlySet<Category> = new Set<Category>(['integrations', 'mcp', 'skills']);

	const hostOnly = (id: Category): boolean =>
		!isTauriRuntime() &&
		HOST_ONLY.has(id) &&
		!(isAdminSession() && ADMIN_OPEN.has(id)) &&
		!(personalSettingsOnly() && USER_OPEN.has(id));

	/** Sections that only show things, open to a device that can't change settings. */
	const READ_ONLY_OPEN: ReadonlySet<Category> = new Set<Category>(['feedback', 'licences']);

	/**
	 * Sections where a server user keeps settings of their own: open to them
	 * without the Settings scope, with what the whole server shares switched
	 * off inside (`InstanceOnly`).
	 */
	const PERSONAL_OPEN: ReadonlySet<Category> = new Set<Category>([
		'general',
		'chat',
		'memory',
		'notebooks',
		'code',
		'audio',
		'mcp',
		'integrations',
		'skills'
	]);

	/** A device paired without Settings sees the section, but every control is off. */
	const readOnly = $derived(
		!canChangeSettings() &&
			!READ_ONLY_OPEN.has(activeCategory) &&
			!(personalSettingsOnly() && PERSONAL_OPEN.has(activeCategory))
	);
</script>

<div class="settings-header">
	<button class="back-btn" onclick={onclose}>&#8592; Back</button>
	<h1>Settings</h1>
</div>

<div class="settings-layout">
	<nav class="rail thin-scroll" aria-label="Settings categories">
		{#each groups as group (group.label)}
			<span class="group-label">{group.label}</span>
			{#each group.items.filter((c) => c.shown?.() ?? true) as cat (cat.id)}
				{@const badge = cat.badge?.() ?? 0}
				<button
					class="rail-item"
					class:active={activeCategory === cat.id}
					title={badge > 0 ? `${badge} need attention` : undefined}
					onclick={() => selectCategory(cat.id)}
				>
					<svg
						width="15"
						height="15"
						viewBox="0 0 24 24"
						fill="none"
						stroke="currentColor"
						stroke-width="2"
						stroke-linecap="round"
						stroke-linejoin="round"
						aria-hidden="true"
					>
						<!-- eslint-disable-next-line svelte/no-at-html-tags -- static icon paths defined above, no user content -->
						{@html cat.icon}
					</svg>
					{cat.label}
					{#if badge > 0}
						<!-- Hidden from the button's name, which stays the label; the
						     count is in its title. -->
						<span class="rail-badge" aria-hidden="true">{badge}</span>
					{/if}
				</button>
			{/each}
		{/each}
	</nav>

	<div class="pane">
		<h2 class="pane-title">{activeDef?.label ?? 'Settings'}</h2>
		<p class="pane-subtitle">{activeDef?.subtitle ?? ''}</p>
		<div class="pane-content">
			{#if readOnly && !hostOnly(activeCategory)}
				<p
					class="host-only read-only-note"
					title="Tick Settings for this device in Settings → Remote control on the computer Haruspex runs on."
				>
					This device can look at settings but not change them.
				</p>
			{/if}
			<!-- Keyed, so a section that failed doesn't hold the next one's place. -->
			{#key activeCategory}
				<SectionBoundary name={activeDef?.label ?? activeCategory}>
					<fieldset class="pane-fieldset" disabled={readOnly}>
						{#if hostOnly(activeCategory)}
							<section class="settings-section">
								{#if isAdminSession()}
									<p
										class="host-only"
										title="This section still needs the desktop app. Its settings are kept, but a browser can't change them yet."
									>
										This section doesn't work in a browser yet.
									</p>
								{:else}
									<p
										class="host-only"
										title="Remote control can't change keys, passwords, accounts, cameras or who connects, or what this computer runs."
									>
										Change these on the computer Haruspex runs on.
									</p>
								{/if}
							</section>
						{:else if activeCategory === 'general'}
							<GeneralSection />
						{:else if activeCategory === 'inference'}
							<InferenceSection />
						{:else if activeCategory === 'apiKeys'}
							<ApiKeysSection />
						{:else if activeCategory === 'chat'}
							<ChatSection />
						{:else if activeCategory === 'memory'}
							<MemorySection />
						{:else if activeCategory === 'notebooks'}
							<NotebooksSection />
						{:else if activeCategory === 'skills'}
							<SkillsSection />
						{:else if activeCategory === 'audio'}
							<AudioSection />
						{:else if activeCategory === 'search'}
							<SearchSection />
						{:else if activeCategory === 'network'}
							<NetworkSection />
						{:else if activeCategory === 'integrations'}
							<SectionBoundary name="Integrations → Email">
								<EmailSection />
							</SectionBoundary>
							<SectionBoundary name="Integrations → Calendar & Contacts">
								<CalendarSection />
							</SectionBoundary>
						{:else if activeCategory === 'mcp'}
							<McpSection />
						{:else if activeCategory === 'screen'}
							<DesktopSection />
						{:else if activeCategory === 'cameras'}
							<CamerasSection />
						{:else if activeCategory === 'shell'}
							<ShellSection />
						{:else if activeCategory === 'code'}
							<CodeSection />
						{:else if activeCategory === 'image'}
							<ImageSection />
						{:else if activeCategory === 'music'}
							<MusicSection />
						{:else if activeCategory === 'sound'}
							<SoundSection />
						{:else if activeCategory === 'model3d'}
							<Model3dSection />
						{:else if activeCategory === 'videoGen'}
							<VideoGenSection />
						{:else if activeCategory === 'videoEditing'}
							<VideoEditingSection />
						{:else if activeCategory === 'remote'}
							<RemoteSection />
						{:else if activeCategory === 'remoteControl'}
							<OwnerApiSection />
						{:else if activeCategory === 'users'}
							<UsersSection />
						{:else if activeCategory === 'feedback'}
							<FeedbackSection />
						{:else if activeCategory === 'licences'}
							<LicencesSection />
						{/if}
					</fieldset>
				</SectionBoundary>
			{/key}
		</div>
	</div>
</div>

<style>
	.host-only {
		margin: 0;
		color: var(--text-secondary);
	}

	.settings-header {
		display: flex;
		align-items: center;
		gap: 14px;
		padding: 12px 20px;
		border-bottom: 1px solid var(--border);
		background: var(--bg-primary);
		flex: none;
		z-index: 10;
	}

	.settings-header h1 {
		margin: 0;
		font-size: 1.2rem;
		font-weight: 600;
	}

	.back-btn {
		background: var(--bg-input);
		border: 1px solid var(--border-strong);
		border-radius: 7px;
		padding: 6px 13px;
		cursor: pointer;
		color: var(--text-primary);
		font-size: 0.85rem;
	}

	.back-btn:hover {
		background: var(--bg-secondary);
	}

	/* Fills what the header leaves of the overlay, which doesn't scroll. */
	.settings-layout {
		display: flex;
		flex: 1 1 auto;
		min-height: 0;
		align-items: stretch;
	}

	.rail {
		flex: 0 0 190px;
		display: flex;
		flex-direction: column;
		gap: 2px;
		padding: 14px 10px 24px;
		border-right: 1px solid var(--border);
		background: var(--bg-secondary);
		overflow-y: auto;
	}

	.group-label {
		font-size: 0.62rem;
		text-transform: uppercase;
		letter-spacing: 0.08em;
		color: var(--text-faint);
		padding: 4px 8px;
	}

	.group-label:not(:first-child) {
		margin-top: 10px;
	}

	.rail-item {
		display: flex;
		align-items: center;
		gap: 9px;
		text-align: left;
		padding: 8px 11px;
		border: none;
		border-radius: 7px;
		background: transparent;
		color: var(--text-secondary);
		font-size: 0.85rem;
		cursor: pointer;
	}

	.rail-item svg {
		flex: none;
	}

	.rail-badge {
		margin-left: auto;
		min-width: 1.25rem;
		padding: 0 0.35rem;
		border-radius: 999px;
		background: var(--accent);
		color: var(--accent-contrast);
		font-size: 0.72rem;
		font-weight: 600;
		line-height: 1.25rem;
		text-align: center;
	}

	.rail-item:hover {
		background: var(--bg-raised);
		color: var(--text-primary);
	}

	.rail-item.active {
		background: var(--accent-soft);
		color: var(--accent);
		font-weight: 500;
	}

	.pane {
		flex: 1 1 auto;
		min-width: 0;
		overflow-y: auto;
		padding: 18px 26px 60px;
	}

	.pane-title {
		font-size: 1.15rem;
		font-weight: 600;
		margin: 0 0 4px 0;
		color: var(--text-primary);
	}

	.pane-subtitle {
		font-size: 0.8rem;
		color: var(--text-muted);
		margin: 0 0 18px 0;
	}

	.pane-content {
		max-width: 640px;
	}

	/* A phone on Remote control: the rail becomes a strip above the pane,
	   which scrolls sideways, so the pane gets the screen's whole width. */
	@media (max-width: 720px) {
		.settings-layout {
			flex-direction: column;
		}

		.rail {
			flex: none;
			flex-direction: row;
			gap: 4px;
			padding: 8px 10px;
			border-right: none;
			border-bottom: 1px solid var(--border);
			overflow-x: auto;
			overflow-y: hidden;
		}

		.group-label {
			display: none;
		}

		.rail-item {
			flex: none;
			white-space: nowrap;
		}

		.pane {
			padding: 14px 16px 60px;
		}
	}

	/* Only there to switch every control off at once; no box of its own. */
	.pane-fieldset {
		border: 0;
		margin: 0;
		padding: 0;
		min-width: 0;
	}

	.read-only-note {
		margin-bottom: 12px;
	}
</style>
