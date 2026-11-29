import { invoke } from '@tauri-apps/api/core';
import { describe, it, expect, vi, beforeEach } from 'vitest';
import type { RunCommandResult } from '#lib/ipc/gen/RunCommandResult.ts';
import { makeToolContext } from '#lib/testing/toolContext.ts';
import { invokeRouter, type InvokeRoute } from '#lib/testing/invoke.ts';
// Imported once, statically: the tool registry pulls in a large module graph
// whose first load takes seconds, and inside a test that load counts against
// the 5 s test timeout, which a busy machine overruns (#409).
import { executeTool, getToolSchemas } from '#lib/agent/tools/index.ts';
import { NOTEBOOK_TOOLS } from './notebook';

const mocks = vi.hoisted(() => ({
	askCommandApproval: vi.fn(),
	isSessionApproved: vi.fn(() => false),
	approveSession: vi.fn(),
	registerWatch: vi.fn(() => 'watch-1'),
	registerCodeBgWatch: vi.fn(() => 'watch-2')
}));

vi.mock('@tauri-apps/api/core', async () =>
	(await import('#lib/testing/invoke.ts')).mockTauriCore()
);
vi.mock('#lib/stores/codeCommandApproval.svelte.ts', () => ({
	askCommandApproval: mocks.askCommandApproval,
	isSessionApproved: mocks.isSessionApproved,
	approveSession: mocks.approveSession,
	codeApprovalKey: (id: string) => `code:${id}`,
	SHELL_APPROVAL_KEY: 'shell'
}));
vi.mock('#lib/shell/backgroundWatch.ts', () => ({
	registerWatch: mocks.registerWatch,
	registerCodeBgWatch: mocks.registerCodeBgWatch
}));

const codeCtx = makeToolContext({
	workingDir: '/work',
	codeMode: true
});

const okResult: RunCommandResult = {
	stdout: 'hello\n',
	stderr: '',
	exit_code: 0,
	killed: false,
	duration_ms: 5,
	out_of_memory: false,
	memory_limit_mb: 32768
};

/** Answer `invoke` by command; any other command resolves to undefined. */
function routeInvoke(routes: Record<string, InvokeRoute>): void {
	vi.mocked(invoke).mockImplementation(invokeRouter(routes, undefined));
}

function runResultDefaults(over: Partial<RunCommandResult> = {}): RunCommandResult {
	return { ...okResult, ...over };
}

beforeEach(() => {
	vi.mocked(invoke).mockReset();
	mocks.askCommandApproval.mockReset();
	mocks.isSessionApproved.mockReset().mockReturnValue(false);
	mocks.approveSession.mockReset();
	mocks.registerWatch.mockReset().mockReturnValue('watch-1');
	mocks.registerCodeBgWatch.mockReset().mockReturnValue('watch-2');
	routeInvoke({
		run_command_capture: () => runResultDefaults(),
		code_write_overflow: '/tmp/overflow.txt'
	});
});

describe('run_command risk gate', () => {
	it('runs a safe command without prompting', async () => {
		const out = await executeTool('run_command', { command: 'ls -la' }, codeCtx);
		expect(mocks.askCommandApproval).not.toHaveBeenCalled();
		expect(invoke).toHaveBeenCalledWith(
			'run_command_capture',
			expect.objectContaining({ command: 'ls -la', cwd: '/work' })
		);
		expect(out.result).toContain('Exit code: 0');
		expect(out.result).toContain('hello');
	});

	it('passes the memory limit, and tells the model when a command outgrew it', async () => {
		// A coding run's go test hit a loop that never ended, filled RAM and
		// swap, and took the app down with it. Killed under a ceiling, the
		// model has to hear why, or it re-runs the same command.
		routeInvoke({
			run_command_capture: () =>
				runResultDefaults({ exit_code: 1, stdout: 'signal: killed', out_of_memory: true })
		});
		const out = await executeTool('run_command', { command: 'go test ./...' }, codeCtx);
		expect(invoke).toHaveBeenCalledWith(
			'run_command_capture',
			expect.objectContaining({ memoryLimitPercent: 50 })
		);
		expect(out.result).toContain('went over its 32.0 GB memory limit');
		expect(out.result).toContain('do not re-run it unchanged');
		expect(out.result).toContain('signal: killed');
	});

	it('denies a risky command WITHOUT prompting during an unattended run', async () => {
		// A real unattended run parked ~15 minutes on the rm approval modal.
		// Under runWithAutoApprove (how every job turn executes) the gate must
		// deny-with-guidance, never open a modal — and never auto-run: shell
		// commands are not sandboxed to the working dir the way fs writes are.
		const { runWithAutoApprove } = await import('#lib/stores/approvalOverride.ts');
		const out = await runWithAutoApprove(() =>
			executeTool('run_command', { command: 'rm -rf build' }, codeCtx)
		);
		expect(mocks.askCommandApproval).not.toHaveBeenCalled();
		expect(invoke).not.toHaveBeenCalledWith('run_command_capture', expect.anything());
		expect(out.result).toContain('unattended');
		expect(out.result).toContain('Do not retry');
	});

	it('still runs SAFE commands in an unattended run', async () => {
		const { runWithAutoApprove } = await import('#lib/stores/approvalOverride.ts');
		const out = await runWithAutoApprove(() =>
			executeTool('run_command', { command: 'ls -la' }, codeCtx)
		);
		expect(out.result).toContain('Exit code: 0');
	});

	it('prompts (not denies) during an ATTENDED job turn — the preflight case', async () => {
		// Preflight runs inside runWithAutoApprove like every job turn, but with
		// the user present (interactive) and instructed to trial-run candidate
		// commands. A real preflight was denied with "nobody is present to
		// approve" while the user sat at the keyboard.
		mocks.askCommandApproval.mockResolvedValue('deny');
		const { runWithAutoApprove } = await import('#lib/stores/approvalOverride.ts');
		await runWithAutoApprove(() =>
			executeTool('run_command', { command: 'rm -rf build' }, { ...codeCtx, interactive: true })
		);
		expect(mocks.askCommandApproval).toHaveBeenCalled();
	});

	it('prompts on a risky command and aborts on deny', async () => {
		mocks.askCommandApproval.mockResolvedValue('deny');
		const out = await executeTool('run_command', { command: 'rm -rf /' }, codeCtx);
		expect(mocks.askCommandApproval).toHaveBeenCalled();
		expect(invoke).not.toHaveBeenCalledWith('run_command_capture', expect.anything());
		expect(out.result).toContain('denied');
	});

	it('runs after allow_once without flipping session approval', async () => {
		mocks.askCommandApproval.mockResolvedValue('allow_once');
		await executeTool('run_command', { command: 'sudo reboot' }, codeCtx);
		expect(invoke).toHaveBeenCalledWith('run_command_capture', expect.anything());
		expect(mocks.approveSession).not.toHaveBeenCalled();
	});

	it('flips session approval on allow_session', async () => {
		mocks.askCommandApproval.mockResolvedValue('allow_session');
		await executeTool('run_command', { command: 'sudo reboot' }, codeCtx);
		expect(mocks.approveSession).toHaveBeenCalledWith('shell');
	});

	it("keys a Code session's approval by its id", async () => {
		mocks.askCommandApproval.mockResolvedValue('allow_session');
		await executeTool(
			'run_command',
			{ command: 'sudo reboot' },
			{ ...codeCtx, codeSessionId: 's1' }
		);
		expect(mocks.isSessionApproved).toHaveBeenCalledWith('code:s1');
		expect(mocks.approveSession).toHaveBeenCalledWith('code:s1');
	});

	it('skips the prompt when codeAutoApprove is on', async () => {
		await executeTool(
			'run_command',
			{ command: 'rm -rf /' },
			{ ...codeCtx, codeAutoApprove: true }
		);
		expect(mocks.askCommandApproval).not.toHaveBeenCalled();
		expect(invoke).toHaveBeenCalledWith('run_command_capture', expect.anything());
	});

	it('skips the prompt when the session is already approved', async () => {
		mocks.isSessionApproved.mockReturnValue(true);
		await executeTool('run_command', { command: 'rm -rf /' }, codeCtx);
		expect(mocks.askCommandApproval).not.toHaveBeenCalled();
		expect(invoke).toHaveBeenCalledWith('run_command_capture', expect.anything());
	});
});

