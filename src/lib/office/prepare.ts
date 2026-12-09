/**
 * What the office writers (fs_write_document, fs_write_spreadsheet,
 * fs_write_slides) check and tidy before they build a file: shared by the
 * window's tools (`#lib/agent/tools/fs-write.ts`) and the builder core runs
 * with no window (`#lib/office/build.ts`). No Tauri, no stores.
 */
import { bulletText, normalizeSlide, settleLayout } from '#lib/slides/prepare.ts';
import { prepareVisuals, visualTexts } from '#lib/slides/visuals.ts';

/**
 * Reject obviously stub spreadsheet input — empty sheets, placeholder
 * rows like ["/formula"], scaffolds where a whole column is blank,
 * single rows that crammed multi-row data into one row, etc. Small
 * local models sometimes write a "scaffold" call expecting the tool to
 * fill in real data; without this guard the tool silently writes
 * nonsense and reports success.
 */
export function validateSheets(sheets: unknown): string | null {
	if (!Array.isArray(sheets) || sheets.length === 0) {
		return 'sheets must be a non-empty array.';
	}
	for (let i = 0; i < sheets.length; i++) {
		const err = validateSheet(sheets[i], i + 1);
		if (err) return err;
	}
	return null;
}

/**
 * If the model sent a JSON-stringified array instead of a real array,
 * parse it. Anything else passes through untouched.
 */
export function parseIfJsonArray(value: unknown): unknown {
	if (typeof value === 'string') {
		try {
			const parsed = JSON.parse(value);
			if (Array.isArray(parsed)) return parsed;
		} catch {
			// fall through — let the validator report the shape error
		}
	}
	return value;
}

/**
 * Coerce sheet cells to the strings Rust expects (Vec<Vec<String>>).
 * Models routinely emit numbers/booleans as bare JSON values — those are
 * real data, not blanks. null/undefined become empty cells. `rows` sent as
 * a JSON string is parsed, like `sheets` itself. Objects and arrays are left
 * alone for `validateSheet` to refuse: `String()` would write them as
 * "[object Object]" or "1,2".
 */
export function normalizeSheets(raw: unknown): unknown {
	const sheets = parseIfJsonArray(raw);
	if (!Array.isArray(sheets)) return sheets;
	return sheets.map((sheet) => {
		if (!sheet || typeof sheet !== 'object') return sheet;
		const s = sheet as { rows?: unknown };
		const rows = parseIfJsonArray(s.rows);
		if (!Array.isArray(rows)) return sheet;
		return {
			...s,
			rows: rows.map((row) => (Array.isArray(row) ? row.map(normalizeCell) : row))
		};
	});
}

function normalizeCell(cell: unknown): unknown {
	if (cell == null) return '';
	return typeof cell === 'object' ? cell : String(cell);
}

/**
 * Tool-call syntax inside a value: what a model leaves behind when it garbles
 * a call, e.g. a cell holding `"], ["` and `</parameter> </sheets>`. Written
 * as-is, the file looks fine to the model ("Wrote: …") and is junk to the user.
 */
const CALL_MARKUP_RE = /<\/?(?:(?:parameter|tool_call|function)\b|fs_write_)/i;

function callMarkupError(where: string, text: unknown): string | null {
	if (typeof text !== 'string') return null;
	const found = CALL_MARKUP_RE.exec(text);
	if (!found) return null;
	return (
		`${where} contains tool-call markup ("${found[0]}"), so the call was garbled. ` +
		`Nothing was written. Send the call again with plain values.`
	);
}

/** The first cell holding call markup, as an error naming its position. */
function sheetMarkupError(rows: unknown[][], sheetNum: number): string | null {
	for (let r = 0; r < rows.length; r++) {
		for (let c = 0; c < rows[r].length; c++) {
			const err = callMarkupError(`Sheet ${sheetNum} row ${r + 1} cell ${c + 1}`, rows[r][c]);
			if (err) return err;
		}
	}
	return null;
}

/** The first title, subtitle, bullet, note, or chart or table text holding
 *  call markup. */
