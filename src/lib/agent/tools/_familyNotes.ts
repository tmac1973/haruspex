/**
 * The prompt text that serves only one tool family. When a turn defers the
 * family, the system prompt leaves this out and the `load_tools` result
 * carries it instead (`splitTurnTools`).
 */

import { documentsNotes, emailNotes } from '#lib/agent/systemPrompt.ts';
import { imageModelsPrompt } from '#lib/image/modelsPrompt.ts';
import { imageEntries } from '#lib/image/entries.ts';
import { getSettings } from '#lib/stores/settings.ts';
import { savedVoicesNote } from '#lib/audio/savedVoices.ts';

/** A family's notes, as its tools are offered in Chat or the Code tab. */
export function familyNotes(id: string, codeTab: boolean, readOnly = false): string | undefined {
	const notes = codeTab ? codeNotes(id, readOnly) : chatNotes(id);
	return notes?.trim() || undefined;
}

/** How to work in the user's notebooks, in Chat and the Code tab alike. */
export const NOTEBOOK_NOTES =
	"Notebooks: read a notebook (notebook_read) before changing it. Change a table's rows with notebook_table_rows, never by adding a new table. To chart or plot a table card, add a chart card (notebook_add_card, kind chart), which redraws when the table changes; use Python only for a chart it can't draw. When you make or change a notebook, link it in your reply as [title](notebook:<id>).";

function chatNotes(id: string): string | undefined {
	if (id === 'notebooks') return NOTEBOOK_NOTES;
	if (id === 'email') return emailNotes();
	if (id === 'documents') return documentsNotes();
	if (id === 'images') return imageModelsPrompt();
	if (id === 'speech') return savedVoicesNote();
	return undefined;
}

function codeNotes(id: string, readOnly: boolean): string | undefined {
	if (id === 'notebooks') return NOTEBOOK_NOTES;
	if (id === 'assets') return assetLine();
	if (id === 'music') return musicLine(readOnly);
	if (id === 'speech') return speechLine(readOnly);
	return undefined;
}

/** Textures need no image backend; the other kinds are named only with one. */
export function assetLine(): string {
	return imageEntries().length > 0
		? '\n- make_asset — make art for the project: a sprite, icon or tiling texture (or a plain picture), written as a PNG at the size the project uses. Pass palette_from with an existing asset to keep a set consistent. A texture, or a transition set where two textures meet (pass the recipes you used), is drawn by code from recipes you write, in a second; the rest take a minute or more. For a painted material that must tile, pass seamless: true with kind image. Check the result before moving on.'
		: '\n- make_asset — make a tiling texture for the project, or a transition set where two textures meet, drawn by code from recipes you write, as PNGs at the size the project uses. Sprites and icons need image generation in Settings → Image generation. Check the result before moving on.';
}

/** generate_music and edit_music, when Settings → Music generation has a backend. */
export function musicLine(readOnly: boolean | undefined): string {
	if (getSettings().musicBackendKind === 'none') return '';
	const save = readOnly
		? ''
		: ' Pass path (ending .mp3 or .wav) to also save it into the project; save_generated saves one made earlier.';
	return `\n- generate_music — make a song or instrumental from a caption of tags, with lyrics if it has vocals. It takes a minute or more and plays in your answer.${save}\n- edit_music — a new version of a song made earlier or a file in the project: restyle it, redo or extend a stretch, or add or pull out an instrument.`;
}

/** generate_speech: koko is bundled, so it is always there. */
export function speechLine(readOnly: boolean | undefined): string {
	const save = readOnly ? '' : ' Pass path (ending .wav) to also save it into the project.';
	return `\n- generate_speech — speak text into an audio file with a voice on this computer: a voiceover or a game's lines. It takes seconds and plays in your answer.${save}${savedVoicesNote()}`;
}