describe('run_command output handling', () => {
	it('states success explicitly when exit 0 produces no output', async () => {
		routeInvoke({
			run_command_capture: () => runResultDefaults({ stdout: '', stderr: '', exit_code: 0 })
		});
		const out = await executeTool('run_command', { command: './my-gui' }, codeCtx);
		expect(out.result).toContain('succeeded with no output');
	});

	it('leads with the exit code and reports a killed command', async () => {
		routeInvoke({
			run_command_capture: () => runResultDefaults({ killed: true, exit_code: null })
		});
		const out = await executeTool('run_command', { command: 'sleep 99' }, codeCtx);
		expect(out.result).toContain('killed');
	});

	it('spills oversized output to a temp file', async () => {
		const big = 'x'.repeat(40 * 1024);
		routeInvoke({
			run_command_capture: () => runResultDefaults({ stdout: big }),
			code_write_overflow: '/tmp/overflow.txt'
		});
		const out = await executeTool('run_command', { command: 'cat big' }, codeCtx);
		expect(invoke).toHaveBeenCalledWith('code_write_overflow', expect.anything());
		expect(out.result).toContain('/tmp/overflow.txt');
		expect(out.result).toContain('fs_read_text');

		// The Code tab can read that file back, though it is outside the folder.
		vi.mocked(invoke).mockClear();
		await executeTool('fs_read_text', { path: '/tmp/overflow.txt' }, codeCtx);
		expect(invoke).toHaveBeenCalledWith(
			'fs_read_text_absolute',
			expect.objectContaining({ path: '/tmp/overflow.txt' })
		);
		// Any other file outside it still goes through the folder's own check.
		vi.mocked(invoke).mockClear();
		await executeTool('fs_read_text', { path: '/tmp/other.txt' }, codeCtx);
		expect(invoke).toHaveBeenCalledWith(
			'fs_read_text',
			expect.objectContaining({ relPath: '/tmp/other.txt' })
		);
	});

	it('cancels the host process when the signal aborts mid-run', async () => {
		const controller = new AbortController();
		let resolveRun: (v: unknown) => void = () => {};
		routeInvoke({ run_command_capture: () => new Promise((r) => (resolveRun = r)) });
		const p = executeTool(
			'run_command',
			{ command: 'sleep 99' },
			{ ...codeCtx, signal: controller.signal }
		);
		// Let the approval gate resolve and runHostCommand register its abort
		// listener, then abort while the command is "running".
		await new Promise((r) => setTimeout(r, 0));
		controller.abort();
		expect(invoke).toHaveBeenCalledWith('run_command_cancel', expect.anything());
		resolveRun(runResultDefaults({ killed: true, exit_code: null }));
		await p;
	});
});

describe('code_grep / code_glob formatting', () => {
	it('formats grep matches as file:line: text', async () => {
		vi.mocked(invoke).mockResolvedValueOnce({
			matches: [{ path: 'src/a.rs', line: 12, text: 'fn needle()', is_match: true }],
			truncated: false,
			counts: [],
			total: 0,
			files: []
		});
		const out = await executeTool('code_grep', { pattern: 'needle' }, codeCtx);
		expect(out.result).toBe('src/a.rs:12: fn needle()');
	});

	it('formats count mode as per-file totals + grand total', async () => {
		vi.mocked(invoke).mockResolvedValueOnce({
			matches: [],
			truncated: false,
			counts: [
				{ path: 'src/a.rs', count: 2 },
				{ path: 'src/b.rs', count: 1 }
			],
			total: 3,
			files: []
		});
		const out = await executeTool('code_grep', { pattern: 'x', count: true }, codeCtx);
		expect(out.result).toBe('src/a.rs: 2\nsrc/b.rs: 1\nTotal: 3 in 2 files');
	});

	it('formats files_only mode as a bare file list', async () => {
		vi.mocked(invoke).mockResolvedValueOnce({
			matches: [],
			truncated: false,
			counts: [],
			total: 0,
			files: ['src/a.rs', 'src/b.rs']
		});
		const out = await executeTool('code_grep', { pattern: 'x', files_only: true }, codeCtx);
		expect(out.result).toBe('src/a.rs\nsrc/b.rs');
	});

	it('marks context lines with a "-" separator (grep -C style)', async () => {
		vi.mocked(invoke).mockResolvedValueOnce({
			matches: [
				{ path: 'a.rs', line: 1, text: 'fn main() {', is_match: false },
				{ path: 'a.rs', line: 2, text: 'needle();', is_match: true },
				{ path: 'a.rs', line: 3, text: '}', is_match: false }
			],
			truncated: false,
			counts: [],
			total: 0,
			files: []
		});
		const out = await executeTool('code_grep', { pattern: 'needle', context: 1 }, codeCtx);
		expect(out.result).toBe('a.rs-1: fn main() {\na.rs:2: needle();\na.rs-3: }');
	});

	it('reports no grep matches', async () => {
		vi.mocked(invoke).mockResolvedValueOnce({ matches: [], truncated: false });
		const out = await executeTool('code_grep', { pattern: 'zzz' }, codeCtx);
		expect(out.result).toBe('No matches.');
	});

	it('surfaces the grep overflow note', async () => {
		vi.mocked(invoke).mockResolvedValueOnce({
			matches: [{ path: 'a', line: 1, text: 'x' }],
			truncated: true
		});
		const out = await executeTool('code_grep', { pattern: 'x' }, codeCtx);
		expect(out.result).toContain('truncated');
	});

	it('formats glob paths and the empty case', async () => {
		vi.mocked(invoke).mockResolvedValueOnce({ paths: ['src/a.ts', 'src/b.ts'], truncated: false });
		const out = await executeTool('code_glob', { pattern: '**/*.ts' }, codeCtx);
		expect(out.result).toBe('src/a.ts\nsrc/b.ts');

		vi.mocked(invoke).mockResolvedValueOnce({ paths: [], truncated: false });
		const empty = await executeTool('code_glob', { pattern: '**/*.zzz' }, codeCtx);
		expect(empty.result).toBe('No files match.');
	});
});

