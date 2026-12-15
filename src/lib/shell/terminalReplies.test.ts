import { describe, expect, it } from 'vitest';
import { isTerminalReply } from './terminalReplies';

describe('isTerminalReply', () => {
	it.each([
		['primary device attributes', '\x1b[?62;22c'],
		['secondary device attributes', '\x1b[>0;276;0c'],
		['cursor position', '\x1b[12;1R'],
		['extended cursor position', '\x1b[?12;1;1R'],
		['device status', '\x1b[0n'],
		['mode report', '\x1b[?2026;2$y'],
		['keyboard protocol', '\x1b[?0u'],
		['window size', '\x1b[8;24;80t'],
		['background colour, ST', '\x1b]11;rgb:1e1e/1e1e/1e1e\x1b\\'],
		['background colour, BEL', '\x1b]11;rgb:0000/0000/0000\x07'],
		['terminal name', '\x1bP>|xterm.js(5.5.0)\x1b\\'],
		['capability', '\x1bP1+r696e646e=7878\x1b\\'],
		['what fish asks after a command', '\x1b]11;rgb:1e1e/1e1e/1e1e\x1b\\\x1b[3;1R\x1b[?62;22c']
	])('lets %s through', (_, data) => {
		expect(isTerminalReply(data)).toBe(true);
	});

	it.each([
		['a letter', 'l'],
		['a line', 'cd /tmp\r'],
		['Enter', '\r'],
		['Ctrl-C', '\x03'],
		['an arrow key', '\x1b[A'],
		['ctrl+arrow', '\x1b[1;5C'],
		['a paste', '\x1b[200~ls\x1b[201~'],
		['F5', '\x1b[15~'],
		['a reply with a key after it', '\x1b[?62;22cl']
	])('keeps %s out', (_, data) => {
		expect(isTerminalReply(data)).toBe(false);
	});
});
