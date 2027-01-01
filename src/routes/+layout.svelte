<script lang="ts">
	import { rpc } from '#lib/ipc/rpc.ts';
	import { openInBrowser } from '#lib/utils/openInBrowser.ts';
	import { errMessage } from '#lib/utils/error.ts';
	import { agentPowershell } from '#lib/code/powershell.ts';
	import { loadScratchRoot } from '#lib/agent/scratch.ts';
	import { refreshVideoBinaries, syncMediaShims } from '#lib/video/binaries.ts';
	import { initTasks } from '#lib/tasks/store.svelte.ts';
	import { startTaskRunner } from '#lib/tasks/followers.ts';
	import { seedAllUpscalers } from '#lib/upscale/seed.ts';
	import favicon from '#lib/assets/favicon.svg';
	import ServerStatusBadge from '#lib/components/ServerStatusBadge.svelte';
	import ContextIndicator from '#lib/components/ContextIndicator.svelte';
	import FileConflictModal from '#lib/components/FileConflictModal.svelte';
	import SandboxApprovalModal from '#lib/components/SandboxApprovalModal.svelte';
	import CommandApprovalModal from '#lib/components/CommandApprovalModal.svelte';
	import McpApprovalModal from '#lib/components/McpApprovalModal.svelte';
	import MemoryApprovalModal from '#lib/components/MemoryApprovalModal.svelte';
	import RepoTrustModal from '#lib/components/RepoTrustModal.svelte';
	import SkillApprovalModal from '#lib/components/SkillApprovalModal.svelte';
	import ScreenCaptureApprovalModal from '#lib/components/ScreenCaptureApprovalModal.svelte';
	import CameraApprovalModal from '#lib/components/CameraApprovalModal.svelte';
	import CameraIndicator from '#lib/components/CameraIndicator.svelte';
	import ConversationIndicator from '#lib/components/ConversationIndicator.svelte';
	import EmailReviewModal from '#lib/components/EmailReviewModal.svelte';
	import HostFolderPickerModal from '#lib/components/HostFolderPickerModal.svelte';
	import GitHubIssueModal from '#lib/components/GitHubIssueModal.svelte';
	import UserQuestionModal from '#lib/components/UserQuestionModal.svelte';
	import ImageViewerHost from '#lib/components/ImageViewerHost.svelte';
	import FileEditorModal from '#lib/components/FileEditorModal.svelte';
	import LogViewer from '#lib/components/LogViewer.svelte';
	import HelpModal from '#lib/components/HelpModal.svelte';
	import SettingsPanel from '#lib/components/settings/SettingsPanel.svelte';
	import LeanModeBadge from '#lib/components/LeanModeBadge.svelte';
	import { closeSettings, getSettingsNav, toggleSettings } from '#lib/stores/settingsNav.svelte.ts';
	import StartupNoticeDialog from '#lib/components/StartupNoticeDialog.svelte';
	import LeanModeNotice from '#lib/components/LeanModeNotice.svelte';
	import { shouldOfferLean } from '#lib/lean/nudges.ts';
	import Toasts from '#lib/components/Toasts.svelte';
	import { showToast } from '#lib/stores/toasts.svelte.ts';
	import { rateLimitWaitMessage, setRateLimitWaitListener } from '#lib/rateLimitWait.ts';
	import {
		isLogViewerOpen,
		openLogViewer,
		closeLogViewer,
		toggleLogViewer
	} from '#lib/stores/logViewer.svelte.ts';
	import { initChatStore } from '#lib/stores/chat.svelte.ts';
	import { initMemory } from '#lib/stores/memory.svelte.ts';
	import { watchAccessChanges } from '#lib/stores/accessWatch.ts';
	import { watchCoreMemoryChanges } from '#lib/stores/memoryWatch.ts';
	import { watchCoreSessionTitles } from '#lib/stores/code/titleWatch.ts';
	import { watchCoreNoticeTurns } from '#lib/stores/code/noticeTurnWatch.ts';
	import { watchCoreTaskChanges } from '#lib/tasks/watch.ts';
	import { migrateEmailSecrets } from '#lib/stores/emailSecrets.ts';
	import { migrateDavSecrets } from '#lib/stores/davSecrets.ts';
	import { migrateBraveApiKey } from '#lib/stores/searchSecrets.ts';
	import { migrateProxyPasswords } from '#lib/stores/proxySecrets.ts';
	import { migrateMcpSecrets } from '#lib/stores/mcpSecrets.ts';
	import { apiKeysReady, migrateApiKeys, migrateJobApiKeys } from '#lib/stores/apiKeySecrets.ts';
	import { remoteToken } from '#lib/stores/remoteSecrets.ts';
	import { ensureOpenRouterCatalog } from '#lib/stores/openrouterCatalog.svelte.ts';
	import { reclaimOwnWindowSlots } from '#lib/agent/inferenceQueue.svelte.ts';
	import { startCardWatch } from '#lib/home/cardWatch.svelte.ts';
	import { notifyCorePrEvents, watchCorePrRows } from '#lib/code/prWatch.ts';
	import { startNotebookIndexer } from '#lib/notebooks/indexer.svelte.ts';
	import { followRunningNotebooks } from '#lib/notebooks/notebookChat.svelte.ts';
	import { showRestoreOutcome } from '#lib/backup/restore.ts';
	import NotebookPickerHost from '#lib/components/notebooks/NotebookPickerHost.svelte';
	import RowMenuHost from '#lib/components/RowMenuHost.svelte';
	import SelectionMenu from '#lib/components/notebooks/SelectionMenu.svelte';
	import { startFetchedCards } from '#lib/home/fetchedCards.svelte.ts';
	import {
		enterRemoteMode,
		initServerStore,
		maybeFlushPendingRestart,
		startServer,
		syncBackendMode
	} from '#lib/stores/llamaServer.svelte.ts';
	import { setContextSize as setIndicatorContextSize } from '#lib/stores/context.svelte.ts';
	import { resolveBackendDescriptor } from '#lib/inference/descriptor.ts';
	import { checkRemoteModelOnStartup } from '#lib/inference/remoteModelCheck.ts';
	import {
		applyAccent,
		applyTheme,
		applyUiScale,
		getActiveLocalModelFilename,
		getLiveSettings,
		getSettings,
		hydrateSettingsFromSqlite,
		reloadSettingsFromStorage,
		resetUiScale,
		setActiveLocalModel,
		stepUiScale,
		updateSettings
	} from '#lib/stores/settings.ts';
	import AppUpdateBadge from '#lib/components/AppUpdateBadge.svelte';
	import { invoke } from '@tauri-apps/api/core';
	import { getVersion } from '@tauri-apps/api/app';
	import { getCurrentWindow } from '@tauri-apps/api/window';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import { refreshSavedVoices } from '#lib/audio/savedVoices.ts';
	import { onMount, tick, untrack } from 'svelte';
	import { initWebviewExecutor } from '#lib/delegates/webviewExecutor.ts';
	import { isTauriRuntime } from '#lib/ipc/transport.ts';
	import { startCoreEventBridge } from '#lib/stores/coreEventBridge.svelte.ts';
	import { startWindowPrompts } from '#lib/stores/windowPrompts.ts';
	import { followSettingsChangedElsewhere } from '#lib/stores/settings/followElsewhere.ts';
	import {
		getSessionRole,
		hasDesktopWindow,
		logoutRemoteSession,
		resolveSessionRole,
		sessionUserId
	} from '#lib/stores/sessionRole.svelte.ts';
	import RemoteAuthGate from '#lib/components/RemoteAuthGate.svelte';
	import RemoteGuestShell from '#lib/components/RemoteGuestShell.svelte';
	import { syncRemoteServer } from '#lib/remote/service.ts';
	import '#lib/styles/app.css';
	import { startEngine } from '#lib/engine/index.ts';
	import { syncOwnerApi } from '#lib/owner/service.ts';
	import { syncPeers } from '#lib/peers/service.ts';
	import { startPeerStore } from '#lib/peers/store.svelte.ts';
	import { startPromptBridge } from '#lib/peers/promptBridge.svelte.ts';
	import { startCaptioner } from '#lib/camera/captioner.ts';
	import { startAlertDispatch } from '#lib/camera/alertDispatch.ts';
	import { startRoomChecks } from '#lib/camera/roomCheck.ts';
	import { syncCameraWatchers } from '#lib/camera/watchSync.ts';
	import {
		startEmailWatch,
		syncEmailWatch
	} from '#lib/agent/jobs/types/email-research/watch.svelte.ts';
	import { getJobs, loadJobs } from '#lib/stores/jobs.svelte.ts';
	import { CoreJobRunsDriver } from '#lib/stores/jobs/coreDriver.ts';
	import {
		applyCoreJobProgress,
		applyCoreJobTurn,
		syncCoreActiveRuns
	} from '#lib/agent/jobs/runner.svelte.ts';
	import { loadHomeCards } from '#lib/stores/homeCards.svelte.ts';
	import { watchCameraWatchers } from '#lib/stores/cameraActivity.svelte.ts';
	import { messageText, type ChatMessage } from '#lib/api.ts';
	import { installMarkdownActions } from '#lib/markdownActions.ts';
	import {
		installMediaHold,
		isVoiceCaptureActive,
		sayInto,
		startVoiceCapture,
		stopAndTranscribe,
		stopListening,
		toggleListeningFor
	} from '#lib/audio/voiceCapture.svelte.ts';
	import {
		lastNotebookAnswer,
		setNotebookChatOpen,
		shownNotebookId
	} from '#lib/notebooks/chatPanel.svelte.ts';
	import { conversationAvailable } from '#lib/audio/conversation/io.ts';
	import { tabTarget } from '#lib/audio/conversation/tabTarget.ts';
	import {
		getConversation,
		startConversation,
		stopConversation
	} from '#lib/audio/conversation/controller.svelte.ts';
	import { stopTts, toggleTts } from '#lib/audio/ttsControl.svelte.ts';
	import { installAudioExclusivity } from '#lib/audio/exclusive.ts';
	import { installImageDragBlock } from '#lib/imageDrag.ts';
	import { installAudioPlayers } from '#lib/audio/mountPlayers.ts';
	import {
		getActiveTab,
		mainTabs,
		setActiveTab,
		visibleTabs
	} from '#lib/stores/activeTab.svelte.ts';
	import {
		getActiveSession as getActiveCodeSession,
		listenForPrPending
	} from '#lib/stores/code.svelte.ts';
	import { listenInMainWindow as listenForCodeWindows } from '#lib/code/windows.ts';
	import { listenForJobDrafts } from '#lib/agent/jobs/openDraft.ts';
	import {
		listenForOtherWindowsNotebookChanges,
		watchCoreNotebookChanges
	} from '#lib/stores/notebooks.svelte.ts';
	import { listenForSendToChat } from '#lib/editor/chatBridge.ts';
	import { getActiveConversation, sendMessage } from '#lib/stores/chat.svelte.ts';
	import { getActiveShellSession } from '#lib/stores/shell.svelte.ts';
	import { isDetachedRoute, isPageOnlyRoute, rendersAgentModals } from '#lib/windowRoutes.ts';
	import { listenForMcpToolChanges } from '#lib/stores/mcpServers.svelte.ts';
	import { startMcpAtLaunch } from '#lib/stores/mcpUpdate.svelte.ts';

	let { children } = $props();
	// Log Viewer visibility lives in the logViewer store (not local state)
	// so error toasts anywhere in the app can offer a "View logs" action.
	const showLogs = $derived(isLogViewerOpen());
	let showHelp = $state(false);
	// Settings renders as an in-page overlay rather than a route navigation, so
	// the Shell tab's PTY (and scrollback) survives opening/closing settings.
	// Its open state lives in a store so anything can open it at a section.
	const showSettings = $derived(getSettingsNav().open);

	// Settings is an overlay rendered *above* `children()` in <main>, not a
	// route. So navigating away from inside it — Inference → Run Setup Wizard
	// calls `goto('/setup')` — swaps the page underneath while the overlay
	// stays put, and the click looks like it did nothing. Close it whenever we
	// land on the wizard.
	$effect(() => {
		if (page.url.pathname.startsWith('/setup')) {
			closeSettings();
		}
	});
	let showStartupNotice = $state(false);
	// The one-time lean mode offer, for someone who never saw the wizard ask.
	let offerLean = $state(false);
	let version = $state('');

	// A detached shell window, a detached Code window and an editor window
	// load this same root layout. They must NOT re-run app bootstrap
	// (sidecars, job scheduler, setup redirect) or render the main chrome —
	// each shows only its own page (routes/shell/[id], routes/code/[id],
	// routes/editor).
	const codeWindow = $derived(page.route.id === '/code/[id]');
	const detached = $derived(isDetachedRoute(page.route.id));
	/** A preview or print window: none of the start-up below the DOM helpers. */
	const pageOnly = $derived(isPageOnlyRoute(page.route.id));
	/**
	 * The desktop window. A browser (Remote control) gets its data from core;
	 * this computer's own work (background tasks, MCP servers, watchers,
	 * migrations, the local server) runs in the desktop window only.
	 */
	const desktop = isTauriRuntime();
	/**
	 * Whether this page may ask its host for anything: the window always, a
	 * browser once it is signed in. Before that every call is a 401, and the
	 * event stream a refused one never opens again.
	 */
	const signedIn = $derived(desktop || getSessionRole().status === 'owner');

	// Delegated handler for the copy/paste/run buttons inside rendered
	// markdown (sanitization strips inline onclick). Installed in every
	// window — the detached shell window renders markdown too.
	onMount(() => installMarkdownActions());

	// One generated-audio player at a time, and none over read-aloud.
	onMount(() => installAudioExclusivity(document, () => void stopTts()));
	// Constant listening holds while the page plays audio or video.
	onMount(() => installMediaHold(document));
	// A player for each song an answer names: see audio/mountPlayers.ts.
	onMount(() => installAudioPlayers(document));
	// No dragging images out: a drop target that stalls freezes GTK 3.
	onMount(() => installImageDragBlock(document));

	// Windows: hand Rust Settings → Code's PowerShell choice before any command
	// runs (a Code turn hands it again as it starts).
	onMount(() => {
		if (desktop && !pageOnly) void agentPowershell();
	});
	onMount(() => {
		if (desktop && !pageOnly) void loadScratchRoot();
	});

	// Whether ffmpeg and melt are here decides whether the video tools are
	// offered; the registry asks synchronously, so look once now.
	$effect(() => {
		if (pageOnly || !signedIn) return;
		untrack(() => {
			void refreshVideoBinaries().catch((e: unknown) =>
				console.warn('Could not probe video binaries:', errMessage(e))
			);
		});
	});
	// The saved voices, so the prompt can name them.
	$effect(() => {
		if (!pageOnly && signedIn) untrack(() => void refreshSavedVoices());
	});
	// The bundled ffmpeg, ffprobe and melt are on the model's PATH while the
	// video tools are on, however the switch was changed (Settings, the
	// remote API, another window).
	let shimsFor: boolean | null = null;
	$effect(() => {
		const on = getLiveSettings().videoEditingEnabled;
		if (desktop && !pageOnly && on !== shimsFor) {
			shimsFor = on;
			void syncMediaShims();
		}
	});
	// Memory does nothing until it knows the embedding model is on disk.
	$effect(() => {
		if (!pageOnly && signedIn) untrack(() => void initMemory());
	});
	// A count shown anywhere follows the memories core saves on its own.
	onMount(() => (pageOnly ? undefined : watchCoreMemoryChanges()));
	onMount(() => (pageOnly ? undefined : watchAccessChanges()));
	// Core names a Code session after its first turn.
	onMount(() => (pageOnly ? undefined : watchCoreSessionTitles()));
	// A Code session's PR badge, in every window and in a browser.
	onMount(() => (pageOnly ? undefined : watchCorePrRows()));
	onMount(() => (pageOnly ? undefined : watchCoreNoticeTurns()));
	// A browser follows background tasks over core's events.
	onMount(() => (pageOnly ? undefined : watchCoreTaskChanges()));
	// The Notebooks tab, in the main window and in a browser.
	onMount(() => (detached ? undefined : watchCoreNotebookChanges()));
	// Background tasks report progress and their end as events; every window
	// listens, and the one holding the conversation or session that started a
	// task tells it.
	onMount(() => {
		if (!desktop || pageOnly) return;
		void initTasks().catch((e: unknown) =>
			console.warn('Could not initialize background tasks:', errMessage(e))
		);
	});
	// The main window does the background tasks the frontend follows (a picture
	// drawn after its turn), and picks up the ones a restart cut short.
	onMount(() => {
		if (!desktop || pageOnly) return;
		void startTaskRunner().catch((e: unknown) =>
			console.warn('Could not start background task runner:', errMessage(e))
		);
	});
	// The upscaler lists start from the upscalers the models' servers have, once.
	onMount(() => {
		if (desktop && !pageOnly) seedAllUpscalers();
	});

	// A model call waiting out a rate limit on the one provider it can use
	// says so, in whichever window made the call.
	onMount(() => {
		setRateLimitWaitListener((wait) =>
			showToast(rateLimitWaitMessage(wait), { duration: wait.delayMs })
		);
		return () => setRateLimitWaitListener(null);
	});

	// Other clients' way into this window's Code sessions (plan/archive/remote-api/).
	// Does nothing outside the main and Code windows, or while Rust has it off.
	let sessionRole = $derived(getSessionRole());

	/** Sign a server's user out, and start the page afresh for whoever's next. */
	async function signOut(): Promise<void> {
		stopConversation();
		await logoutRemoteSession();
		location.reload();
	}

	/** Notices show under the header while a conversation has its sign there. */
	let headerHeight = $state(0);

	let remoteHydrated = false;
	$effect(() => {
		if (isTauriRuntime() || remoteHydrated || sessionRole.status !== 'owner') return;
		remoteHydrated = true;
		void (async () => {
			await hydrateSettingsFromSqlite();
			reloadSettingsFromStorage();
			// Remote mode or not: it also follows the local server, which a
			// switch to Local in Settings → Inference may start from here.
			void initServerStore();
			void initChatStore();
			void followRunningNotebooks();
			void loadJobs();
			void loadHomeCards();
			// The window's own questions for this page's turns ("File already exists"…).
			if (hasDesktopWindow()) startWindowPrompts();
		})();
	});

	onMount(() => {
		if (desktop && !pageOnly) void startEngine();
	});
	onMount(() => {
		if (!pageOnly) void initWebviewExecutor();
	});
	// Settings changed elsewhere: every window and browser page reads them
	// again, and the main window applies an inference change to the local server.
	onMount(() => {
		// A preview or print window follows its own settings (`followSettingsStorage`).
		if (!pageOnly) return followSettingsChangedElsewhere(desktop && !detached);
	});
	onMount(() => {
		// `hooks.client.ts` has asked, before the first route.
		if (getSessionRole().status === 'loading') void resolveSessionRole();
	});
	$effect(() => {
		// The Playwright mock build has no core to listen to, but as a browser.
		if (pageOnly || !signedIn || ('__e2e' in window && isTauriRuntime())) return;
		return untrack(() => {
			void startCoreEventBridge();
			// The job runs haruspex-core owns.
			const driver = new CoreJobRunsDriver({
				onActiveRuns: syncCoreActiveRuns,
				onJobProgress: applyCoreJobProgress,
				onJobTurn: applyCoreJobTurn,
				// A finished run changes a Home card's result and a job's due time.
				onRunSettled: () => {
					void loadHomeCards();
					void loadJobs();
				}
			});
			driver.start();
			return () => driver.stop();
		});
	});

	// Bring up the user's MCP servers in the background. Their tools only exist
	// in the registry while a server is running, so nothing starting them meant
	// the model never saw them; not awaited, so the window is not held closed
	// while several child processes negotiate.
	onMount(() => {
		// An editor or preview window has no agent, so no use for the servers,
		// and a Code session's tools don't include them. They run on this
		// computer, started by its own window, never a browser's.
		if (!desktop || pageOnly || page.route.id === '/editor' || page.route.id === '/code/[id]')
			return;
		// Interrupted updates are put right before anything starts.
		void startMcpAtLaunch();
		// A running server can change what it publishes — Godot reveals a whole
		// toolset when the model enables one — and the registry has to hear
		// about it or the new tools stay invisible until a restart.
		const mcpToolsChanged = listenForMcpToolChanges();
		// The root layout lives as long as the app, but a dev-server reload
		// remounts it, and a listener per reload means one refresh per reload.
		return () => void mcpToolsChanged.then((unlisten) => unlisten());
	});

	/**
	 * Intercept clicks on external links and open them in the system browser
	 * rather than letting the webview navigate to them (which would replace the
	 * Haruspex UI). Routed through our own `open_url` command rather than
	 * tauri-plugin-shell so the spawn happens in Rust where we can strip
	 * AppImage-bundled paths out of LD_LIBRARY_PATH for the child — without
	 * that, AppImage builds inherited the bundled lib path into the spawned
	 * browser and links did nothing.
	 */
	function openExternalLinks(e: MouseEvent): void {
		const anchor = (e.target as HTMLElement).closest('a');
		if (!anchor) return;
		const href = anchor.getAttribute('href');
		if (href && (href.startsWith('http://') || href.startsWith('https://'))) {
			e.preventDefault();
			void openInBrowser(href);
		} else if (href && !href.startsWith('#')) {
			// Any other scheme (`haruspex-img:`, `file:`, `asset:`…) is one the
			// browser cannot open and the webview would navigate to, leaving the
			// user on a bare page with no way back short of quitting. A path
			// (`assets/bear.glb`, `/home/…`) goes to the app's router instead,
			// which has no such page and shows a 404. The app's own navigation
			// is `goto`, never a link, so nothing here needs one.
			e.preventDefault();
		}
	}

	// The badge and the context ceiling follow Settings → Inference even when
	// something other than the Settings page changed it (the Remote control
	// API, another window). Starts and stops nothing.
	$effect(() => {
		const s = getLiveSettings();
		const { mode, remoteBaseUrl, remoteModelId } = s.inferenceBackend;
		// The ceiling's inputs, read here so a change to either re-runs this.
		void [s.inferenceBackend.remoteServers, s.contextSize];
		untrack(() => {
			syncBackendMode({ mode, remoteBaseUrl, remoteModelId });
			setIndicatorContextSize(resolveBackendDescriptor().contextSize);
		});
	});

	// "Save to notebook" buttons hide while the Notebooks tab is off or lean
	// mode is on (CSS keys on this attribute, so rendered answers needn't change).
	$effect(() => {
		const s = getLiveSettings();
		const off = !s.notebooksTab || s.leanMode;
		document.body.toggleAttribute('data-notebooks-off', off);
	});

	/**
	 * Suppress the webview's right-click context menu on links. WebKitGTK's
	 * default "Open Link" item navigates the current frame, which replaces the
	 * Haruspex UI with the linked page. Killing the menu on anchors removes the
	 * footgun; non-link right-clicks still get the default menu.
	 */
	function suppressLinkContextMenu(e: MouseEvent): void {
		const anchor = (e.target as HTMLElement).closest('a');
		if (anchor) e.preventDefault();
	}

	/**
	 * Both link handlers, in their OWN synchronous onMount.
	 *
	 * They used to live in the async bootstrap onMount below, which was wrong
	 * twice over. Svelte only honours a teardown returned SYNCHRONOUSLY, so an
	 * async callback cannot clean up after itself at all — the listeners were
	 * never removed, and every remount (Vite HMR during development) stacked
	 * another copy. With N copies attached, one click on a reference link
	 * fired `open_url` N times and opened N identical browser tabs.
	 *
	 * Installing them here also reaches every window. The bootstrap onMount
	 * early-returns for detached shell windows, so those never got the
	 * interceptor: a link click there navigated the webview and replaced the
	 * shell UI with the page. Detached windows render markdown (and so links)
	 * exactly like the main one, which is why `installMarkdownActions` above is
	 * already installed unconditionally.
	 */
	// The main window opens what detached Code windows hand back (re-attach,
	// a fork made there) and their open_in_shell requests: the Shell tabs live
	// here.
	onMount(() => {
		if (detached || !desktop) return;
		const stop = listenForCodeWindows(() => setActiveTab('code'));
		// A job a detached Code window's turn drafted (`propose_job`).
		const stopDrafts = listenForJobDrafts();
		// A command an editor window's transcript viewer hands to the chat.
		const stopSend = listenForSendToChat();
		// A notebook an agent in a detached Shell or Code window changed.
		const stopNotebooks = listenForOtherWindowsNotebookChanges();
		return () => {
			void stopNotebooks.then((f) => f()).catch(() => {});
			void stop.then((f) => f()).catch(() => {});
			void stopDrafts.then((f) => f()).catch(() => {});
			void stopSend.then((f) => f()).catch(() => {});
		};
	});

	onMount(() => {
		// Capture: SvelteKit's router listens on <html>, below `document`, so a
		// bubbling listener here would see a path link only after it had routed.
		document.addEventListener('click', openExternalLinks, true);
		document.addEventListener('contextmenu', suppressLinkContextMenu);
		return () => {
			document.removeEventListener('click', openExternalLinks, true);
			document.removeEventListener('contextmenu', suppressLinkContextMenu);
		};
	});

	// Effective theme for the header sun/moon toggle. The settings store
	// isn't reactive, but applyTheme() is the only writer of `data-theme`,
	// so observing that attribute + the OS preference covers every way the
	// theme can change (header toggle, Settings → General, OS switch).
	let effectiveDark = $state(false);

	function computeEffectiveDark(): boolean {
		const attr = document.documentElement.getAttribute('data-theme');
		if (attr === 'dark') return true;
		if (attr === 'light') return false;
		return window.matchMedia('(prefers-color-scheme: dark)').matches;
	}

	onMount(() => {
		effectiveDark = computeEffectiveDark();
		const mq = window.matchMedia('(prefers-color-scheme: dark)');
		const refresh = () => (effectiveDark = computeEffectiveDark());
		mq.addEventListener('change', refresh);
		const observer = new MutationObserver(refresh);
		observer.observe(document.documentElement, {
			attributes: true,
			attributeFilter: ['data-theme']
		});
		return () => {
			mq.removeEventListener('change', refresh);
			observer.disconnect();
		};
	});

	// The header toggle pins an explicit light/dark choice (overriding
	// 'system'); Settings → General still offers the three-way picker.
	function toggleTheme() {
		const next = effectiveDark ? 'light' : 'dark';
		updateSettings({ theme: next });
		applyTheme(next);
	}

	// A model switch or context-size change made while a turn is running is
	// deferred rather than aborting the turn (see restartServerWhenIdle). This
	// flushes the queued restart the moment the process-wide inference queue
	// goes idle. It lives in the root layout — which never unmounts — so the
	// pending restart survives the user navigating away from Settings.
	// maybeFlushPendingRestart reads the queue count + pending state
	// synchronously, so this effect tracks both as dependencies.
	$effect(() => {
		if (desktop && !pageOnly) void maybeFlushPendingRestart();
	});

	// Settings → Cameras' ambient log: the main window keeps Rust's watchers
	// in step with the cameras and the retention window (only a change is
	// pushed), on load and after every settings change.
	$effect(() => {
		const settings = getLiveSettings();
		if (!detached && desktop) syncCameraWatchers(settings);
	});

	// Research by email on arrival: the main window keeps Rust's inbox
	// watchers in step with the jobs and the email accounts (only a change is
	// pushed), on load and after every settings or jobs change.
	$effect(() => {
		const accounts = getLiveSettings().integrations.email.accounts;
		const jobs = getJobs();
		if (!detached && desktop) {
			void syncEmailWatch(jobs, accounts).catch((e: unknown) => console.warn('Email watch:', e));
		}
	});

	onMount(async () => {
		applyTheme();
		applyAccent();
		// Every window applies its own zoom — including detached shells,
		// which return early below.
		applyUiScale();
		// Self-heal a stuck inference slot left by a previous renderer lifetime
		// (a webview crash/reload doesn't fire the OS window-destroyed cleanup,
		// so the Rust queue can hold a phantom "running" ticket). Runs for every
		// window — including detached shells — before the bootstrap early-return.
		// A browser loads its settings and stores once core says who it is
		// (the effect above); the rest of this is the desktop's start.
		if (!desktop) return;
		void reclaimOwnWindowSlots();
		if (detached) return;
		void initServerStore();
		void initChatStore();
		// Inline email passwords move to the system keychain where there is
		// one. Idempotent, so it runs at every start.
		void migrateEmailSecrets();
		void migrateDavSecrets();
		void migrateBraveApiKey();
		void migrateProxyPasswords();
		void migrateMcpSecrets();
		void (async () => {
			await migrateApiKeys();
			await apiKeysReady();
			await migrateJobApiKeys();
		})();
		// After the keys: a probe sends the entry's named key.
		void (async () => {
			await apiKeysReady();
			const { refreshMissingGenerationCaps } = await import('#lib/generation/refreshCaps.ts');
			await refreshMissingGenerationCaps();
		})();
		void remoteToken.migrate();
		// Requests read OpenRouter reasoning caps off the cached catalog, which
		// this build may not have yet (or only an old one).
		const inference = getSettings().inferenceBackend;
		if (inference.mode === 'remote' && inference.remoteBackendKind === 'openrouter') {
			ensureOpenRouterCatalog();
		}
		// Home cards' Notify on new items. Main window only.
		startCardWatch();
		// A Code session's PR merged, failed a check, and so on (#1391). Main
		// window only, so a detached Code window doesn't notify twice.
		notifyCorePrEvents();
		// Auto-fix opens a session that is open nowhere; other windows only
		// hand events to their own sessions.
		listenForPrPending({ opensClosed: true });
		// Research by email on arrival: shows each inbox watcher's state. Main
		// window only.
		startEmailWatch();
		// Home's meetings and weather cards, read on their interval.
		startFetchedCards();
		// Notebook semantic search's index, when Settings → Notebooks has it on.
		startNotebookIndexer();
		// How a restore staged in Settings → General went, once, after the restart.
		void showRestoreOutcome().catch((e) => console.warn('restore outcome:', e));
		// Guest chat, if Settings has it on. Rust starts it too, from the saved
		// settings, so this usually finds it running; it mints the link's
		// token the first time, and starts listening for what guests do.
		void syncRemoteServer();
		// Settings → Remote control, if it is on. Main window only, like
		// remote chat: one server for the app.
		void syncOwnerApi();
		// Settings → Remote control → Other computers: Rust follows each
		// trusted one. Main window only: one stream per computer for the app.
		void syncPeers();
		// Their sessions and chats, for the sidebars; follows Settings.
		startPeerStore();
		// Their prompts open here, once: main window only.
		startPromptBridge();
		// The ambient log: the header shows running watchers, and each logged
		// event is captioned once no chat turn needs the model. Main window
		// only, like the watchers themselves.
		void watchCameraWatchers().catch((e: unknown) => console.warn('Camera watchers:', e));
		// Camera alerts email what the captioner judges urgent, and room
		// checks compare each room with its reference.
		startAlertDispatch();
		startRoomChecks();
		void startCaptioner().catch((e: unknown) => console.warn('Camera captions:', e));

		try {
			version = await getVersion();
			await getCurrentWindow().setTitle(`Haruspex ${version}`);
		} catch {
			// Tauri commands not available (e.g., in browser dev mode)
		}

		// First-run detection + initial backend setup. Three paths:
		//   1. Remote-inference mode active → skip the local sidecar
		//      entirely, show a "remote" status label in the UI, and
		//      skip the setup-redirect too (the user already has a
		//      working backend, no model download needed).
		//   2. Local mode + model present → normal startup: spawn the
		//      llama-server sidecar with the configured context size.
		//   3. Local mode + no model → first-run setup wizard.
		try {
			const backend = getSettings().inferenceBackend;
			if (backend.mode === 'remote' && backend.remoteBaseUrl) {
				enterRemoteMode(backend.remoteBaseUrl, backend.remoteModelId);
				// Reports a model that went away while the app was closed;
				// never blocks startup or changes the settings.
				void checkRemoteModelOnStartup(backend);
			} else {
				const hasModel = await invoke<boolean>('has_any_model');
				if (!hasModel && !page.url.pathname.startsWith('/setup')) {
					void goto('/setup');
				} else if (hasModel && !page.url.pathname.startsWith('/setup')) {
					// Auto-start server with available model. Prefer the
					// model the user last activated (persisted in settings);
					// the Rust side falls back to find_any_model when the
					// preference is empty or no longer on disk.
					const modelPath = await rpc.get_active_model_path({
						preferredFilename: getActiveLocalModelFilename() || null
					});
					if (modelPath) {
						setActiveLocalModel(modelPath);
						void startServer(modelPath, getSettings().contextSize);
					}
				}
			}
		} catch {
			// Tauri commands not available (e.g., in browser dev mode)
		}

		if (!getSettings().dismissedStartupNotice) {
			showStartupNotice = true;
		}
		if (!page.url.pathname.startsWith('/setup')) {
			void shouldOfferLean()
				.then((offer) => (offerLean = offer))
				.catch((e: unknown) => console.warn('lean mode offer:', e));
		}
	});

	// ---- Global media hotkeys (F2 push-to-talk, F3 read-aloud) ----
	// Registered at the layout level so they fire regardless of which
	// child element has focus. Restricted to the main page (no PTT
	// while editing settings).

	function isMainPage(): boolean {
		// Pages where the F2/F3 media hotkeys (push-to-talk, read-aloud) apply:
		// the main window's root route and a detached shell or Code window.
		// Packaged builds load the webview from `tauri://localhost`, where
		// `page.url.pathname` is '' (empty) rather than '/'; matching on the
		// SvelteKit route id is stable across dev and packaged builds.
		return (
			page.route.id === '/' || page.route.id === '/shell/[id]' || page.route.id === '/code/[id]'
		);
	}

	/** The tab the hotkeys act on. A detached Code window is all Code tab. */
	function hotkeyTab() {
		return codeWindow ? 'code' : getActiveTab();
	}

	/**
	 * Show the open notebook's chat panel, which F2 and Shift+F2 are for in the
	 * Notebooks tab. False, and a message, with no notebook open.
	 */
	function showNotebookPanel(): boolean {
		if (!shownNotebookId()) {
			showToast('Open a notebook to talk to its agent');
			return false;
		}
		setNotebookChatOpen(true);
		return true;
	}

	/** Its panel sends it, with the documents dropped there, as its mic button does. */
	async function sayToNotebook(text: string) {
		if (!showNotebookPanel()) return;
		await tick();
		sayInto('notebook', shownNotebookId(), text);
	}

	function pickTranscriptionTarget(text: string) {
		const tab = hotkeyTab();
		if (tab === 'shell') {
			void getActiveShellSession()?.submitChatMessage(text);
		} else if (tab === 'code') {
			void getActiveCodeSession()?.send(text);
		} else if (tab === 'notebooks') {
			void sayToNotebook(text);
		} else if (tab === 'chat') {
			void sendMessage(text);
		}
		// 'jobs' has no chat input — silently drop.
	}

	async function getLastAssistantText(): Promise<string> {
		const tab = hotkeyTab();
		if (tab === 'notebooks') return lastNotebookAnswer();
		const messages =
			tab === 'shell'
				? (getActiveShellSession()?.messages ?? [])
				: tab === 'code'
					? (getActiveCodeSession()?.messages ?? [])
					: (getActiveConversation()?.messages ?? []);
		for (let i = messages.length - 1; i >= 0; i--) {
			const m = messages[i] as ChatMessage;
			if (m.role === 'assistant') {
				const text = messageText(m.content).trim();
				if (text) return text;
			}
		}
		return '';
	}

	function hasNoModifiers(event: KeyboardEvent): boolean {
		return !event.ctrlKey && !event.shiftKey && !event.altKey && !event.metaKey;
	}

	// F2: push-to-talk. On the Shell tab, open the assistant sidebar the
	// moment recording starts so the user sees they're aiming at the
	// assistant — without this the panel only opens once the transcription
	// pipeline completes a couple seconds later. The same in Notebooks.
	function handleVoiceCaptureKey(event: KeyboardEvent) {
		event.preventDefault();
		// A conversation has the microphone, and hears everything already.
		if (event.repeat || getConversation()) return;
		const tab = hotkeyTab();
		if (tab === 'notebooks' && !showNotebookPanel()) return;
		if (tab === 'shell') getActiveShellSession()?.setSidebarOpen(true);
		if (!isVoiceCaptureActive()) void startVoiceCapture();
	}

	/** The session or notebook a hotkey acts on; Chat has one composer. */
	function hotkeySessionId(tab: string): string | undefined {
		if (tab === 'notebooks') return shownNotebookId();
		if (tab === 'code') return getActiveCodeSession()?.id;
		if (tab === 'shell') return getActiveShellSession()?.id;
		return undefined;
	}

	function isShiftF2(event: KeyboardEvent): boolean {
		const others = event.ctrlKey || event.altKey || event.metaKey;
		return event.key === 'F2' && event.shiftKey && !others;
	}

	// Shift+F2: constant listening into the current tab's composer (toggle).
	async function handleListenToggleKey(event: KeyboardEvent) {
		event.preventDefault();
		if (event.repeat || getConversation()) return;
		const tab = hotkeyTab();
		if (tab !== 'chat' && tab !== 'shell' && tab !== 'code' && tab !== 'notebooks') {
			showToast('No composer to dictate into here');
			return;
		}
		if (tab === 'notebooks' && !showNotebookPanel()) return;
		if (tab === 'shell') getActiveShellSession()?.setSidebarOpen(true);
		// The panel or sidebar it opened has a composer after this.
		await tick();
		const surface = tab === 'notebooks' ? 'notebook' : tab;
		await toggleListeningFor(surface, hotkeySessionId(tab));
	}

	// Ctrl+Shift+F2: turn this window's conversation off, from any tab, or start
	// one with the tab's chat or session.
	function handleConversationKey(event: KeyboardEvent): boolean {
		const pressed = event.key === 'F2' && event.ctrlKey && event.shiftKey;
		if (!pressed || event.altKey || event.metaKey) return false;
		event.preventDefault();
		if (event.repeat) return true;
		if (getConversation()) stopConversation();
		else if (isMainPage() && !showSettings && conversationAvailable()) talkHere();
		return true;
	}

	function talkHere(): void {
		const tab = hotkeyTab();
		if (tab === 'notebooks' && !showNotebookPanel()) return;
		if (tab === 'shell') getActiveShellSession()?.setSidebarOpen(true);
		const target = tabTarget(tab);
		if (typeof target === 'string') showToast(target);
		else void startConversation(target);
	}

	// Switching tab, notebook, or Code / Shell session, stops constant listening so
	// dictated text never lands in a composer you can't see. (Each pane stays
	// mounted, so its MicButton can't tell by itself.)
	let lastHotkeyTarget: string | null = null;
	$effect(() => {
		const tab = hotkeyTab();
		const now = `${tab}:${hotkeySessionId(tab) ?? ''}`;
		if (lastHotkeyTarget !== null && now !== lastHotkeyTarget) void stopListening();
		lastHotkeyTarget = now;
	});

	// F3: read the last assistant message aloud.
	async function handleReadAloudKey(event: KeyboardEvent) {
		event.preventDefault();
		if (event.repeat) return;
		const text = await getLastAssistantText();
		if (text) void toggleTts(text).catch((e) => console.warn('Text-to-speech failed:', e));
	}

	// F4 (Shell tab only): dump the last N captured commands + output to the
	// assistant with no prompt. Open the sidebar so the user sees it land.
	function handleDumpCommandsKey(event: KeyboardEvent) {
		event.preventDefault();
		if (event.repeat) return;
		if (hotkeyTab() !== 'shell') return;
		const session = getActiveShellSession();
		if (!session) return;
		session.setSidebarOpen(true);
		void session.submitRecentCommands();
	}

	// Browser-style UI zoom: Cmd on macOS, Ctrl elsewhere — same convention
	// as every browser. The webview engines expose the zoom API but don't
	// ship the browser's keybindings, so we wire them here.
	const isMac = typeof navigator !== 'undefined' && navigator.userAgent.includes('Mac');

	function handleZoomKey(event: KeyboardEvent): boolean {
		// A browser (Remote control) has these keys already: let it zoom.
		if (!desktop) return false;
		const modifier = isMac ? event.metaKey : event.ctrlKey;
		if (!modifier || event.altKey) return false;
		// '=' is the unshifted '+' key; '_' the shifted '-'. NumpadAdd /
		// NumpadSubtract also report '+' / '-' in event.key.
		if (event.key === '+' || event.key === '=') {
			event.preventDefault();
			if (!event.repeat) stepUiScale(1);
			return true;
		}
		if (event.key === '-' || event.key === '_') {
			event.preventDefault();
			if (!event.repeat) stepUiScale(-1);
			return true;
		}
		if (event.key === '0') {
			event.preventDefault();
			if (!event.repeat) resetUiScale();
			return true;
		}
		return false;
	}

	/**
	 * Ctrl / ⌘ + 1–6 picks a main tab. In the capture phase, so it works while
	 * a terminal has focus: xterm takes Ctrl+3 and Ctrl+4 as control codes.
	 */
	function onTabSwitchKeydown(event: KeyboardEvent) {
		const modifier = isMac ? event.metaKey : event.ctrlKey;
		if (!modifier || event.altKey || event.shiftKey || (isMac && event.ctrlKey)) return;
		if (!/^[1-6]$/.test(event.key) || detached || !isMainPage() || showSettings) return;
		const tab = mainTabs()[Number(event.key) - 1];
		// Lean mode hides Home, Notebooks, Shell and Code: their keys are left to the page.
		if (!tab || !visibleTabs().includes(tab)) return;
		event.preventDefault();
		event.stopPropagation();
		setActiveTab(tab);
	}

	function onGlobalKeydown(event: KeyboardEvent) {
		// UI zoom works everywhere — every page, every window, before any
		// page guard.
		if (handleZoomKey(event)) return;
		if (handleConversationKey(event)) return;
		// F1 toggles the shortcuts help — available on every page (incl.
		// settings), so it's handled before the main-page guard below.
		if (event.key === 'F1' && hasNoModifiers(event)) {
			event.preventDefault();
			if (!event.repeat) showHelp = !showHelp;
			return;
		}
		// Settings opens as an overlay on the main route, so isMainPage() is
		// still true while it's up — suppress push-to-talk / read-aloud there.
		if (!isMainPage() || showSettings) return;
		if (isShiftF2(event)) {
			void handleListenToggleKey(event);
			return;
		}
		if (!hasNoModifiers(event)) return;
		if (event.key === 'F2') handleVoiceCaptureKey(event);
		else if (event.key === 'F3') void handleReadAloudKey(event);
		else if (event.key === 'F4') handleDumpCommandsKey(event);
	}

	async function onGlobalKeyup(event: KeyboardEvent) {
		if (!isMainPage() || showSettings) return;
		if (event.key === 'F2') {
			event.preventDefault();
			if (event.shiftKey) return;
			const text = await stopAndTranscribe();
			if (text) pickTranscriptionTarget(text);
		}
	}

	// Guard against the webview navigating to a dropped file. With the native
	// OS file-drop handler disabled (so the chat composers get DOM drop events),
	// any file drop that ISN'T preventDefault'd makes the webview load the
	// file:// URL — which blanks the SPA and looks like the app hung. The
	// composer dropzones handle drops that land on them; this window-level guard
	// neutralizes the navigation default for every other file drop. Gated to
	// file drags so in-app text/element dragging is unaffected. Mirrors the
	// existing link-click / context-menu navigation guards above.
	function isFileDrag(event: DragEvent): boolean {
		return Array.from(event.dataTransfer?.types ?? []).includes('Files');
	}

	function onWindowDragOver(event: DragEvent) {
		if (isFileDrag(event)) event.preventDefault();
	}

	function onWindowDrop(event: DragEvent) {
		if (isFileDrag(event)) event.preventDefault();
	}
