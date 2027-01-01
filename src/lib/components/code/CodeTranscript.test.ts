import { describe, expect, it, vi } from 'vitest';
import { fireEvent, render, screen } from '@testing-library/svelte';
import type { ChatMessage } from '#lib/api.ts';
import { buildWriteDiff } from '#lib/code/diff.ts';

const openWindows = vi.hoisted(() => vi.fn().mockResolvedValue([]));
vi.mock('#lib/editor/windows.ts', () => ({
	openInEditorWindows: openWindows,
	describeOpens: () => ''
}));
const forkFromMessage = vi.hoisted(() => vi.fn().mockResolvedValue(undefined));
vi.mock('#lib/code/windows.ts', () => ({ forkFromMessage }));

const openPreview = vi.hoisted(() => vi.fn().mockResolvedValue('http://127.0.0.1:1/t/a.html'));
vi.mock('#lib/preview/open.ts', () => ({ openPreview }));
const previewOn = vi.hoisted(() => ({ value: false }));
vi.mock('#lib/helpers/registry.ts', async (importOriginal) => {
	const real = await importOriginal<typeof import('#lib/helpers/registry.ts')>();
	return {
		...real,
		sessionHelpers: (stored: string[] | null | undefined) => [
			...real.sessionHelpers(stored).filter((h) => h.id !== 'preview'),
			...(previewOn.value ? [{ id: 'preview' } as never] : [])
		]
	};
});

import CodeTranscript from './CodeTranscript.svelte';
import type { CodeSession } from '#lib/stores/code.svelte.ts';
import { ALL_CAPABILITIES } from '#lib/code/sessionView.ts';
import { getPendingEdit } from '#lib/stores/fileEditor.svelte.ts';
import { getToasts } from '#lib/stores/toasts.svelte.ts';

/** The fields the transcript reads, on a plain object. */
function fakeSession(over: Partial<Record<string, unknown>> = {}): CodeSession {
	const session = {
		id: 's1',
		capabilities: ALL_CAPABILITIES,
		root: '/p/app',
		messages: [],
		messageSteps: {},
		messageStats: {},
		messageStops: {},
		status: 'idle',
		busy: false,
		ticket: null,
		steering: [],
		steeringSent: [],
		steeringDelivered: [],
		searchSteps: [],
		streamingContent: '',
		lastError: null,
		saveError: null,
		contextNotice: null,
		git: null,
		fileNotes: [],
		folderMissing: false,
		continueTurn: vi.fn(),
		refreshGit: vi.fn(async () => {}),
		removeSteering: (index: number) => {
			session.steering = session.steering.filter((_: unknown, k: number) => k !== index);
		},
		...over
	} as Record<string, unknown> & { steering: unknown[] };
	return session as unknown as CodeSession;
}

function thread(turns: number): ChatMessage[] {
	const out: ChatMessage[] = [];
	for (let t = 1; t <= turns; t++) {
		out.push({ role: 'user', content: `question ${t}` });
		out.push({ role: 'assistant', content: `answer ${t}` });
	}
	return out;
}

