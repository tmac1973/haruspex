/**
 * Running a notebook's Python card in core's Python sandbox (`notebook-<id>`).
 * Each run is a fresh process, so a card runs as one script (`cardScript`):
 * the notebook's tables set up as pandas DataFrames in `tables` (by card
 * title) with `table(name)` to fetch one, then the card's code, then a
 * DataFrame left in `result` printed as CSV after a marker, for saving as a
 * new table card. Code never changes a table. Core runs agents' cards the
 * same way (`tools/native/notebooks/python_card.rs`).
 */
import * as api from '#lib/notebooks/api.ts';
import type { NotebookCard } from '#lib/notebooks/api.ts';
import { columnsOf } from '#lib/notebooks/columns.ts';
import { runPython } from '#lib/sandbox/sandbox.ts';
import type { Artifact, ToolResult } from '#lib/sandbox/protocol.ts';
import { outputOf, type PythonOutput } from '#lib/notebooks/pythonOutput.ts';

export { outputOf, type PythonOutput };
import { getSettings } from '#lib/stores/settings.ts';
import { pythonRuntimeMissing } from '#lib/sandbox/availability.ts';
import { allRows } from '#lib/notebooks/tableRows.ts';

/** The most rows a `result` DataFrame saves for "Save as table card". */
export const RESULT_ROWS = 5000;
/** A picture bigger than this isn't kept with the card; nor anything past the total. */
const MAX_IMAGE_BYTES = 2 * 1024 * 1024;
const MAX_ARTIFACT_BYTES = 5 * 1024 * 1024;

export function sandboxIdFor(notebookId: string): string {
	return `notebook-${notebookId}`;
}

/** Why Python can't run here, or null when it can. */
export function pythonUnavailable(): string | null {
	if (!getSettings().sandboxEnabled)
		return 'Python is off in Settings → Chat → Enable Python sandbox.';
	if (pythonRuntimeMissing()) return 'The Python runtime is missing from this build.';
	return null;
}

/** Whether a table the output read has changed since. */
export function isStale(output: PythonOutput, cards: NotebookCard[]): boolean {
	return Object.entries(output.read_versions ?? {}).some(([id, v]) => {
		const c = cards.find((x) => x.id === id);
		return !c || c.version !== v;
	});
}

interface TableSpec {
	name: string;
	columns: { id: string; name: string; type: string }[];
	rows: Record<string, unknown>[];
}

/** Column names made unique (`Price`, `Price (2)`): pandas gives two of one name as a table. */
function uniqueNames(names: string[]): string[] {
	const taken = new Set(names);
	const used = new Set<string>();
	return names.map((name) => {
		let unique = name;
		for (let n = 2; used.has(unique) || (unique !== name && taken.has(unique)); n++)
			unique = `${name} (${n})`;
		used.add(unique);
		return unique;
	});
}

/** The notebook's tables, every row, named uniquely by card title. */
export async function tableSpecs(cards: NotebookCard[]): Promise<TableSpec[]> {
	const seen = new Map<string, number>();
	const specs: TableSpec[] = [];
	for (const c of cards.filter((x) => x.kind === 'table' && x.deleted_at === null)) {
		const base = c.title.trim() || 'Table';
		const n = (seen.get(base) ?? 0) + 1;
		seen.set(base, n);
		const rows = await allRows(c, api.getRows);
		const columns = columnsOf(api.parseMeta(c.meta));
		const names = uniqueNames(columns.map((col) => col.name));
		specs.push({
			name: n === 1 ? base : `${base} (${n})`,
			columns: columns.map(({ id, type }, i) => ({ id, name: names[i], type })),
			rows: rows.map((r) => api.parseMeta<Record<string, unknown>>(r.cells))
		});
	}
	return specs;
}

/**
 * The code that sets up `tables` and `table()`. The data goes in as a JSON
 * string literal (JSON's string escapes are Python's too).
 */
