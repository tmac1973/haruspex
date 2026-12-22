/**
 * The Textures helper: `draw_texture`, which core runs
 * (`tools/native/draw_texture/`). Core also writes its line in the system
 * prompt, so a session with no window has it too.
 */
import { registerHelper } from '#lib/helpers/registry.ts';

registerHelper({
	id: 'textures',
	label: 'Textures',
	summary: 'Draws tiling textures by code.',
	tooltip:
		'Ground, floor and wall tiles, and the edge tiles where two of them meet, as PNGs in the project. Needs no image model.',
	tools: ['draw_texture'],
	writes: true,
	defaultOn: true,
	followsSettings: true
});