describe('CodeTranscript steering', () => {
	it('shows delivered and queued steering, and drops a queued one on ×', async () => {
		const session = fakeSession({
			status: 'running',
			busy: true,
			steeringDelivered: [{ steer: { text: 'use the other API' }, at: 0 }],
			steering: [{ text: 'and add a test', images: ['data:image/png;base64,x'] }]
		});
		render(CodeTranscript, { session });
		expect(screen.getByText('use the other API').closest('.steer')!.textContent).toContain(
			'Delivered'
		);
		const queued = screen.getByText('and add a test').closest('.steer')!;
		expect(queued.textContent).toContain('Queued');
		expect(queued.querySelector('img')!.getAttribute('src')).toBe('data:image/png;base64,x');
		await fireEvent.click(screen.getByRole('button', { name: 'Remove queued message' }));
		expect(session.steering).toEqual([]);
	});

	it('shows steering core holds as queued, with nothing to take it back', () => {
		render(CodeTranscript, {
			session: fakeSession({
				status: 'running',
				busy: true,
				steeringSent: [{ text: 'try the sprite sheet' }]
			})
		});
		expect(screen.getByText('try the sprite sheet').closest('.steer')!.textContent).toContain(
			'Queued'
		);
		expect(screen.queryByRole('button', { name: 'Remove queued message' })).toBeNull();
	});

	it('keeps delivered steering where it went in, above later steps', () => {
		const step = (id: string, query: string) => ({
			id,
			toolName: 'fs_read_text',
			query,
			status: 'done'
		});
		render(CodeTranscript, {
			session: fakeSession({
				status: 'running',
				busy: true,
				searchSteps: [step('a', 'before.ts'), step('b', 'after.ts')],
				steeringDelivered: [{ steer: { text: 'use the other API' }, at: 1 }]
			})
		});
		const thread = screen.getByTestId('code-transcript');
		const text = thread.textContent!;
		expect(text.indexOf('before.ts')).toBeLessThan(text.indexOf('use the other API'));
		expect(text.indexOf('use the other API')).toBeLessThan(text.indexOf('after.ts'));
	});

	it('says when the turn is queued behind another', () => {
		render(CodeTranscript, { session: fakeSession({ status: 'queued', busy: true }) });
		screen.getByText('Waiting for another turn to finish…');
	});
});

describe('CodeTranscript render window', () => {
	it('renders the last 20 turns of a long session, and earlier ones on request', async () => {
		render(CodeTranscript, { session: fakeSession({ messages: thread(25) }) });
		expect(screen.queryByText('question 5')).toBeNull();
		screen.getByText('question 6');
		screen.getByText('answer 25');
		await fireEvent.click(screen.getByRole('button', { name: 'Show earlier (5 more turns)' }));
		screen.getByText('question 1');
		expect(screen.queryByRole('button', { name: /Show earlier/ })).toBeNull();
	});

	it('shows a short session whole', () => {
		render(CodeTranscript, { session: fakeSession({ messages: thread(3) }) });
		screen.getByText('question 1');
		expect(screen.queryByRole('button', { name: /Show earlier/ })).toBeNull();
	});
});

describe('CodeTranscript tool cards', () => {
	it('shows an edit as a diff card and a command as a command card', () => {
		const messages: ChatMessage[] = [
			{ role: 'user', content: 'fix it' },
			{ role: 'assistant', content: 'Fixed.' }
		];
		const messageSteps = {
			1: [
				{
					id: 'e1',
					toolName: 'fs_edit_text',
					query: 'a.ts',
					status: 'done',
					args: { path: 'a.ts', old_str: 'let x = 1;', new_str: 'let x = 2;' },
					result: 'Edited a.ts (line 7)'
				},
				{
					id: 'c1',
					toolName: 'run_command',
					query: 'npm test',
					status: 'done',
					args: { command: 'npm test' },
					result: 'Exit code: 0 (10ms)\npassed'
				}
			]
		};
		render(CodeTranscript, { session: fakeSession({ messages, messageSteps }) });
		const diff = screen.getByTestId('diff-card');
		expect(diff.textContent).toContain('let x = 2;');
		expect(diff.textContent).toContain('+1');
		expect(screen.getByTestId('command-card').textContent).toContain('passed');
	});

	it('shows the diff a core edit carries, whose result names no line', () => {
		const messages: ChatMessage[] = [
			{ role: 'user', content: 'fix it' },
			{ role: 'assistant', content: 'Fixed.' }
		];
		const messageSteps = {
			1: [
				{
					id: 'e1',
					toolName: 'fs_edit_text',
					query: 'README.md',
					status: 'done',
					args: { path: 'README.md', old_str: '# Helo', new_str: '# Hello' },
					result: 'Edited README.md',
					fileDiff: buildWriteDiff('README.md', '# Helo\n', '# Hello\n')
				}
			]
		};
		render(CodeTranscript, { session: fakeSession({ messages, messageSteps }) });
		const diff = screen.getByTestId('diff-card');
		expect(diff.textContent).toContain('README.md');
		expect(diff.textContent).toContain('# Hello');
	});
});

