import { describe, it, expect } from 'vitest';
import { defaultMusicName, musicModelsFromFields, LEGACY_MUSIC_ENTRY_ID } from './fields';

describe('musicModelsFromFields', () => {
	it('is no models for None or nothing saved', () => {
		expect(musicModelsFromFields({})).toEqual([]);
		expect(musicModelsFromFields({ musicBackendKind: 'none' })).toEqual([]);
	});

	it('makes the one llama-toolchest model the old fields describe', () => {
		const [entry] = musicModelsFromFields({
			musicBackendKind: 'llama-toolchest',
			musicToolchestBaseUrl: ' http://box:3000 ',
			musicToolchestApiKeyId: 'k1',
			musicToolchestModelId: 'acestep',
			musicAceBaseUrl: 'http://box:8083'
		});
		expect(entry).toMatchObject({
			id: LEGACY_MUSIC_ENTRY_ID,
			name: 'acestep',
			backend: 'llama-toolchest',
			url: 'http://box:3000',
			keyId: 'k1',
			model: 'acestep',
			caps: null
		});
	});

	it('gives an ace-server model no key, and names one on the server default', () => {
		const [entry] = musicModelsFromFields({
			musicBackendKind: 'ace-server',
			musicAceBaseUrl: 'http://box:8083',
			musicAceModel: '',
			musicToolchestApiKeyId: 'k1'
		});
		expect(entry).toMatchObject({ name: 'ace-server', keyId: null, url: 'http://box:8083' });
	});
});

describe('defaultMusicName', () => {
	it('is the model, else the backend', () => {
		expect(defaultMusicName({ backend: 'llama-toolchest', model: ' xl ' })).toBe('xl');
		expect(defaultMusicName({ backend: 'llama-toolchest', model: '' })).toBe('Music model');
	});
});