export function prelude(specs: TableSpec[]): string {
	const literal = JSON.stringify(JSON.stringify(specs));
	return `import json as _nb_json
import pandas as pd

def _nb_frames(spec):
    out = {}
    for t in spec:
        names = [c["name"] for c in t["columns"]]
        df = pd.DataFrame([[r.get(c["id"]) for c in t["columns"]] for r in t["rows"]], columns=names)
        for c in t["columns"]:
            col = c["name"]
            if c["type"] in ("number", "currency"):
                df[col] = pd.to_numeric(df[col], errors="coerce")
            elif c["type"] == "date":
                df[col] = pd.to_datetime(df[col], errors="coerce")
            elif c["type"] == "checkbox":
                df[col] = df[col].fillna(False).astype(bool)
        out[t["name"]] = df
    return out

tables = _nb_frames(_nb_json.loads(${literal}))

def table(name):
    """A notebook table as a DataFrame, by its card title."""
    if name in tables:
        return tables[name].copy()
    raise KeyError(f"No table {name!r}. Tables: {', '.join(tables) or 'none'}")
`;
}

/** The line a run prints before `result` as CSV; what comes after it is the CSV. */
export const RESULT_MARK = '\n<<haruspex-result-csv>>\n';

/**
 * One run of a card: the tables, the card's code (as `<card>`, so a
 * traceback names its own lines), then `result` as CSV after
 * [`RESULT_MARK`] when it is a DataFrame.
 */
export function cardScript(specs: TableSpec[], code: string): string {
	return `${prelude(specs)}
_nb_code = ${JSON.stringify(code)}
exec(compile(_nb_code, "<card>", "exec"), globals())
_nb_r = globals().get("result")
if isinstance(_nb_r, pd.DataFrame):
    print(${JSON.stringify(RESULT_MARK)}, end="")
    print(_nb_r.head(${RESULT_ROWS}).to_csv(index=False), end="")
`;
}

/** A run's own output, and `result`'s CSV when the script printed one. */
export function splitResult(stdout: string): { stdout: string; csv?: string } {
	const at = stdout.lastIndexOf(RESULT_MARK);
	if (at < 0) return { stdout };
	const csv = stdout.slice(at + RESULT_MARK.length);
	return { stdout: stdout.slice(0, at), csv: csv.trim() ? csv : undefined };
}

/** Keep the artifacts a card can hold: pictures under 2 MB, 5 MB in all. */
export function keepArtifacts(list: Artifact[]): { kept: Artifact[]; notes: string[] } {
	const kept: Artifact[] = [];
	const notes: string[] = [];
	let total = 0;
	for (const a of list) {
		const size = a.kind === 'image' ? a.dataUrl.length : a.kind === 'html' ? a.html.length : 0;
		if (a.kind === 'image' && size > MAX_IMAGE_BYTES) {
			notes.push('A picture over 2 MB was left out.');
			continue;
		}
		if (total + size > MAX_ARTIFACT_BYTES) {
			notes.push('Output past 5 MB was left out.');
			break;
		}
		if (a.kind === 'image' || a.kind === 'html') {
			kept.push(a);
			total += size;
		}
	}
	return { kept, notes };
}

/**
 * Run a Python card's code (`code`, or the card's own) and return what to
 * store as its output. Doesn't save; the caller does, with its source.
 */
export async function runPythonCard(
	card: NotebookCard,
	cards: NotebookCard[],
	code = card.body,
	timeoutMs = Math.round((getSettings().sandboxTimeoutSeconds ?? 60) * 1000)
): Promise<PythonOutput> {
	const why = pythonUnavailable();
	if (why) throw new Error(why);
	const id = sandboxIdFor(card.notebook_id);
	const specs = await tableSpecs(cards);
	const started = Date.now();
	const run: ToolResult = await runPython(id, cardScript(specs, code), { timeoutMs });
	const { stdout, csv: resultCsv } = splitResult(run.stdout);
	const { kept, notes } = keepArtifacts(run.artifactsList ?? []);
	const read: Record<string, number> = {};
	for (const c of cards) if (c.kind === 'table') read[c.id] = c.version;
	return {
		stdout,
		stderr: run.stderr,
		result: stdout.trim(),
		error: run.error,
		artifacts: kept,
		duration_ms: run.duration_ms || Date.now() - started,
		ran_at: Date.now(),
		read_versions: read,
		result_csv: resultCsv,
		notes: [...(run.notes ?? []), ...notes]
	};
}

/** A card's meta with a new output. */
export function withOutput(card: NotebookCard, output: PythonOutput): string {
	return JSON.stringify({ ...api.parseMeta(card.meta), output });
}