describe('CodeTranscript live tool round', () => {
	it('shows the round being written and the calls it is writing', () => {
		const session = fakeSession({
			status: 'running',
			busy: true,
			roundText: '<think>Read the file first.',
			pendingToolCalls: [
				{
					index: 0,
					id: 'w',
					name: 'fs_write_text',
					argsSoFar: `{"path":"src/foo.ts","content":"${'x'.repeat(4300)}`
				},
				{ index: 1, id: 'r', name: 'run_command', argsSoFar: '{"command":"npm test' }
			]
		});
		render(CodeTranscript, { session });
		screen.getByText('Read the file first.');
		const rows = screen
			.getAllByTestId('pending-call')
			.map((r) => r.textContent?.replace(/\s+/g, ' ').trim());
		expect(rows[0]).toContain('Writing src/foo.ts… 4.2 KB');
		expect(rows[1]).toContain('Preparing command…');
		screen.getByText('npm test');
	});

	it('shows the reasoning behind a step above it', () => {
		const session = fakeSession({
			status: 'running',
			busy: true,
			searchSteps: [
				{
					id: 'a',
					toolName: 'code_grep',
					query: 'foo',
					status: 'running',
					reasoning: 'Find where foo is defined.'
				}
			]
		});
		render(CodeTranscript, { session });
		screen.getByText('Find where foo is defined.');
	});

	it('shows what the model said with its calls once, as markdown, above the steps', () => {
		const said = 'The **import** is wrong. Fixing it.';
		const messages: ChatMessage[] = [
			{ role: 'user', content: 'fix it' },
			{
				role: 'assistant',
				content: said,
				tool_calls: [
					{ id: 'g', type: 'function', function: { name: 'code_grep', arguments: '{}' } }
				]
			},
			{ role: 'tool', tool_call_id: 'g', content: 'a.ts:1' },
			{ role: 'assistant', content: 'Fixed.' }
		];
		const messageSteps = {
			3: [
				{
					id: 'g',
					toolName: 'code_grep',
					query: 'import',
					status: 'done' as const,
					result: 'a.ts:1',
					lead: said
				}
			]
		};
		const { container } = render(CodeTranscript, {
			session: fakeSession({ messages, messageSteps })
		});
		const bold = screen.getAllByText('import').filter((el) => el.tagName === 'STRONG');
		expect(bold).toHaveLength(1);
		expect(container.textContent?.split('Fixing it.').length).toBe(2);
		// Above the step, and the answer after both.
		const text = container.textContent ?? '';
		expect(text.indexOf('Fixing it.')).toBeLessThan(text.indexOf('Fixed.'));
	});
	it('draws that text as a light remark: no header or copy button, links kept', () => {
		const said = 'Looking at `src/a.ts:3` and [the docs](https://example.com/x).';
		const messages: ChatMessage[] = [
			{ role: 'user', content: 'fix it' },
			{ role: 'assistant', content: 'Fixed.' }
		];
		const messageSteps = {
			1: [
				{
					id: 'g',
					toolName: 'code_grep',
					query: 'x',
					status: 'done' as const,
					result: 'a.ts:1',
					lead: said
				}
			]
		};
		render(CodeTranscript, { session: fakeSession({ messages, messageSteps }) });
		const lead = screen.getByTestId('step-lead');
		expect(lead.closest('.message')).toBeNull();
		expect(lead.querySelector('.message-label')).toBeNull();
		// One HARUSPEX header and one copy button: the answer's.
		expect(screen.getAllByText('Haruspex')).toHaveLength(1);
		expect(screen.getAllByTitle('Copy to clipboard')).toHaveLength(1);
		expect(lead.querySelector('a')?.getAttribute('href')).toBe('https://example.com/x');
		expect(lead.querySelector('button[data-action="code-path"]')?.getAttribute('data-path')).toBe(
			'src/a.ts'
		);
	});
});

