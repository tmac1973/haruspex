/** Every row of a table or checklist card, not only the first 200 it carries. */
import type { NotebookCard, NotebookRow } from '#lib/notebooks/api.ts';

/** Reads rows from `offset`: the database here, a peer, or the phone's link. */
export type RowReader = (cardId: string, offset: number, limit: number) => Promise<NotebookRow[]>;

/** All of `card`'s rows, reading the rest with `read` only when some are missing. */
export async function allRows(card: NotebookCard, read: RowReader): Promise<NotebookRow[]> {
	if (card.row_count <= card.rows.length) return card.rows;
	return read(card.id, 0, card.row_count);
}
