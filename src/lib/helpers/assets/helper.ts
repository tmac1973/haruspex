/** The Sprites and icons helper: `make_asset` (`#lib/agent/tools/make-asset.ts`). */
import { registerHelper } from '#lib/helpers/registry.ts';
import { imageEntries } from '#lib/image/entries.ts';

registerHelper({
	id: 'assets',
	label: 'Sprites and icons',
	summary: 'Makes sprites, icons and pictures with the image model.',
	tooltip:
		'Writes a PNG into the project at the size asked for: transparent, cropped and reduced to a palette.',
	tools: ['make_asset'],
	writes: true,
	defaultOn: true,
	followsSettings: true,
	needsWindow: true,
	missing: () =>
		imageEntries().length === 0 ? 'Needs an image model (Settings → Image generation).' : null,
	prompt: '- make_asset — make a sprite, icon or picture file for the project.'
});