describe('slash command notes', () => {
	it('stay where they were added, above what was sent after them', () => {
		const messages: ChatMessage[] = [
			{ role: 'user', content: 'first ask' },
			{ role: 'assistant', content: 'first answer' },
			{ role: 'user', content: 'later ask' },
			{ role: 'assistant', content: 'later answer' }
		];
		const session = fakeSession({ messages });
		render(CodeTranscript, { session, notes: [{ text: 'SKILLS LIST', at: 2 }] });
		const text = screen.getByTestId('code-transcript').textContent ?? '';
		expect(text.indexOf('first answer')).toBeLessThan(text.indexOf('SKILLS LIST'));
		expect(text.indexOf('SKILLS LIST')).toBeLessThan(text.indexOf('later ask'));
	});
});

describe('CodeTranscript and the shell', () => {
	it('shows the wait with Go to shell and Cancel', async () => {
		const goToShell = vi.fn();
		const cancelShellWait = vi.fn();
		render(CodeTranscript, {
			session: fakeSession({
				status: 'waiting-shell',
				busy: true,
				shellWait: { shellName: 'Shell 2', command: 'sudo x', focus: vi.fn(), cancel: vi.fn() },
				goToShell,
				cancelShellWait
			})
		});
		expect(screen.getByTestId('shell-wait').textContent).toContain(
			'Waiting for you in Shell 2 — press Enter there.'
		);
		await fireEvent.click(screen.getByRole('button', { name: 'Go to shell' }));
		await fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
		expect(goToShell).toHaveBeenCalledOnce();
		expect(cancelShellWait).toHaveBeenCalledOnce();
	});
});

describe('CodeTranscript previews', () => {
	const page = (over: Partial<Record<string, unknown>> = {}) =>
		fakeSession({
			messages: [
				{ role: 'user', content: 'make a page' },
				{ role: 'assistant', content: 'Wrote site/index.html.' }
			],
			...over
		});

	it('opens a page in the preview window while the session offers Web preview', async () => {
		previewOn.value = true;
		openPreview.mockClear();
		const { container } = render(CodeTranscript, { session: page() });
		const btn = container.querySelector<HTMLButtonElement>('button.code-preview')!;
		expect(btn.dataset.path).toBe('site/index.html');
		await fireEvent.click(btn);
		expect(openPreview).toHaveBeenCalledWith('s1', '/p/app', 'site/index.html');
		previewOn.value = false;
	});

	it('opens a page show_preview opened again, after its window is closed', async () => {
		previewOn.value = true;
		openPreview.mockClear();
		const step = (id: string, result: string) => ({
			id,
			toolName: 'show_preview',
			query: 'site/a.html',
			status: 'done',
			args: { path: 'site/a.html' },
			result
		});
		const messageSteps = {
			1: [
				step('p1', 'Opened site/a.html in the preview window on this computer.'),
				step('p2', '{"error":"Not found"}'),
				// A server's show_preview serves the page for the browser to open.
				step('p3', 'Serving site/a.html. The user opens it with the Preview button.')
			]
		};
		render(CodeTranscript, {
			session: page({
				messages: [
					{ role: 'user', content: 'go' },
					{ role: 'assistant', content: 'Done.' }
				],
				messageSteps
			})
		});
		const rows = screen.getAllByTestId('previewed');
		expect(rows).toHaveLength(2);
		await fireEvent.click(screen.getAllByRole('button', { name: 'Preview' })[1]);
		expect(openPreview).toHaveBeenCalledWith('s1', '/p/app', 'site/a.html');
		previewOn.value = false;
	});

	it('shows no Preview button with the helper off, for another computer or in WSL', () => {
		const cases: [boolean, Partial<Record<string, unknown>>][] = [
			[false, {}],
			[true, { capabilities: { ...ALL_CAPABILITIES, previewWindow: false } }],
			[true, { wslDistro: 'Ubuntu' }]
		];
		for (const [on, over] of cases) {
			previewOn.value = on;
			const { container, unmount } = render(CodeTranscript, { session: page(over) });
			expect(container.querySelector('button.code-preview')).toBeNull();
			unmount();
		}
		previewOn.value = false;
	});
});