describe('Shell + Code combined mode', () => {
	const shellCodeCtx = {
		workingDir: null,
		shellCwd: '/proj',
		pendingImages: [],
		deepResearch: false,
		shellMode: true,
		codeMode: true,
		codeAutoApprove: false,
		filesWrittenThisTurn: new Set<string>()
	};

	it('code_grep roots at the live shell CWD', async () => {
		vi.mocked(invoke).mockResolvedValueOnce({ matches: [], truncated: false });
		await executeTool('code_grep', { pattern: 'x' }, shellCodeCtx);
		expect(invoke).toHaveBeenCalledWith(
			'code_grep',
			expect.objectContaining({ root: '/proj', pattern: 'x' })
		);
	});

	it('code_grep / code_glob pass the WSL distro only for a shell-cwd root', async () => {
		const { updateSettings } = await import('#lib/stores/settings.ts');
		updateSettings({ shellSelection: { kind: 'wsl', distro: 'Ubuntu-24.04' } });
		try {
			vi.mocked(invoke).mockResolvedValue({ matches: [], truncated: false });
			await executeTool('code_grep', { pattern: 'x' }, shellCodeCtx);
			expect(invoke).toHaveBeenCalledWith(
				'code_grep',
				expect.objectContaining({ root: '/proj', wslDistro: 'Ubuntu-24.04' })
			);
			vi.mocked(invoke).mockResolvedValue({ paths: [], truncated: false });
			await executeTool('code_glob', { pattern: '**/*.rs' }, shellCodeCtx);
			expect(invoke).toHaveBeenCalledWith(
				'code_glob',
				expect.objectContaining({ root: '/proj', wslDistro: 'Ubuntu-24.04' })
			);
			// A host-folder Code session has no distro, whatever the Shell tab picked.
			vi.mocked(invoke).mockClear();
			await executeTool('code_glob', { pattern: '**/*.rs' }, codeCtx);
			expect(vi.mocked(invoke).mock.calls[0][1]).not.toHaveProperty('wslDistro');
			// A WSL Code session searches in its own distro.
			vi.mocked(invoke).mockClear();
			await executeTool('code_glob', { pattern: '**/*.rs' }, { ...codeCtx, wslDistro: 'Debian' });
			expect(vi.mocked(invoke).mock.calls[0][1]).toMatchObject({ wslDistro: 'Debian' });
		} finally {
			updateSettings({ shellSelection: null });
		}
	});

	it("reads a WSL Code session's files through its distro's share", async () => {
		vi.mocked(invoke).mockResolvedValueOnce('text');
		await executeTool(
			'fs_read_text',
			{ path: 'src/a.ts' },
			{ ...codeCtx, workingDir: '/home/tim/p', wslDistro: 'Debian' }
		);
		expect(invoke).toHaveBeenCalledWith(
			'fs_read_text',
			expect.objectContaining({
				workdir: String.raw`\\wsl.localhost\Debian\home\tim\p`,
				relPath: 'src/a.ts'
			})
		);
	});

	it("runs a Code session's commands in its own distro, never the Shell tab's pick", async () => {
		const { updateSettings } = await import('#lib/stores/settings.ts');
		updateSettings({ shellSelection: { kind: 'wsl', distro: 'Ubuntu-24.04' } });
		try {
			await executeTool('run_command', { command: 'ls' }, codeCtx);
			expect(invoke).toHaveBeenCalledWith(
				'run_command_capture',
				expect.objectContaining({ shell: null })
			);
			vi.mocked(invoke).mockClear();
			await executeTool(
				'run_command',
				{ command: 'ls' },
				{ ...codeCtx, workingDir: '/home/tim/p', wslDistro: 'Debian' }
			);
			expect(invoke).toHaveBeenCalledWith(
				'run_command_capture',
				expect.objectContaining({ cwd: '/home/tim/p', shell: { kind: 'wsl', distro: 'Debian' } })
			);
			// The Shell tab's Code mode still follows its picker.
			vi.mocked(invoke).mockClear();
			await executeTool(
				'run_command',
				{ command: 'ls' },
				{ ...shellCodeCtx, shellSessionId: null }
			);
			expect(invoke).toHaveBeenCalledWith(
				'run_command_capture',
				expect.objectContaining({ shell: { kind: 'wsl', distro: 'Ubuntu-24.04' } })
			);
		} finally {
			updateSettings({ shellSelection: null });
		}
	});

	it('fs_edit_text dispatches absolute (shell CWD) in Code mode', async () => {
		vi.mocked(invoke).mockResolvedValueOnce({
			first_changed_line: 1,
			line_before: 'a',
			line_after: 'b',
			used_fuzzy: false
		});
		await executeTool('fs_edit_text', { path: 'foo.ts', old_str: 'a', new_str: 'b' }, shellCodeCtx);
		expect(invoke).toHaveBeenCalledWith('fs_edit_text_absolute', {
			path: '/proj/foo.ts',
			oldStr: 'a',
			newStr: 'b'
		});
	});
});

