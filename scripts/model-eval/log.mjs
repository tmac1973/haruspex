/**
 * What the app's debug log says about one turn: its model calls, their prompt
 * sizes and the tools that ran.
 *
 * A turn runs in haruspex-core, which logs nothing to the window's debug log
 * itself. The window that waits on the turn (`awaitCoreTurn`,
 * `src/lib/stores/chat/coreTurnAwait.ts`) writes one line for each model call
 * core reports usage for, and one for each tool that starts:
 *
 *   [2026-12-21T10:00:00.000Z] [core] model call #1 {"session":"…","prompt_tokens":5321,"completion_tokens":88}
 *   [2026-12-21T10:00:01.000Z] [core] tool start: load_tools {"session":"…"}
 *
 * Change those lines and this together; `log.test.mjs` holds the two to each
 * other. The window's own `[api] … request #N →` lines are its own calls
 * (camera judging, memory), not the turn's, so they are not counted.
 */

const CALL = /\[core\] model call #\d+ (\{.*\})\s*$/;
const TOOL = /\[core\] tool start: (\S+)(?: (\{.*\}))?\s*$/;

/**
 * The `session` a line's data names, or null when it names none or isn't JSON.
 * @param {string | undefined} json
 * @returns {string | null}
 */
function sessionOf(json) {
	if (!json) return null;
	try {
		return JSON.parse(json).session ?? null;
	} catch {
		return null;
	}
}

/**
 * The turn's counters from `debug.tail` lines (`{ line }` objects). With
 * `session`, lines that name another session are skipped.
 * @param {{ line: string }[]} lines
 * @param {string} [session]
 * @returns {{ ran: string[], loads: number, requests: number, promptTokens: number[] }}
 */
export function readLog(lines, session) {
	const promptTokens = [];
	const ran = [];
	let requests = 0;
	/** @param {string | undefined} json */
	const mine = (json) => {
		const s = sessionOf(json);
		return !session || !s || s === session;
	};
	for (const { line } of lines) {
		const call = CALL.exec(line);
		if (call && mine(call[1])) {
			requests++;
			const tokens = /"prompt_tokens":(\d+)/.exec(call[1]);
			if (tokens) promptTokens.push(Number(tokens[1]));
			continue;
		}
		const tool = TOOL.exec(line);
		if (tool && mine(tool[2])) ran.push(tool[1]);
	}
	return {
		ran,
		loads: ran.filter((t) => t === 'load_tools').length,
		requests,
		promptTokens
	};
}