describe('CodeTranscript paths', () => {
	it('opens a path in an answer in the editor; paths outside the folder are plain', async () => {
		openWindows.mockClear();
		const { container } = render(CodeTranscript, {
			session: fakeSession({
				messages: [
					{ role: 'user', content: 'where?' },
					{ role: 'assistant', content: 'In `src/app.ts:12`, not /etc/hosts.conf.' }
				]
			})
		});
		const links = container.querySelectorAll<HTMLButtonElement>('button.code-path');
		expect([...links].map((b) => b.dataset.path)).toEqual(['src/app.ts']);
		await fireEvent.click(links[0].querySelector('code')!);
		expect(openWindows).toHaveBeenCalledWith('/p/app', ['src/app.ts'], false, { 'src/app.ts': 12 });
	});

	it('links the file of a diff card and a read step', async () => {
		openWindows.mockClear();
		render(CodeTranscript, {
			session: fakeSession({
				messages: [
					{ role: 'user', content: 'go' },
					{ role: 'assistant', content: 'done' }
				],
				messageSteps: {
					1: [
						{
							id: 'r1',
							toolName: 'fs_read_text',
							query: 'src/a.ts',
							status: 'done',
							args: { path: 'src/a.ts' },
							result: 'x'
						},
						{
							id: 'e1',
							toolName: 'fs_edit_text',
							query: 'src/b.ts',
							status: 'done',
							args: { path: 'src/b.ts', old_str: 'a', new_str: 'b' },
							result: 'Edited src/b.ts at line 3'
						}
					]
				}
			})
		});
		await fireEvent.click(screen.getByRole('button', { name: 'src/a.ts' }));
		expect(openWindows).toHaveBeenLastCalledWith('/p/app', ['src/a.ts']);
		await fireEvent.click(screen.getByTitle('Open src/b.ts'));
		expect(openWindows).toHaveBeenLastCalledWith('/p/app', ['src/b.ts']);
	});

	it('links the model a check_3d step wrote, not the module it ran', async () => {
		openWindows.mockClear();
		render(CodeTranscript, {
			session: fakeSession({
				messages: [
					{ role: 'user', content: 'go' },
					{ role: 'assistant', content: 'done' }
				],
				messageSteps: {
					1: [
						{
							id: 'c1',
							toolName: 'check_3d',
							query: 'imp.glb',
							status: 'done',
							args: { path: 'imp.js', ground: true },
							result: 'Wrote imp.glb.'
						}
					]
				}
			})
		});
		await fireEvent.click(screen.getByTitle('Open imp.glb'));
		expect(openWindows).toHaveBeenLastCalledWith('/p/app', ['imp.glb']);
	});

	it('links the module where only text opens, and no model', async () => {
		const readFile = vi.fn(async (path: string) => {
			if (path.endsWith('.glb')) throw new Error('stream did not contain valid UTF-8');
			return { path, content: 'export default 1;', truncated: false };
		});
		const check = (path: string) => ({
			id: path,
			toolName: 'check_3d',
			query: path,
			status: 'done',
			args: { path },
			result: 'Checked.'
		});
		render(CodeTranscript, {
			session: fakeSession({
				readFile,
				messages: [
					{ role: 'user', content: 'go' },
					{ role: 'assistant', content: 'See `/p/app/imp.glb`.' }
				],
				messageSteps: { 1: [check('imp.js'), check('old.glb')] }
			})
		});
		expect(screen.queryByTitle('Open old.glb')).toBeNull();
		await fireEvent.click(screen.getByTitle('Open imp.js'));
		await vi.waitFor(() => expect(getPendingEdit()?.files).toEqual(['imp.js']));
		getPendingEdit()?.finish({ saved: [] });

		// A model named in the answer: a notice, not an empty page.
		vi.spyOn(console, 'warn').mockImplementationOnce(() => {});
		await fireEvent.click(screen.getByRole('button', { name: /imp\.glb/ }));
		await vi.waitFor(() =>
			expect(getToasts().map((t) => t.message)).toContain("imp.glb can't be shown here.")
		);
		expect(getPendingEdit()).toBeNull();
	});

	it('links grep hits inside the folder', async () => {
		openWindows.mockClear();
		const { container } = render(CodeTranscript, {
			session: fakeSession({
				messages: [
					{ role: 'user', content: 'go' },
					{ role: 'assistant', content: 'done' }
				],
				messageSteps: {
					1: [
						{
							id: 'g1',
							toolName: 'code_grep',
							query: 'parse',
							status: 'done',
							args: { pattern: 'parse' },
							result: 'src/c.ts:4: parse()\n../x/d.ts:1: parse()'
						}
					]
				}
			})
		});
		await fireEvent.click(container.querySelector('.step')!);
		const pre = container.querySelector('.detail-block pre')!;
		expect(pre.textContent).toBe('src/c.ts:4: parse()\n../x/d.ts:1: parse()');
		const links = pre.querySelectorAll('button.path-link');
		expect([...links].map((b) => b.textContent)).toEqual(['src/c.ts']);
		await fireEvent.click(links[0]);
		expect(openWindows).toHaveBeenLastCalledWith('/p/app', ['src/c.ts']);
	});
});