describe('the Code tab root (codeMode without shellMode)', () => {
	// A stale shell cwd must not leak in: outside shell mode the tools root
	// at the session's working directory, whatever else the context carries.
	const tabCtx = { ...codeCtx, shellCwd: '/elsewhere' };

	it('code_grep and code_glob root at the working directory, not the shell cwd', async () => {
		vi.mocked(invoke).mockResolvedValueOnce({ matches: [], truncated: false });
		await executeTool('code_grep', { pattern: 'x' }, tabCtx);
		expect(invoke).toHaveBeenCalledWith('code_grep', expect.objectContaining({ root: '/work' }));
		vi.mocked(invoke).mockResolvedValueOnce({ paths: [], truncated: false });
		await executeTool('code_glob', { pattern: '*' }, tabCtx);
		expect(invoke).toHaveBeenCalledWith('code_glob', expect.objectContaining({ root: '/work' }));
	});

	it('run_command runs in the working directory', async () => {
		await executeTool('run_command', { command: 'pwd' }, tabCtx);
		expect(invoke).toHaveBeenCalledWith(
			'run_command_capture',
			expect.objectContaining({ cwd: '/work' })
		);
	});
});

describe('run_command PTY driving', () => {
	const ptyCtx = {
		workingDir: null,
		shellCwd: '/proj',
		shellSessionId: 1,
		pendingImages: [],
		deepResearch: false,
		shellMode: true,
		codeMode: true,
		codeAutoApprove: true, // skip the approval prompt in these tests
		filesWrittenThisTurn: new Set<string>()
	};

	it('drives the live PTY and reports the captured exit code', async () => {
		// The command completes once it has been written to the terminal.
		let written = false;
		routeInvoke({
			shell_write: () => {
				written = true;
			},
			shell_platform_supported: true,
			shell_get_context: () => ({
				completed_total: written ? 1 : 0,
				marker_count: 2,
				current_cwd: '/proj'
			}),
			shell_get_recent_commands: [
				{ commandLine: 'ls', output: 'a.txt\n', exitCode: 0, cwd: '/proj', truncated: false }
			]
		});
		const out = await executeTool('run_command', { command: 'ls' }, ptyCtx);
		expect(invoke).toHaveBeenCalledWith('shell_write', expect.objectContaining({ sessionId: 1 }));
		expect(out.result).toContain('Exit code: 0');
		expect(out.result).toContain('a.txt');
		expect(invoke).not.toHaveBeenCalledWith('run_command_capture', expect.anything());
	});

	it('falls back to one-shot when codeCommandExec is "oneshot"', async () => {
		const { updateSettings } = await import('#lib/stores/settings.ts');
		updateSettings({ codeCommandExec: 'oneshot' });
		routeInvoke({ run_command_capture: () => runResultDefaults() });
		await executeTool('run_command', { command: 'ls' }, ptyCtx);
		expect(invoke).toHaveBeenCalledWith(
			'run_command_capture',
			expect.objectContaining({ cwd: '/proj' })
		);
		updateSettings({ codeCommandExec: 'auto' });
	});

	it('refuses to inject when the terminal is already busy', async () => {
		routeInvoke({
			shell_platform_supported: true,
			// The busy check reads just the command line — asking for the recent
			// commands would serialize the in-flight command's whole output.
			shell_pending_command: 'go run main.go',
			shell_get_context: { marker_count: 2 }
		});
		const out = await executeTool('run_command', { command: 'kill %1' }, ptyCtx);
		expect(out.result).toContain('busy running');
		expect(out.result).toContain('go run main.go');
		// Refused: never wrote the new command into the PTY.
		expect(invoke).not.toHaveBeenCalledWith('shell_write', expect.anything());
	});

	it('falls back to one-shot when the platform is unsupported', async () => {
		routeInvoke({
			shell_platform_supported: false,
			run_command_capture: () => runResultDefaults()
		});
		await executeTool('run_command', { command: 'ls' }, ptyCtx);
		expect(invoke).toHaveBeenCalledWith('run_command_capture', expect.anything());
	});

	it('sends Ctrl-C to the PTY on abort', async () => {
		const controller = new AbortController();
		routeInvoke({
			shell_platform_supported: true,
			shell_get_context: { completed_total: 0, marker_count: 2, current_cwd: '/proj' },
			// Idle terminal (no pending command) so the busy-guard lets us inject.
			shell_get_recent_commands: []
		});
		const p = executeTool(
			'run_command',
			{ command: 'sleep 99', timeout_secs: 2 },
			{ ...ptyCtx, signal: controller.signal }
		);
		// Abort once the command is in the terminal, not after a guessed delay.
		await vi.waitFor(() =>
			expect(invoke).toHaveBeenCalledWith(
				'shell_write',
				expect.objectContaining({ data: expect.stringContaining('sleep 99') })
			)
		);
		controller.abort();
		await p;
		expect(invoke).toHaveBeenCalledWith('shell_write', expect.objectContaining({ data: '\x03' }));
	});
});

describe('run_command in a confined run', () => {
	const sandboxed = { ...codeCtx, codeAutoApprove: true, shellSandbox: 'NoNetwork' as const };

	it('passes the sandbox to run_command_capture', async () => {
		await executeTool('run_command', { command: 'cargo test' }, sandboxed);
		expect(invoke).toHaveBeenCalledWith(
			'run_command_capture',
			expect.objectContaining({ command: 'cargo test', sandbox: 'NoNetwork' })
		);
	});

	it('passes none outside one', async () => {
		await executeTool('run_command', { command: 'ls' }, codeCtx);
		expect(invoke).toHaveBeenCalledWith(
			'run_command_capture',
			expect.objectContaining({ sandbox: null })
		);
	});

	it('never drives the PTY, which runs outside the sandbox', async () => {
		routeInvoke({ shell_platform_supported: true, run_command_capture: () => runResultDefaults() });
		await executeTool(
			'run_command',
			{ command: 'ls' },
			{ ...sandboxed, shellSessionId: 1, shellCwd: '/work' }
		);
		expect(invoke).not.toHaveBeenCalledWith('shell_write', expect.anything());
		expect(invoke).toHaveBeenCalledWith(
			'run_command_capture',
			expect.objectContaining({ sandbox: 'NoNetwork' })
		);
	});

	it('refuses a background command', async () => {
		const out = await executeTool(
			'run_command',
			{ command: 'npm run dev', background: true },
			sandboxed
		);
		expect(out.result).toContain('sandboxed');
		expect(invoke).not.toHaveBeenCalledWith('run_command_capture', expect.anything());
	});
});