</script>

<svelte:window
	onkeydown={onGlobalKeydown}
	onkeydowncapture={onTabSwitchKeydown}
	onkeyup={onGlobalKeyup}
	ondragover={onWindowDragOver}
	ondrop={onWindowDrop}
/>

<svelte:head>
	<link rel="icon" href={favicon} />
</svelte:head>

{#snippet agentModals()}
	<FileConflictModal />
	<SandboxApprovalModal />
	<CommandApprovalModal />
	<McpApprovalModal />
	<MemoryApprovalModal />
	<RepoTrustModal />
	<SkillApprovalModal />
	<ScreenCaptureApprovalModal />
	<CameraApprovalModal />
	<UserQuestionModal />
{/snippet}

{#if !isTauriRuntime() && sessionRole.status === 'unauthenticated'}
	<RemoteAuthGate />
{:else if !isTauriRuntime() && sessionRole.status === 'guest'}
	<!-- New chat moves the guest to another conversation: a fresh shell,
	     and a fresh event stream for it. -->
	{#key sessionRole.conversationId}
		<RemoteGuestShell
			conversationId={sessionRole.conversationId}
			guestChat={sessionRole.guestId !== null}
			name={sessionRole.name}
		/>
	{/key}
	<UserQuestionModal />
{:else if detached}
	{@render children()}
	<!-- Detached Code and Shell windows run turns, so they ask their own
	     approvals: each window has its own approval stores. -->
	{#if rendersAgentModals(page.route.id)}
		{@render agentModals()}
	{/if}
{:else}
	<div class="app-shell">
		<header bind:offsetHeight={headerHeight}>
			<h1>
				Haruspex{#if version}<span class="version">{version}</span>{/if}
				{#if version}<AppUpdateBadge currentVersion={version} />{/if}
			</h1>
			<div class="header-right">
				<LeanModeBadge />
				<ConversationIndicator />
				<CameraIndicator />
				<ServerStatusBadge onOpenLogs={openLogViewer} />
				<!-- Each Code session shows its own model and usage in its header. -->
				{#if getActiveTab() !== 'code'}
					<ContextIndicator jobsActive={getActiveTab() === 'jobs'} />
				{/if}
				<button
					class="header-icon-btn"
					title="Toggle light / dark"
					aria-label="Toggle light / dark theme"
					onclick={toggleTheme}
				>
					{#if effectiveDark}
						<svg
							width="18"
							height="18"
							viewBox="0 0 24 24"
							fill="none"
							stroke="currentColor"
							stroke-width="2"
							stroke-linecap="round"
							stroke-linejoin="round"
						>
							<path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z"></path>
						</svg>
					{:else}
						<svg
							width="18"
							height="18"
							viewBox="0 0 24 24"
							fill="none"
							stroke="currentColor"
							stroke-width="2"
							stroke-linecap="round"
							stroke-linejoin="round"
						>
							<circle cx="12" cy="12" r="5"></circle>
							<line x1="12" y1="1" x2="12" y2="3"></line>
							<line x1="12" y1="21" x2="12" y2="23"></line>
							<line x1="4.22" y1="4.22" x2="5.64" y2="5.64"></line>
							<line x1="18.36" y1="18.36" x2="19.78" y2="19.78"></line>
							<line x1="1" y1="12" x2="3" y2="12"></line>
							<line x1="21" y1="12" x2="23" y2="12"></line>
							<line x1="4.22" y1="19.78" x2="5.64" y2="18.36"></line>
							<line x1="18.36" y1="5.64" x2="19.78" y2="4.22"></line>
						</svg>
					{/if}
				</button>
				<button
					class="header-icon-btn"
					title="Sidecar Logs"
					aria-label="View logs"
					onclick={toggleLogViewer}
				>
					<svg
						width="18"
						height="18"
						viewBox="0 0 24 24"
						fill="none"
						stroke="currentColor"
						stroke-width="2"
						stroke-linecap="round"
						stroke-linejoin="round"
					>
						<polyline points="4 17 10 11 4 5"></polyline>
						<line x1="12" y1="19" x2="20" y2="19"></line>
					</svg>
				</button>
				<button
					class="header-icon-btn"
					title="Keyboard shortcuts (F1)"
					aria-label="Keyboard shortcuts (F1)"
					onclick={() => (showHelp = !showHelp)}
				>
					<svg
						width="18"
						height="18"
						viewBox="0 0 24 24"
						fill="none"
						stroke="currentColor"
						stroke-width="2"
						stroke-linecap="round"
						stroke-linejoin="round"
					>
						<circle cx="12" cy="12" r="10"></circle>
						<path d="M9.09 9a3 3 0 0 1 5.83 1c0 2-3 3-3 3"></path>
						<line x1="12" y1="17" x2="12.01" y2="17"></line>
					</svg>
				</button>
				<button
					class="header-icon-btn"
					title={showSettings ? 'Close Settings' : 'Settings'}
					aria-label="Settings"
					aria-pressed={showSettings}
					onclick={toggleSettings}
				>
					<svg
						width="18"
						height="18"
						viewBox="0 0 24 24"
						fill="none"
						stroke="currentColor"
						stroke-width="2"
						stroke-linecap="round"
						stroke-linejoin="round"
					>
						<circle cx="12" cy="12" r="3"></circle>
						<path
							d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 0 1 0 2.83 2 2 0 0 1-2.83 0l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-2 2 2 2 0 0 1-2-2v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 0 1-2.83 0 2 2 0 0 1 0-2.83l.06-.06A1.65 1.65 0 0 0 4.68 15a1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1-2-2 2 2 0 0 1 2-2h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 0 1 0-2.83 2 2 0 0 1 2.83 0l.06.06A1.65 1.65 0 0 0 9 4.68a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 2-2 2 2 0 0 1 2 2v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 0 1 2.83 0 2 2 0 0 1 0 2.83l-.06.06A1.65 1.65 0 0 0 19.4 9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 2 2 2 2 0 0 1-2 2h-.09a1.65 1.65 0 0 0-1.51 1z"
						></path>
					</svg>
				</button>
				{#if sessionUserId() !== null}
					<button
						class="header-icon-btn"
						title="Sign out"
						aria-label="Sign out"
						onclick={() => void signOut()}
					>
						<svg
							width="18"
							height="18"
							viewBox="0 0 24 24"
							fill="none"
							stroke="currentColor"
							stroke-width="2"
							stroke-linecap="round"
							stroke-linejoin="round"
						>
							<path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4"></path>
							<polyline points="16 17 21 12 16 7"></polyline>
							<line x1="21" y1="12" x2="9" y2="12"></line>
						</svg>
					</button>
				{/if}
			</div>
		</header>

		<main>
			{@render children()}
			{#if showSettings}
				<div class="settings-overlay">
					<SettingsPanel onclose={closeSettings} />
				</div>
			{/if}
		</main>
	</div>

	<LogViewer open={showLogs} onclose={closeLogViewer} />
	<HelpModal open={showHelp} onclose={() => (showHelp = false)} />

	<!-- After the safety notice, never over it. -->
	{#if offerLean && !showStartupNotice}
		<LeanModeNotice onclose={() => (offerLean = false)} />
	{/if}
	{#if showStartupNotice}
		<StartupNoticeDialog onclose={() => (showStartupNotice = false)} />
	{/if}

	{@render agentModals()}
	<EmailReviewModal />
	<HostFolderPickerModal />
	<GitHubIssueModal />
	<FileEditorModal />
{/if}

<!-- One picture viewer per window, for any tab or modal that enlarges one. -->
<ImageViewerHost />
<NotebookPickerHost />
<RowMenuHost />
<SelectionMenu />

<!-- Toast host lives outside the detached-shell branch: each webview
     window has its own store instance, and errors surface in detached
     shell windows too. -->
<Toasts below={getConversation() ? headerHeight : 0} />

<style>
	/* dvh, not vh: a phone's browser counts the strip behind its address bar
	   in 100vh, and what is at the bottom, the chat box, ends up under it. */
	.app-shell {
		display: flex;
		flex-direction: column;
		height: 100vh;
		height: 100dvh;
	}

	header {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 16px;
		padding: 9px 16px;
		border-bottom: 1px solid var(--border);
		background: var(--bg-primary);
	}

	header h1 {
		font-size: 1.1rem;
		margin: 0;
		font-weight: 600;
		flex-shrink: 0;
		white-space: nowrap;
	}

	.version {
		margin-left: 0.4em;
		font-size: 0.8rem;
		font-weight: 400;
		color: var(--text-secondary);
	}

	.header-right {
		display: flex;
		align-items: center;
		gap: 10px;
		min-width: 0;
	}

	.header-icon-btn {
		background: none;
		border: none;
		color: var(--text-secondary);
		display: flex;
		align-items: center;
		padding: 4px;
		border-radius: 4px;
		cursor: pointer;
		transition: color 0.15s;
	}

	.header-icon-btn:hover {
		color: var(--text-primary);
	}

	/* A phone: Settings and Sign out, at the end, stay on the screen. */
	@media (max-width: 480px) {
		header {
			gap: 8px;
			padding: 9px 10px;
		}

		.header-right {
			gap: 6px;
		}

		/* The meter's bar goes under its numbers. */
		.header-right :global(.context-indicator) {
			flex-direction: column;
			align-items: stretch;
			gap: 3px;
		}

		.header-right :global(.context-bar) {
			width: auto;
		}

		/* A conversation's sign gets a line of its own, above the rest. */
		.header-right:has(:global(.conversation-badge)) {
			flex-wrap: wrap;
			justify-content: flex-end;
			row-gap: 3px;
		}

		.header-right:has(:global(.conversation-badge))::before {
			content: '';
			order: -1;
			flex-basis: 100%;
		}

		.header-right :global(.conversation-badge) {
			order: -2;
		}

		/* Its width is what the others leave, or it would start a third line. */
		.header-right:has(:global(.conversation-badge)) :global(.status-badge) {
			flex: 1 1 0;
			max-width: max-content;
		}
	}

	main {
		flex: 1;
		min-height: 0;
		overflow: hidden;
		position: relative;
	}

	/* Settings overlay covers the main content area (the Shell tab stays
	   mounted underneath so its PTY survives). Anchored to <main> via
	   position: relative above; sits below the header. */
	.settings-overlay {
		position: absolute;
		inset: 0;
		z-index: 20;
		/* Settings' rail and pane scroll themselves. A scroll bar here sat on
		   top of the pane's and took its drags. */
		display: flex;
		flex-direction: column;
		overflow: hidden;
		background: var(--bg-primary);
	}
</style>
