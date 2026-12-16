import { describe, it, expect, vi, beforeEach } from 'vitest';
import type { ImageModelEntry } from './types';

const settings = vi.hoisted(() => ({
	imageModels: undefined as ImageModelEntry[] | undefined,
	imageUpscalers: [] as unknown[]
}));
vi.mock('#lib/stores/settings.ts', async (importOriginal) =>
	(await import('#lib/testing/settings.ts')).mockSettingsModule(importOriginal, {
		settings,
		apiKeys: { k1: 'sekrit' },
		updateSettings: (patch: object) => Object.assign(settings, patch)
	})
);
vi.mock('#lib/stores/apiKeySecrets.ts', () => ({ apiKeysReady: () => Promise.resolve() }));

import {
	addImageModel,
	allImageEntries,
	anyImageEntryCan,
	imageEntryApiKey,
	imageEntryNames,
	imageEntryNamesFor,
	imageEntryForHandle,
	firstImageEntry,
	imageEntries,
	imageEntryOfKind,
	maxEditPictures,
	moveImageModel,
	removeImageModel,
	renameImageModel,
	saveImageCaps,
	setImageModelEnabled,
	updateImageModel
} from './entries';
import { imageModel } from '#lib/testing/imageModels.ts';

const caps = { transparency: true, seamlessTiling: false, loras: false, maxLoras: 0 };
const ids = () => imageEntries().map((e) => e.name);

const toolchest = () =>
	imageModel('llama-toolchest', { url: 'http://box:3000', keyId: 'k1', model: 'klein' });

beforeEach(() => {
	settings.imageModels = undefined;
	settings.imageUpscalers = [];
});

describe('the image models', () => {
	it('are none before any list was saved', () => {
		expect(imageEntries()).toEqual([]);
		expect(firstImageEntry()).toBeNull();
	});

	it('give each backend its first model, or a blank one', () => {
		settings.imageModels = [
			imageModel('comfyui', { id: 'a', model: 'one' }),
			imageModel('comfyui', { id: 'b', model: 'two' })
		];
		expect(imageEntryOfKind('comfyui').id).toBe('a');
		expect(imageEntryOfKind('lemonade')).toMatchObject({
			id: 'lemonade',
			backend: 'lemonade',
			name: 'Lemonade',
			url: '',
			model: ''
		});
	});

	it('take a new model at the end, named for its backend, then for its model', () => {
		settings.imageModels = [];
		const a = addImageModel('llama-toolchest', { url: 'http://box:3000', keyId: 'k1' });
		const b = addImageModel('llama-toolchest', { url: 'http://box:3000' });
		expect(ids()).toEqual(['llama-toolchest', 'llama-toolchest (box:3000)']);
		updateImageModel(a, { model: 'klein' });
		updateImageModel(b, { model: 'klein' });
		expect(ids()).toEqual(['klein', 'klein (box:3000)']);
	});

	it('forget what a probe saw when what is sent changes, not when the name does', () => {
		settings.imageModels = [];
		const a = addImageModel('comfyui', { url: 'http://c:8188' });
		saveImageCaps(a, caps);
		renameImageModel(a, 'Mine');
		expect(firstImageEntry()).toMatchObject({ name: 'Mine', renamed: true, caps });
		updateImageModel(a, { model: 'sdxl.safetensors' });
		expect(firstImageEntry()).toMatchObject({ name: 'Mine', caps: null });
		renameImageModel(a, '');
		expect(firstImageEntry()).toMatchObject({ name: 'sdxl', renamed: false });
	});

	it('move up and down, and go', () => {
		settings.imageModels = [];
		addImageModel('comfyui');
		const b = addImageModel('lemonade');
		addImageModel('local');
		moveImageModel(b, -1);
		expect(ids()).toEqual(['Lemonade', 'ComfyUI', 'Bundled engine']);
		moveImageModel(b, -1);
		expect(ids()).toEqual(['Lemonade', 'ComfyUI', 'Bundled engine']);
		removeImageModel(b);
		expect(ids()).toEqual(['ComfyUI', 'Bundled engine']);
	});

	it('remember what a probe saw, once', () => {
		settings.imageModels = [imageModel('comfyui')];
		saveImageCaps('test-comfyui', caps);
		const saved = settings.imageModels[0];
		expect(saved).toMatchObject({ caps });
		saveImageCaps('test-comfyui', { ...caps });
		expect(settings.imageModels[0]).toBe(saved);
	});

	it('send their named key, and none without one', async () => {
		expect(await imageEntryApiKey(toolchest())).toBe('sekrit');
		expect(await imageEntryApiKey(imageModel('llama-toolchest'))).toBe('');
		expect(await imageEntryApiKey(imageModel('comfyui', { keyId: 'k1' }))).toBe('sekrit');
	});
});