describe('run_command background / watch', () => {
	const ptyCtx = {
		workingDir: null,
		shellCwd: '/proj',
		shellSessionId: 1,
		pendingImages: [],
		deepResearch: false,
		shellMode: true,
		codeMode: true,
		codeAutoApprove: true,
		filesWrittenThisTurn: new Set<string>()
	};

	// Mock the PTY so runInPtyBackground's wrapper "runs" and the captured
	// output carries the HSP_BG marker line it parses for pid/log/done.
	function mockBackgroundPty(context?: { shellPath: string; shellName: string }) {
		// The command completes once it has been written to the terminal.
		let written = false;
		routeInvoke({
			shell_write: () => {
				written = true;
			},
			shell_platform_supported: true,
			shell_get_context: () => ({
				completed_total: written ? 1 : 0,
				marker_count: 2,
				current_cwd: '/proj',
				context
			}),
			shell_get_recent_commands: [
				{
					commandLine: 'bg',
					output: 'HSP_BG pid=12345 log=/tmp/hsp-bg-AAA done=/tmp/hsp-bg-AAA.done\n',
					exitCode: 0,
					cwd: '/proj',
					truncated: false
				}
			]
		});
	}

	it('background:true detaches and returns the pid + log path, without watching', async () => {
		mockBackgroundPty();
		const out = await executeTool(
			'run_command',
			{ command: 'npm run dev', background: true },
			ptyCtx
		);
		expect(out.result).toContain('Started in the background');
		expect(out.result).toContain('12345');
		expect(out.result).toContain('/tmp/hsp-bg-AAA');
		expect(mocks.registerWatch).not.toHaveBeenCalled();
		// The detaching wrapper is what got injected (not a plain foreground run).
		expect(invoke).toHaveBeenCalledWith('shell_write', expect.objectContaining({ sessionId: 1 }));
	});

	it('watch:true also registers a watch for the owning session', async () => {
		mockBackgroundPty();
		const out = await executeTool('run_command', { command: 'pytest -q', watch: true }, ptyCtx);
		expect(out.result).toContain('watch on');
		expect(out.result).toContain('12345');
		expect(mocks.registerWatch).toHaveBeenCalledTimes(1);
		expect(mocks.registerWatch).toHaveBeenCalledWith(
			expect.objectContaining({
				ptySessionId: 1,
				command: 'pytest -q',
				logPath: '/tmp/hsp-bg-AAA',
				donePath: '/tmp/hsp-bg-AAA.done'
			})
		);
	});

	it('watch:true hands the watch the kill count from before the command started', async () => {
		mockBackgroundPty();
		const route = vi.mocked(invoke).getMockImplementation()!;
		vi.mocked(invoke).mockImplementation((cmd, args) =>
			cmd === 'shell_memory_status'
				? Promise.resolve({ limitMb: 8192, oomKills: 4 } as never)
				: route(cmd, args)
		);
		await executeTool('run_command', { command: 'pytest -q', watch: true }, ptyCtx);
		expect(mocks.registerWatch).toHaveBeenCalledWith(
			expect.objectContaining({ oomKillsAtStart: 4 })
		);
	});

	it('reports a line the shell rejected instead of waiting out the timeout', async () => {
		// Fish refusing bash syntax: the prompt is redrawn (new markers) but
		// nothing starts and nothing finishes.
		let written = false;
		routeInvoke({
			shell_write: () => {
				written = true;
			},
			shell_platform_supported: true,
			shell_pending_command: null,
			shell_get_context: () => ({
				completed_total: 0,
				marker_count: 2,
				marker_total: written ? 4 : 2,
				output_total: 100,
				current_cwd: '/proj',
				context: { shellPath: '/usr/bin/fish', shellName: 'fish' }
			}),
			shell_output_since: "fish: Unsupported use of '='. In fish, please use 'set x 1'."
		});
		const started = Date.now();
		const out = await executeTool('run_command', { command: 'x=1', timeout_secs: 30 }, ptyCtx);
		expect(Date.now() - started).toBeLessThan(5000);
		expect(out.result).toContain('did not run this command');
		expect(out.result).toContain("Unsupported use of '='");
		expect(out.result).toContain('runs fish');
		expect(invoke).toHaveBeenCalledWith('shell_output_since', { sessionId: 1, from: 100 });
		// Fish 4 keeps the refused line in its editor; Ctrl-C clears it so the
		// next command isn't appended to it.
		expect(invoke).toHaveBeenLastCalledWith('shell_write', { sessionId: 1, data: '\x03' });
	});

	it('does not read a running command as rejected', async () => {
		// New markers while the command is still pending are its own start
		// marker, not a refusal.
		let written = false;
		let polls = 0;
		routeInvoke({
			shell_write: () => {
				written = true;
			},
			shell_platform_supported: true,
			shell_pending_command: () => (written ? 'sleep 1' : null),
			shell_get_context: () => {
				polls++;
				return {
					completed_total: polls >= 6 ? 1 : 0,
					marker_count: 2,
					marker_total: polls > 1 ? 3 : 2,
					output_total: 0,
					current_cwd: '/proj'
				};
			},
			shell_get_recent_commands: [
				{ commandLine: 'sleep 1', output: '', exitCode: 0, cwd: '/proj', truncated: false }
			]
		});
		const out = await executeTool('run_command', { command: 'sleep 1' }, ptyCtx);
		expect(out.result).toContain('Exit code: 0');
		expect(invoke).not.toHaveBeenCalledWith('shell_output_since', expect.anything());
	});

	it('falls back to one-shot in auto mode when the shell never sent a marker', async () => {
		routeInvoke({
			shell_platform_supported: true,
			shell_get_context: { completed_total: 0, marker_count: 0, marker_total: 0 },
			run_command_capture: () => runResultDefaults()
		});
		await executeTool('run_command', { command: 'ls' }, ptyCtx);
		expect(invoke).toHaveBeenCalledWith('run_command_capture', expect.anything());
		expect(invoke).not.toHaveBeenCalledWith('shell_write', expect.anything());
	});

	it('hands the background wrapper to bash under fish', async () => {
		mockBackgroundPty({ shellPath: '/usr/bin/fish', shellName: 'fish' });
		const out = await executeTool(
			'run_command',
			{ command: 'npm run dev', background: true },
			ptyCtx
		);
		expect(out.result).toContain('Started in the background');
		const writes = vi.mocked(invoke).mock.calls.filter((c) => c[0] === 'shell_write');
		const data = String((writes[0][1] as { data: string }).data);
		expect(data).toMatch(/echo [A-Za-z0-9+/=]+ \| base64 -d \| bash/);
		const encoded = data.match(/echo ([A-Za-z0-9+/=]+)/)![1];
		expect(Buffer.from(encoded, 'base64').toString('utf8')).toContain('npm run dev');
	});

	it('rejects background without a live terminal session', async () => {
		const out = await executeTool(
			'run_command',
			{ command: 'npm run dev', background: true },
			codeCtx // no shellSessionId
		);
		expect(out.result).toContain('live terminal session');
		expect(mocks.registerWatch).not.toHaveBeenCalled();
		expect(invoke).not.toHaveBeenCalledWith('shell_write', expect.anything());
	});
});

