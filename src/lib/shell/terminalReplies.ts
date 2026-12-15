/**
 * Replies xterm.js sends on its own, answering a program's question about
 * the terminal. They go out through `onData` like keystrokes, but nobody
 * typed them: the program is waiting for them, and fish 4 waits up to 10 s
 * for its device-attributes reply after every command before it reads the
 * next line.
 */

const REPLY = [
	// Device attributes: primary (`?62;22c`) and secondary (`>0;276;0c`).
	String.raw`\x1b\[[?>][\d;]*c`,
	// Cursor position (`12;1R`, extended `?12;1;1R`) and device status (`0n`).
	String.raw`\x1b\[\??\d+;\d+(?:;\d+)?R`,
	String.raw`\x1b\[\d+n`,
	// Mode reports (`?2026;2$y`), the keyboard protocol (`?0u`), window reports (`8;24;80t`).
	String.raw`\x1b\[\??\d+;\d+\$y`,
	String.raw`\x1b\[\?\d*u`,
	String.raw`\x1b\[\d+(?:;\d+)*t`,
	// Colours and other OSC reports (`]11;rgb:…`), ended by BEL or ST.
	String.raw`\x1b\]\d+(?:;[^\x07\x1b]*)?(?:\x07|\x1b\\)`,
	// DCS reports: the terminal's name and capabilities (`P>|xterm.js(…)`, `P1+r…`).
	String.raw`\x1bP[^\x1b]*\x1b\\`
].join('|');

const ONLY_REPLIES = new RegExp(`^(?:${REPLY})+$`);

/** Whether `data` is only replies to terminal queries, with nothing typed. */
export function isTerminalReply(data: string): boolean {
	return ONLY_REPLIES.test(data);
}
