import { describe, expect, it } from 'vitest';
import { appNameFor, appNameProblem } from './appName.ts';

describe('appNameFor', () => {
	it.each([
		['My Game', 'my-game'],
		['photo_renamer 2', 'photo-renamer-2'],
		['2048', ''],
		['3D Viewer', 'd-viewer'],
		['  Café — Menü!  ', 'cafe-menu'],
		['日本', ''],
		['a'.repeat(31) + ' b', 'a'.repeat(31)]
	])('%s → %s', (project, app) => {
		expect(appNameFor(project)).toBe(app);
	});
});

describe('appNameProblem', () => {
	it.each(['abc', 'my-game', 'a1b', 'a'.repeat(32)])('takes %s', (name) => {
		expect(appNameProblem(name)).toBeNull();
	});

	// The server's own list (`app-name.test.ts`).
	it.each([
		['ab', '3 to 32'],
		['a'.repeat(33), '3 to 32'],
		['', '3 to 32'],
		['MyGame', 'lowercase'],
		['1game', 'lowercase'],
		['-game', 'lowercase'],
		['game-', 'lowercase'],
		['my_game', 'lowercase'],
		['my.game', 'lowercase'],
		['toolchest', 'keeps'],
		['localhost', 'keeps'],
		['www', 'keeps'],
		['api', 'keeps'],
		['foo-preview', 'keeps']
	])('refuses %s', (name, why) => {
		expect(appNameProblem(name)).toContain(why);
	});
});