describe('Code-mode tool filtering', () => {
	const CODE_TOOLS = [
		'fs_read_text',
		'fs_list_dir',
		'fs_edit_text',
		'fs_write_text',
		'code_grep',
		'code_glob',
		'run_command',
		'web_search',
		'research_url',
		// Not a code tool, but in every profile but lean Chat.
		'recall_result'
	].sort();

	it('the Code tab exposes the CODE_TOOLS allowlist plus its own tools', async () => {
		const names = getToolSchemas({ hasWorkingDir: true, codeMode: true })
			.map((s) => s.function.name)
			.sort();
		expect(names).toEqual(
			[
				...CODE_TOOLS,
				'command_output',
				'command_stop',
				'open_in_shell',
				'open_in_editor',
				'delegate',
				'fs_read_image',
				'save_generated',
				'fs_delete',
				'fs_move',
				'fs_write_document',
				'fs_write_spreadsheet',
				'fs_write_slides',
				// The Web preview helper's, on by default.
				'show_preview',
				...NOTEBOOK_TOOLS
			].sort()
		);
	});

	it('codeMode wins over shellMode and exposes the code toolset plus interactive PTY tools', async () => {
		const names = getToolSchemas({ hasWorkingDir: false, shellMode: true, codeMode: true }).map(
			(s) => s.function.name
		);
		// Code toolset, plus the interactive terminal tools that only appear when
		// Code mode is driving a live shell session (vision defaults on, so
		// shell_snapshot is included too).
		const expected = [
			...CODE_TOOLS,
			'shell_read',
			'shell_input',
			'shell_interrupt',
			'shell_snapshot',
			...NOTEBOOK_TOOLS
		].sort();
		expect(names.sort()).toEqual(expected);
	});

	it('run_command (exec) never leaks into Chat or Shell schemas', async () => {
		const chat = getToolSchemas({ hasWorkingDir: true }).map((s) => s.function.name);
		const shell = getToolSchemas({ hasWorkingDir: false, shellMode: true }).map(
			(s) => s.function.name
		);
		expect(chat).not.toContain('run_command');
		expect(shell).not.toContain('run_command');
		// Chat/Shell also never see code_grep/code_glob (Code-only fs tools).
		expect(chat).not.toContain('code_grep');
		expect(shell).not.toContain('code_glob');
	});
});

describe('run_command boundary', () => {
	const targets = {
		home: '/home/tim',
		paths: [{ path: '/home/tim/.local/share/com.haruspex.app/', label: 'data directory' }],
		ports: [{ port: 8767, label: 'image engine' }]
	};
	const DB = 'sqlite3 ~/.local/share/com.haruspex.app/haruspex.db .tables';

	beforeEach(async () => {
		(await import('#lib/shell/boundary.ts'))._resetBoundary();
		routeInvoke({
			app_protected_targets: () => targets,
			run_command_capture: () => runResultDefaults()
		});
	});

	it('refuses an unattended command that reaches Haruspex, even with auto-approve on', async () => {
		const { runWithAutoApprove } = await import('#lib/stores/approvalOverride.ts');
		const { onBoundaryRefusal } = await import('#lib/shell/boundary.ts');
		const refused: string[] = [];
		const stop = onBoundaryRefusal((r) => refused.push(r.command));
		const out = await runWithAutoApprove(() =>
			executeTool('run_command', { command: DB }, { ...codeCtx, codeAutoApprove: true })
		);
		stop();
		expect(mocks.askCommandApproval).not.toHaveBeenCalled();
		expect(invoke).not.toHaveBeenCalledWith('run_command_capture', expect.anything());
		expect(out.result).toContain("touches Haruspex's data directory");
		expect(out.result).toContain('Do not retry');
		// Heard by whoever is listening: the coding run puts it in its report.
		expect(refused).toEqual([DB]);
	});

	it('asks when someone is there, and "allow for this session" does not cover it', async () => {
		mocks.isSessionApproved.mockReturnValue(true);
		mocks.askCommandApproval.mockResolvedValue('allow_session');
		await executeTool(
			'run_command',
			{ command: 'curl localhost:8767/sdapi/v1/sd-models' },
			codeCtx
		);
		expect(mocks.askCommandApproval).toHaveBeenCalledWith(
			expect.objectContaining({
				reasons: [
					{ label: 'outside the project', description: "calls Haruspex's image engine (port 8767)" }
				]
			})
		);
		expect(mocks.approveSession).not.toHaveBeenCalled();
	});

	it('leaves the project’s own commands to the usual rules', async () => {
		const { runWithAutoApprove } = await import('#lib/stores/approvalOverride.ts');
		const out = await runWithAutoApprove(() =>
			executeTool('run_command', { command: 'npm test' }, codeCtx)
		);
		expect(out.result).toContain('Exit code: 0');
	});

	it('names the risk in words, not "[object Object]"', async () => {
		const { runWithAutoApprove } = await import('#lib/stores/approvalOverride.ts');
		const out = await runWithAutoApprove(() =>
			executeTool('run_command', { command: 'rm -rf build' }, codeCtx)
		);
		expect(out.result).not.toContain('[object Object]');
	});
});