const repo = {
	repo_root: '/p/app',
	branch: 'main',
	head: 'abc1234',
	changed: 0,
	untracked: 0,
	linked_worktree: false,
	default_branch: 'main'
};

describe('CodeTranscript fork', () => {
	it('offers Fork from here on user and assistant messages, with the thread index', async () => {
		const messages: ChatMessage[] = [
			{ role: 'user', content: 'find x' },
			{
				role: 'assistant',
				content: '',
				tool_calls: [
					{ id: 'c1', type: 'function', function: { name: 'code_grep', arguments: '{}' } }
				]
			},
			{ role: 'tool', tool_call_id: 'c1', content: 'a.ts:1' },
			{ role: 'assistant', content: 'In a.ts.' }
		];
		const session = fakeSession({ messages, git: repo });
		render(CodeTranscript, { session });
		const buttons = screen.getAllByRole('button', { name: 'Fork from here' });
		// The tool call and its result have none.
		expect(buttons).toHaveLength(2);
		await fireEvent.click(buttons[0]);
		await fireEvent.click(await screen.findByRole('button', { name: /New worktree/ }));
		expect(forkFromMessage).toHaveBeenLastCalledWith(session, 0, 'worktree');
		await fireEvent.click(buttons[1]);
		await fireEvent.click(await screen.findByRole('button', { name: /Same folder, read-only/ }));
		expect(forkFromMessage).toHaveBeenLastCalledWith(session, 3, 'readOnly');
	});

	it('outside a git repository, forks read-only and says why', async () => {
		forkFromMessage.mockClear();
		const session = fakeSession({ messages: thread(1) });
		render(CodeTranscript, { session });
		await fireEvent.click(screen.getAllByRole('button', { name: 'Fork from here' })[0]);
		await screen.findByText(/isn't in a git repository/);
		expect(screen.queryByRole('button', { name: /New worktree/ })).toBeNull();
		await fireEvent.click(screen.getByRole('button', { name: 'Fork read-only' }));
		expect(forkFromMessage).toHaveBeenLastCalledWith(session, 0, 'readOnly');
	});

	it('cancelling the dialog forks nothing', async () => {
		forkFromMessage.mockClear();
		const session = fakeSession({ messages: thread(1), git: repo });
		render(CodeTranscript, { session });
		await fireEvent.click(screen.getAllByRole('button', { name: 'Fork from here' })[0]);
		await fireEvent.click(await screen.findByRole('button', { name: 'Cancel' }));
		expect(forkFromMessage).not.toHaveBeenCalled();
	});

	it('says to wait while a turn runs, and does nothing', async () => {
		forkFromMessage.mockClear();
		const session = fakeSession({ messages: thread(1), status: 'running', busy: true });
		render(CodeTranscript, { session });
		const [first] = screen.getAllByRole('button', { name: 'Fork from here' });
		expect(first.getAttribute('title')).toMatch(/Wait for the turn to finish/);
		expect(first.getAttribute('aria-disabled')).toBe('true');
		await fireEvent.click(first);
		expect(forkFromMessage).not.toHaveBeenCalled();
	});
});

describe('background command notices', () => {
	it('render as a notice, not as the user', () => {
		const messages: ChatMessage[] = [
			{
				role: 'user',
				content:
					'A background command you started with watch has finished.\n\n$ sleep 20; echo done\nexit code: 0\n--- output ---\ndone\n---'
			},
			{ role: 'assistant', content: 'It finished.' }
		];
		render(CodeTranscript, { session: fakeSession({ messages }) });
		screen.getByText('Background command finished: sleep 20; echo done');
		expect(screen.queryByText('YOU')).toBeNull();
	});
});

describe('CodeTranscript compaction', () => {
	it('marks where the summary ends and opens it', async () => {
		const session = fakeSession({
			messages: thread(3),
			compaction: { at: 4, summary: 'Asked two questions.', summarizedAt: 1 }
		});
		render(CodeTranscript, { session });
		const divider = screen.getByTestId('compaction');
		// Before the first message the agent still sees whole.
		expect(divider.nextElementSibling!.textContent).toContain('question 3');
		expect(divider.textContent).toContain('Earlier turns summarised');
		await fireEvent.click(screen.getByText('Earlier turns summarised'));
		expect(divider.textContent).toContain('Asked two questions.');
		// Everything before the cut is still shown.
		screen.getByText('question 1');
	});

	it('says when it is summarising', () => {
		render(CodeTranscript, {
			session: fakeSession({ status: 'running', busy: true, compacting: true })
		});
		screen.getByText('Summarising earlier turns…');
	});
});

describe('CodeTranscript subtask notifications', () => {
	it('shows a finished background subtask’s report as a folded notice', () => {
		const messages: ChatMessage[] = [
			{ role: 'user', content: 'review it in the background' },
			{ role: 'assistant', content: 'started' },
			{
				role: 'user',
				content:
					'A subtask you started in the background has finished.\n\nSubtask "review" (done): fine'
			},
			{ role: 'assistant', content: 'it is fine' }
		];
		render(CodeTranscript, { session: fakeSession({ messages }) });
		screen.getByText('Subtask finished');
	});

	it('stops a background subtask from its card once its turn is over', async () => {
		const stopSubtask = vi.fn();
		const messages: ChatMessage[] = [
			{ role: 'user', content: 'review it in the background' },
			{ role: 'assistant', content: 'started' }
		];
		const card = {
			id: 'd1',
			session: 's1#subtask-aaaaaaaaaaaa',
			label: 'review',
			task: 'Review it.',
			mode: 'read',
			status: 'running',
			steps: [],
			report: null,
			error: null,
			startedAt: 1_000,
			endedAt: null,
			background: true
		};
		const messageSteps = {
			1: [{ id: 'c1', toolName: 'delegate', query: 'review', status: 'done', subtask: card }]
		};
		render(CodeTranscript, { session: fakeSession({ messages, messageSteps, stopSubtask }) });
		await fireEvent.click(screen.getByTitle('Stop this subtask'));
		expect(stopSubtask).toHaveBeenCalledWith('d1');
	});

	it('shows a background task’s notice as a folded note', () => {
		const messages: ChatMessage[] = [
			{ role: 'user', content: 'render it' },
			{ role: 'assistant', content: 'started' },
			{ role: 'user', content: 'Video render finished: ep01/renders/ep01.mp4. 0:11.' },
			{ role: 'assistant', content: 'done' }
		];
		render(CodeTranscript, { session: fakeSession({ messages }) });
		expect(screen.getByTestId('task-notice').querySelector('summary')?.textContent?.trim()).toBe(
			'Video render finished'
		);
	});
});
