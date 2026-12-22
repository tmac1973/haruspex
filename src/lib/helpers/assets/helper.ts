/**
 * The Sprites and icons helper: `make_asset`, which Rust runs
 * (`host_tools/media/make_asset.rs`). Core also writes its line in the system
 * prompt, so a session with no window has it too.
 */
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
	missing: () =>
		imageEntries().length === 0 ? 'Needs an image model (Settings → Image generation).' : null
});