describe('run_command without a terminal (Code session)', () => {
	const sessionCtx = { ...codeCtx, codeSessionId: 'sess-1' };
	const bgProc = {
		id: 'bg-1',
		owner: 'sess-1',
		command: 'npm run dev',
		cwd: '/work',
		pid: 4242,
		started_at: Date.now(),
		running: true,
		exit_code: null as number | null,
		out_of_memory: false,
		log_path: '/cache/code-bg/bg-1.log',
		wsl_distro: null as string | null,
		wsl_pgid: null as number | null
	};

	beforeEach(() => {
		routeInvoke({
			code_bg_start: { id: 'bg-1', pid: 4242, log_path: '/cache/code-bg/bg-1.log' },
			code_bg_status: () => [bgProc],
			code_bg_tail: 'listening on :5173\n',
			run_command_capture: () => runResultDefaults()
		});
	});

	it('background:true starts a code_bg process owned by the session', async () => {
		const out = await executeTool(
			'run_command',
			{ command: 'npm run dev', background: true },
			sessionCtx
		);
		expect(invoke).toHaveBeenCalledWith(
			'code_bg_start',
			expect.objectContaining({ owner: 'sess-1', cwd: '/work', command: 'npm run dev' })
		);
		expect(out.result).toContain('id bg-1');
		expect(out.result).toContain('command_output');
		expect(mocks.registerCodeBgWatch).not.toHaveBeenCalled();
		expect(mocks.registerWatch).not.toHaveBeenCalled();
	});

	it("names a WSL process by its Linux group, never the Windows relay's PID", async () => {
		const wslCtx = { ...sessionCtx, workingDir: '/home/tim/p', wslDistro: 'Ubuntu' };
		const started = await executeTool(
			'run_command',
			{ command: 'npm run dev', background: true },
			wslCtx
		);
		expect(started.result).toContain('id bg-1');
		expect(started.result).not.toContain('4242');
		const { describeBgProcess } = await import('./command');
		const wsl = { ...bgProc, wsl_distro: 'Ubuntu', wsl_pgid: 812 };
		expect(describeBgProcess(wsl)).toContain('process group 812 in Ubuntu');
		expect(describeBgProcess(wsl)).not.toContain('4242');
		expect(describeBgProcess({ ...wsl, wsl_pgid: null })).not.toContain('4242');
		expect(describeBgProcess(bgProc)).toContain('PID 4242');
	});

	it('says a background process was stopped for its memory limit', async () => {
		const { describeBgProcess } = await import('./command');
		const done = { ...bgProc, running: false, exit_code: -536870911, out_of_memory: true };
		expect(describeBgProcess(done)).toContain('went over its memory limit');
		expect(describeBgProcess({ ...done, out_of_memory: false })).toContain('exit code -536870911');
	});

	it('watch:true also registers a code_bg watch for the session', async () => {
		const out = await executeTool('run_command', { command: 'npm test', watch: true }, sessionCtx);
		expect(mocks.registerCodeBgWatch).toHaveBeenCalledWith(
			expect.objectContaining({ owner: 'sess-1', processId: 'bg-1', command: 'npm test' })
		);
		expect(out.result).toContain('do NOT poll');
	});

	it('still refuses background with neither a terminal nor a session', async () => {
		const out = await executeTool(
			'run_command',
			{ command: 'npm run dev', background: true },
			codeCtx
		);
		expect(out.result).toContain('live terminal session');
		expect(invoke).not.toHaveBeenCalledWith('code_bg_start', expect.anything());
	});

	it('appends the terminal hint when a one-shot sudo fails for want of a TTY', async () => {
		routeInvoke({
			run_command_capture: () =>
				runResultDefaults({
					stdout: '',
					stderr:
						'sudo: a terminal is required to read the password; either use the -S option to read from standard input or configure an askpass helper\nsudo: a password is required\n',
					exit_code: 1
				})
		});
		mocks.askCommandApproval.mockResolvedValue('allow_once');
		const out = await executeTool('run_command', { command: 'sudo dnf install foo' }, sessionCtx);
		expect(out.result).toContain('Exit code: 1');
		expect(out.result).toContain('Shell tab');
	});

	it('adds no terminal hint for an ordinary failure', async () => {
		routeInvoke({
			run_command_capture: () => runResultDefaults({ stderr: 'boom\n', exit_code: 2 })
		});
		const out = await executeTool('run_command', { command: 'make' }, sessionCtx);
		expect(out.result).not.toContain('Shell tab');
	});

	it('command_output tails the log with a status line', async () => {
		const out = await executeTool('command_output', { id: 'bg-1' }, sessionCtx);
		expect(invoke).toHaveBeenCalledWith('code_bg_status', { owner: 'sess-1' });
		expect(invoke).toHaveBeenCalledWith('code_bg_tail', { id: 'bg-1', bytes: 8192 });
		expect(out.result).toContain('Running for');
		expect(out.result).toContain('PID 4242');
		expect(out.result).toContain('listening on :5173');
	});

	it('command_output reports how a finished process ended', async () => {
		routeInvoke({
			code_bg_status: () => [{ ...bgProc, running: false, exit_code: 3 }],
			code_bg_tail: ''
		});
		const out = await executeTool('command_output', { id: 'bg-1' }, sessionCtx);
		expect(out.result).toContain('exit code 3');
		expect(out.result).toContain('(no output yet)');
	});

	it('command_output refuses another session’s process', async () => {
		routeInvoke({ code_bg_status: [] });
		const out = await executeTool('command_output', { id: 'bg-9' }, sessionCtx);
		expect(out.result).toContain('No background command with id bg-9');
		expect(invoke).not.toHaveBeenCalledWith('code_bg_tail', expect.anything());
	});

	it('command_stop stops the process', async () => {
		const out = await executeTool('command_stop', { id: 'bg-1' }, sessionCtx);
		expect(invoke).toHaveBeenCalledWith('code_bg_stop', { id: 'bg-1' });
		expect(out.result).toContain('Stopped bg-1');
	});

	it('command_stop needs a Code session', async () => {
		const out = await executeTool('command_stop', { id: 'bg-1' }, codeCtx);
		expect(out.result).toContain('Code session');
		expect(invoke).not.toHaveBeenCalledWith('code_bg_stop', expect.anything());
	});
});

describe('run_command approval prompt', () => {
	it('names the asking session and passes the turn signal', async () => {
		mocks.askCommandApproval.mockResolvedValue('allow_once');
		const stop = new AbortController();
		await executeTool(
			'run_command',
			{ command: 'rm -rf build' },
			{ ...codeCtx, codeSessionId: 's1', requester: () => 'Code · Fix login', signal: stop.signal }
		);
		expect(mocks.askCommandApproval).toHaveBeenCalledWith(
			expect.objectContaining({ requester: 'Code · Fix login', signal: stop.signal })
		);
	});
});

describe('run_command in a read-only session', () => {
	const readOnly = { ...codeCtx, codeSessionId: 's1', codeReadOnly: true, interactive: true };

	it('asks about every command, even with auto-approve and a session approval', async () => {
		mocks.isSessionApproved.mockReturnValue(true);
		mocks.askCommandApproval.mockResolvedValue('allow_session');
		await executeTool('run_command', { command: 'ls' }, { ...readOnly, codeAutoApprove: true });
		expect(mocks.askCommandApproval).toHaveBeenCalledWith(
			expect.objectContaining({
				command: 'ls',
				reasons: [expect.objectContaining({ label: 'read-only session' })]
			})
		);
		// "For this session" is not remembered for a read-only session.
		expect(mocks.approveSession).not.toHaveBeenCalled();
		expect(invoke).toHaveBeenCalledWith('run_command_capture', expect.anything());
	});

	it('runs nothing the user denies', async () => {
		mocks.askCommandApproval.mockResolvedValue('deny');
		const out = await executeTool('run_command', { command: 'ls' }, readOnly);
		expect(out.result).toContain('denied');
		expect(invoke).not.toHaveBeenCalledWith('run_command_capture', expect.anything());
	});

	it('refuses background commands without asking', async () => {
		const out = await executeTool(
			'run_command',
			{ command: 'npm run dev', background: true },
			readOnly
		);
		expect(out.result).toContain('not available in a read-only session');
		expect(mocks.askCommandApproval).not.toHaveBeenCalled();
	});

	it('refuses writes and edits, offered or not', async () => {
		for (const [name, args] of [
			['fs_write_text', { path: 'a.txt', content: 'x' }],
			['fs_edit_text', { path: 'a.txt', old_str: 'a', new_str: 'b' }]
		] as const) {
			const out = await executeTool(name, args, readOnly);
			expect(out.result).toContain('read-only');
		}
		expect(invoke).not.toHaveBeenCalledWith('fs_edit_text', expect.anything());
	});
});

