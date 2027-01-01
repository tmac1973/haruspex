/**
 * Lean mode's tool profile (Settings → General → Lean mode): a Chat turn with
 * someone at it gets these tools and no others. Chat and research only, for
 * models of 9B or smaller and machines without a fast GPU, where every schema
 * costs prompt time and context room and a long list makes the model pick
 * badly.
 *
 * `haruspex-core` holds the turn to the same lists (its `tools/lean.rs`); the
 * ones here are for the tools this window hosts for it, and for which skills
 * Settings greys out. `check-constants.mjs` compares the two.
 *
 * Only constants live here, so the registry can import it without the cycle a
 * tool module would make (tool modules register through the registry).
 */

/**
 * What a lean Chat turn may offer, by name. A tool not listed is out, so a
 * new tool stays out of lean mode until someone adds it here on purpose. The
 * registry's other gates still apply to these: `fs_*` needs a working folder,
 * `fs_read_image` vision, `remember_this` writable memory.
 */
export const LEAN_CHAT_TOOLS: ReadonlySet<string> = new Set([
	'web_search',
	'fetch_url',
	'research_url',
	'image_search',
	'haruspex_docs',
	'remember_this',
	'fs_list_dir',
	'fs_read_text',
	'fs_read_pdf',
	'fs_read_pdf_pages',
	'fs_read_docx',
	'fs_read_xlsx',
	'fs_read_image'
]);

/**
 * What Lean + files adds (Settings → General → Lean mode), so research can
 * end in a note or a report. Slides and spreadsheets stay out: their nested
 * schemas cost more than the rest of the lean list together.
 */
export const LEAN_WRITE_TOOLS: ReadonlySet<string> = new Set([
	'fs_write_text',
	'fs_write_document'
]);

/** Whether a lean Chat turn may offer `name`; `fileWrites` is Lean + files. */
export function leanOffers(name: string, fileWrites: boolean): boolean {
	return LEAN_CHAT_TOOLS.has(name) || (fileWrites && LEAN_WRITE_TOOLS.has(name));
}

/**
 * The most a lean Chat turn's schemas may add up to, in JSON characters.
 * `haruspex_docs` lists every guide page by name, so each new page adds about
 * thirty: 10000 makes room for the `remote-control-api-voice` page (9926 with it) and
 * a few more.
 */
export const LEAN_SCHEMA_BUDGET_CHARS = 10000;

/** The same for Lean + files: 12200 makes room for the `conversation` page (12114 with it). */
export const LEAN_WRITE_SCHEMA_BUDGET_CHARS = 12200;
