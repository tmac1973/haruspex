import { describe, it, expect } from 'vitest';
import { isSlashCommand, skillNamingText } from './sessionTitle';

describe('skillNamingText', () => {
	it('names the skill and what followed the command', () => {
		expect(skillNamingText('init', '/init')).toBe('Run the init skill');
		expect(skillNamingText('review', '  /review  the diff ')).toBe(
			'Run the review skill: the diff'
		);
	});
});

describe('isSlashCommand', () => {
	it('is a message that starts with a slash', () => {
		expect(isSlashCommand(' /init')).toBe(true);
		expect(isSlashCommand('fix /etc/hosts')).toBe(false);
	});
});