function slideMarkupError(slide: Record<string, unknown>, num: number): string | null {
	const bullets = [slide.bullets, slide.right].flatMap((b) =>
		Array.isArray(b) ? b.map(bulletText) : []
	);
	const texts = [slide.title, slide.subtitle, slide.notes, ...bullets, ...visualTexts(slide)];
	for (const text of texts) {
		const err = callMarkupError(`Slide ${num}`, text);
		if (err) return err;
	}
	return null;
}

/** A lone `/word` cell or bullet — what a model writes when it expects the
 *  tool to fill in a template. */
export function isPlaceholderText(text: string): boolean {
	return /^\/[a-z_]+$/i.test(text.trim());
}

function isBlankCell(cell: unknown): boolean {
	// Numeric and boolean cells are data, not blanks — the model just
	// emitted them as bare JSON values instead of strings.
	if (typeof cell === 'number' || typeof cell === 'boolean') return false;
	return typeof cell !== 'string' || cell.trim().length === 0;
}

/**
 * The sheet is an object with a non-empty `rows` list, every row is a list,
 * and every cell a scalar — Rust takes Vec<Vec<String>>.
 */
function sheetShapeError(raw: unknown, sheetNum: number): string | null {
	if (!raw || typeof raw !== 'object' || Array.isArray(raw)) {
		return `Sheet ${sheetNum} is not an object. Each sheet is {"name": ..., "rows": [[...], ...]}.`;
	}
	const rows = (raw as { rows?: unknown }).rows;
	if (!Array.isArray(rows) || rows.length === 0) {
		return `Sheet ${sheetNum} has no rows. Pass the actual data — header row plus one row per record.`;
	}
	for (let r = 0; r < rows.length; r++) {
		const row = rows[r];
		if (!Array.isArray(row)) {
			return `Sheet ${sheetNum} row ${r + 1} is not an array. Each row is a list of cell values.`;
		}
		const c = row.findIndex((cell) => cell !== null && typeof cell === 'object');
		if (c !== -1) {
			return (
				`Sheet ${sheetNum} row ${r + 1} cell ${c + 1} is an object or list. ` +
				`Cells are text, numbers or booleans — put one value in each cell.`
			);
		}
	}
	return null;
}

/**
 * A lone `/word` row where a lone cell can't be a real row. In a
 * single-column sheet "/help" or "/etc" is data. Runs after sheetShapeError,
 * so every row is an array.
 */
function hasPlaceholderRow(rows: unknown[][]): boolean {
	return (
		rows[0].length > 1 &&
		rows.some((r) => r.length === 1 && typeof r[0] === 'string' && isPlaceholderText(r[0]))
	);
}

function validateSheet(raw: unknown, sheetNum: number): string | null {
	const shapeError = sheetShapeError(raw, sheetNum);
	if (shapeError) return shapeError;
	const rows = (raw as { rows: unknown[][] }).rows;
	const markupError = sheetMarkupError(rows, sheetNum);
	if (markupError) return markupError;

	const header = rows[0];
	const dataRows = rows.slice(1);

	const hasRealData = dataRows.some(
		(r) => Array.isArray(r) && r.some((cell) => !isBlankCell(cell))
	);
	if (!hasRealData) {
		return (
			`Sheet ${sheetNum} contains only a header row (or rows with no real cell data). ` +
			`Pass every data row you want written — the tool does not expand placeholders or templates.`
		);
	}

	if (hasPlaceholderRow(rows)) {
		return (
			`Sheet ${sheetNum} contains a placeholder-style row like ["/formula"] or ["/data"]. ` +
			`This tool does not expand directives — pass the literal cell values you want written.`
		);
	}

	if (Array.isArray(header) && header.length > 0) {
		const headerCols = header.length;

		// Column-count blowout. If header has N cols but a data row has
		// way more cells, the model crammed multiple rows of data into
		// one row (alternating value/blank/value/blank…). Reject so it
		// emits one row per record instead.
		for (let r = 0; r < dataRows.length; r++) {
			const row = dataRows[r];
			if (Array.isArray(row) && row.length > headerCols * 2 && row.length > headerCols + 4) {
				return (
					`Sheet ${sheetNum} data row ${r + 1} has ${row.length} cells but the header has ${headerCols}. ` +
					`Each data row must have one cell per header column — emit one row per record, not all records crammed into a single row.`
				);
			}
		}

		// Entirely-blank column. If the model named a header column but
		// every data row's cell for that column is blank, it's almost
		// certainly a scaffold awaiting fill-in. Skip the check for
		// columns whose header is itself blank (those are unlabeled
		// optional columns).
		for (let col = 0; col < headerCols; col++) {
			if (isBlankCell(header[col])) continue;
			const colHasData = dataRows.some(
				(row) => Array.isArray(row) && col < row.length && !isBlankCell(row[col])
			);
			if (!colHasData) {
				const headerName = String(header[col]).trim();
				return (
					`Sheet ${sheetNum} column "${headerName}" is entirely blank in every data row. ` +
					`Compute the values for that column first and pass them as actual cell strings — the tool does not fill them in for you.`
				);
			}
		}
	}

	return null;
}