describe('imageEntryForHandle', () => {
	const handle = {
		backend: 'llama-toolchest' as const,
		baseUrl: 'http://old:3000',
		id: 'j1',
		seed: 1,
		model: 'qwen-image-edit-2511',
		width: 8,
		height: 8
	};

	it('is the saved entry with the handle’s id', () => {
		settings.imageModels = [{ ...toolchest(), id: 'saved', model: 'ming' }];
		expect(imageEntryForHandle({ ...handle, entryId: 'saved' })?.model).toBe('ming');
	});

	it('is made from the handle alone for one from before the list', () => {
		settings.imageModels = [toolchest()];
		for (const h of [{ ...handle, entryId: 'legacy' }, handle]) {
			expect(imageEntryForHandle(h)).toMatchObject({
				backend: 'llama-toolchest',
				url: 'http://old:3000',
				keyId: null,
				model: 'qwen-image-edit-2511'
			});
		}
	});

	it('is made from the handle when its entry is gone', () => {
		settings.imageModels = [];
		expect(
			imageEntryForHandle({ ...handle, entryId: 'gone', extra: { keyId: 'k2' } })
		).toMatchObject({
			id: 'gone',
			url: 'http://old:3000',
			keyId: 'k2',
			model: 'qwen-image-edit-2511'
		});
	});
});

describe('what the image models can do, together', () => {
	const entry = (name: string, c: object | null): ImageModelEntry => ({
		...toolchest(),
		id: name,
		name,
		caps: c && { ...caps, ...c }
	});

	it('takes as many pictures as the most able model, or 4 for one not probed', () => {
		settings.imageModels = [entry('a', {}), entry('b', { edit: true, maxEditImages: 10 })];
		expect(maxEditPictures()).toBe(10);
		expect(imageEntryNames()).toEqual(['a', 'b']);
		settings.imageModels = [entry('a', {}), entry('c', null)];
		expect(maxEditPictures()).toBe(4);
		settings.imageModels = [entry('a', {})];
		expect(maxEditPictures()).toBe(0);
	});

	it("offers each tool the models that can do its job, or haven't said", () => {
		// The #1032 report: Ming, which can't edit, was offered to edit_image.
		settings.imageModels = [
			entry('Ming', {}),
			entry('klein', { edit: true, maxEditImages: 4 }),
			entry('new', null)
		];
		expect(imageEntryNamesFor('draw')).toEqual(['Ming', 'klein', 'new']);
		expect(imageEntryNamesFor('edit')).toEqual(['klein', 'new']);
		// A toolchest model never upscales: its server's upscalers are in the list.
		expect(imageEntryNamesFor('upscale')).toEqual([]);
		settings.imageModels.push({ ...entry('comfy', null), backend: 'comfyui' });
		settings.imageUpscalers = [{ id: 'u', name: 'real-esrgan' }];
		expect(imageEntryNamesFor('upscale')).toEqual(['real-esrgan', 'comfy']);
	});

	it('can edit or upscale when one model can, or may', () => {
		settings.imageModels = [
			entry('a', {}),
			{ ...entry('b', { upscale: true }), backend: 'comfyui' }
		];
		expect(anyImageEntryCan('upscale')).toBe(true);
		expect(anyImageEntryCan('edit')).toBe(false);
		settings.imageModels = [entry('a', {}), entry('b', { upscale: true })];
		expect(anyImageEntryCan('upscale')).toBe(false);
		settings.imageUpscalers = [{ id: 'u', name: 'real-esrgan' }];
		expect(anyImageEntryCan('upscale')).toBe(true);
		settings.imageModels = [entry('a', {}), entry('c', null)];
		expect(anyImageEntryCan('edit')).toBe(true);
	});
});

describe('turning an image model off', () => {
	beforeEach(() => {
		settings.imageModels = [
			imageModel('comfyui', { id: 'a', name: 'ming' }),
			imageModel('llama-toolchest', { id: 'b', name: 'klein', url: 'http://box:3000' })
		];
	});

	it('keeps it in the list and its place, but out of what the tools use', () => {
		setImageModelEnabled('a', false);
		expect(allImageEntries().map((e) => e.name)).toEqual(['ming', 'klein']);
		expect(ids()).toEqual(['klein']);
		expect(firstImageEntry()?.name).toBe('klein');
		expect(imageEntryNames()).toEqual(['klein']);
	});

	it('gives it back as it was when turned on again', () => {
		const before = structuredClone(settings.imageModels);
		setImageModelEnabled('a', false);
		setImageModelEnabled('a', true);
		expect(settings.imageModels).toEqual(before);
	});

	it('still moves, renames and follows a job sent to it', () => {
		setImageModelEnabled('a', false);
		moveImageModel('a', 1);
		renameImageModel('a', 'old ming');
		expect(allImageEntries().map((e) => e.name)).toEqual(['klein', 'old ming']);
		const handle = {
			backend: 'comfyui' as const,
			entryId: 'a',
			baseUrl: '',
			id: 'j',
			model: 'm',
			seed: 1,
			width: 1024,
			height: 1024
		};
		expect(imageEntryForHandle(handle)?.name).toBe('old ming');
	});
});