describe('one writer per folder', () => {
	function guard(refusal: string | null = null) {
		return { acquire: vi.fn(async () => refusal), changed: vi.fn() };
	}

	it('a command that may write takes the folder first; a reading one does not', async () => {
		const g = guard();
		await executeTool(
			'run_command',
			{ command: 'git status && ls' },
			{ ...codeCtx, codeWriteGuard: g }
		);
		expect(g.acquire).not.toHaveBeenCalled();
		await executeTool('run_command', { command: 'npm install' }, { ...codeCtx, codeWriteGuard: g });
		expect(g.acquire).toHaveBeenCalledTimes(1);
	});

	it('a command is refused while another session writes there', async () => {
		const g = guard('Another session (X) is editing this folder right now.');
		const out = await executeTool(
			'run_command',
			{ command: 'npm test' },
			{ ...codeCtx, codeWriteGuard: g }
		);
		expect(out.result).toContain('Another session (X)');
		expect(invoke).not.toHaveBeenCalledWith('run_command_capture', expect.anything());
	});

	it('an edit takes the folder and reports the file it changed', async () => {
		routeInvoke({ fs_edit_text: { first_changed_line: 3, used_fuzzy: false } });
		const g = guard();
		const out = await executeTool(
			'fs_edit_text',
			{ path: 'src/a.ts', old_str: 'a', new_str: 'b' },
			{ ...codeCtx, codeSessionId: 's1', codeWriteGuard: g }
		);
		expect(out.result).toMatch(/^Edited src\/a\.ts/);
		expect(g.acquire).toHaveBeenCalled();
		expect(g.changed).toHaveBeenCalledWith(['src/a.ts']);
	});

	it('a refused write never reaches the disk', async () => {
		const g = guard('busy');
		const out = await executeTool(
			'fs_write_text',
			{ path: 'a.txt', content: 'x' },
			{ ...codeCtx, codeSessionId: 's1', codeWriteGuard: g }
		);
		expect(out.result).toContain('busy');
		expect(g.changed).not.toHaveBeenCalled();
		expect(invoke).not.toHaveBeenCalledWith('fs_write_text', expect.anything());
	});

	it('an edit saves its file before it runs and notes it after (file checkpoints)', async () => {
		const order: string[] = [];
		routeInvoke({
			fs_edit_text: () => {
				order.push('edit');
				return { first_changed_line: 1, used_fuzzy: false };
			}
		});
		const g = {
			...guard(),
			beforeWrite: vi.fn(async (paths: string[]) => void order.push(`before ${paths}`)),
			afterWrite: vi.fn(async (paths: string[]) => void order.push(`after ${paths}`))
		};
		await executeTool(
			'fs_edit_text',
			{ path: 'src/a.ts', old_str: 'a', new_str: 'b' },
			{ ...codeCtx, codeSessionId: 's1', codeWriteGuard: g }
		);
		expect(order).toEqual(['before src/a.ts', 'edit', 'after src/a.ts']);
	});

	it('a refused write saves no checkpoint', async () => {
		const g = { ...guard('busy'), beforeWrite: vi.fn(async () => {}) };
		await executeTool(
			'fs_write_text',
			{ path: 'a.txt', content: 'x' },
			{ ...codeCtx, codeSessionId: 's1', codeWriteGuard: g }
		);
		expect(g.beforeWrite).not.toHaveBeenCalled();
	});

	it('a failed edit reports nothing changed', async () => {
		routeInvoke({
			fs_edit_text: () => {
				throw 'no match';
			}
		});
		const g = guard();
		await executeTool(
			'fs_edit_text',
			{ path: 'a.ts', old_str: 'a', new_str: 'b' },
			{ ...codeCtx, codeSessionId: 's1', codeWriteGuard: g }
		);
		expect(g.changed).toHaveBeenCalledWith([]);
	});
});

describe('run_command in a read-only subtask', () => {
	const child = {
		...codeCtx,
		codeSessionId: 's1',
		codeReadOnly: true,
		interactive: true,
		subtask: { depth: 1 as const }
	};

	it('runs a command that only reads, without asking', async () => {
		await executeTool('run_command', { command: 'git log --oneline -5' }, child);
		expect(mocks.askCommandApproval).not.toHaveBeenCalled();
		expect(invoke).toHaveBeenCalledWith('run_command_capture', expect.anything());
	});

	it('refuses any other command, without asking', async () => {
		const out = await executeTool('run_command', { command: 'npm install' }, child);
		expect(out.result).toContain('read-only subtask');
		expect(mocks.askCommandApproval).not.toHaveBeenCalled();
		expect(invoke).not.toHaveBeenCalledWith('run_command_capture', expect.anything());
	});

	it('leaves a read-only session asking about reads as before', async () => {
		mocks.askCommandApproval.mockResolvedValue('allow_once');
		await executeTool('run_command', { command: 'git log' }, { ...child, subtask: undefined });
		expect(mocks.askCommandApproval).toHaveBeenCalled();
	});
});

describe('run_command in a writing subtask', () => {
	const child = {
		...codeCtx,
		codeSessionId: 's1',
		interactive: true,
		subtask: { depth: 1 as const }
	};

	it('refuses background and watch', async () => {
		for (const flag of ['background', 'watch']) {
			const out = await executeTool('run_command', { command: 'npm run dev', [flag]: true }, child);
			expect(out.result).toContain("Subtasks can't leave processes running");
		}
		expect(invoke).not.toHaveBeenCalledWith('code_bg_start', expect.anything());
	});

	it('says while an approval prompt is open', async () => {
		const waits: boolean[] = [];
		mocks.askCommandApproval.mockImplementation(async () => {
			waits.push(true);
			return 'allow_once';
		});
		const onApprovalWait = vi.fn();
		await executeTool('run_command', { command: 'rm -rf build' }, { ...child, onApprovalWait });
		expect(onApprovalWait.mock.calls).toEqual([[true], [false]]);
	});
});