/**
 * Reject empty or whitespace-only content for the text-based writers
 * (fs_write_text, fs_write_document). Without this guard the tool writes a zero-byte
 * file and reports success, which an unattended job has no way to
 * notice.
 */
export function validateTextContent(args: Record<string, unknown>, label: string): string | null {
	const content = args.content;
	if (typeof content !== 'string' || content.trim().length === 0) {
		return (
			`${label} requires non-empty content. Compose the text and pass it ` +
			`as the content argument — the tool does not generate content for you.`
		);
	}
	return null;
}

/** Every bullet with text is a placeholder. A "/help" among real bullets is
 *  just a bullet about a command. */
function onlyPlaceholderBullets(bullets: unknown): boolean {
	if (!Array.isArray(bullets)) return false;
	const texts = bullets
		.map(bulletText)
		.filter((t): t is string => typeof t === 'string' && t.trim().length > 0);
	return texts.length > 0 && texts.every(isPlaceholderText);
}

/**
 * Normalize and validate slide-deck input in one pass. Forgiving on
 * shape — `layout` is lowercased and its aliases mapped, string `bullets`
 * are split on newlines into an array, and a slide a layout can't draw
 * falls back to one that can (`settleLayout`). Still rejects obvious
 * scaffolds: zero slides, empty titles, and placeholder-style bullets.
 */
export function prepareSlides(raw: unknown): { slides?: unknown[]; error?: string } {
	const slides = parseIfJsonArray(raw);
	if (!Array.isArray(slides) || slides.length === 0) {
		return { error: 'slides must be a non-empty array. Pass every slide you want in the deck.' };
	}
	const prepared: Record<string, unknown>[] = [];
	for (let i = 0; i < slides.length; i++) {
		const num = i + 1;
		const rawSlide = slides[i];
		if (!rawSlide || typeof rawSlide !== 'object') {
			return { error: `Slide ${num} is not an object. Each slide needs at least a title.` };
		}
		const slide = { ...(rawSlide as Record<string, unknown>) };
		if (typeof slide.title !== 'string' || slide.title.trim().length === 0) {
			return {
				error: `Slide ${num} has no title. Every slide must have a non-empty title string.`
			};
		}
		normalizeSlide(slide);
		const visualError = prepareVisuals(slide, num);
		if (visualError) return { error: visualError };

		const markupError = slideMarkupError(slide, num);
		if (markupError) return { error: markupError };

		if (onlyPlaceholderBullets(slide.bullets) || onlyPlaceholderBullets(slide.right)) {
			return {
				error:
					`Slide ${num} contains a placeholder-style bullet like "/content" or "/data". ` +
					`Pass the literal bullet text — the tool does not expand directives.`
			};
		}

		settleLayout(slide);
		prepared.push(slide);
	}
	return { slides: prepared };
}
