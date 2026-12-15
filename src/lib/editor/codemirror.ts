/**
 * CodeMirror 6, set up the way Haruspex uses it: a highlighter picked by the
 * file's extension, the app's own colours, nothing that reaches the network.
 *
 * Imported only through a dynamic `import()` from `CodeEditor.svelte`, so its
 * ~200 KB loads the first time an editor opens rather than at app start.
 */
import { EditorView, basicSetup } from 'codemirror';
import { Compartment, EditorState } from '@codemirror/state';
import { keymap } from '@codemirror/view';
import { indentWithTab } from '@codemirror/commands';
import { HighlightStyle, indentUnit, syntaxHighlighting } from '@codemirror/language';
import { tags } from '@lezer/highlight';
import { languageFor, markdownWithCode } from '#lib/editor/languages.ts';
import { detectIndent } from '#lib/editor/indent.ts';

export interface EditorHandle {
	getValue(): string;
	/**
	 * Replace the text, changing only the part that differs, so the cursor
	 * and scroll position survive a reload from disk.
	 */
	setValue(value: string): void;
	/** The main selection, as document offsets. */
	selection(): { anchor: number; head: number };
	select(anchor: number, head?: number): void;
	/** Put the cursor at the start of `line` (1-based, clamped to the text) and scroll it to the middle. */
	goToLine(line: number): void;
	focus(): void;
	destroy(): void;
}

export interface EditorOptions {
	doc: string;
	readonly?: boolean;
	/** Picks the highlighter by file name; none means markdown. */
	path?: string;
	onChange?: (value: string) => void;
	/** Ctrl/Cmd-S. */
	onSave?: () => void;
}

/**
 * The app's theme tokens, so the editor follows light and dark mode with the
 * rest of the UI instead of shipping a theme of its own.
 */
const theme = EditorView.theme({
	'&': {
		height: '100%',
		backgroundColor: 'var(--bg-primary)',
		color: 'var(--text-primary)',
		fontSize: '0.9rem'
	},
	'.cm-scroller': {
		fontFamily: "ui-monospace, Menlo, Monaco, 'Cascadia Mono', monospace",
		lineHeight: '1.55'
	},
	'.cm-content': { caretColor: 'var(--text-primary)' },
	'.cm-cursor, .cm-dropCursor': { borderLeftColor: 'var(--text-primary)' },
	'.cm-gutters': {
		backgroundColor: 'var(--bg-secondary)',
		color: 'var(--text-secondary)',
		border: 'none',
		borderRight: '1px solid var(--border)'
	},
	'.cm-activeLine': { backgroundColor: 'color-mix(in srgb, var(--accent) 6%, transparent)' },
	'.cm-activeLineGutter': {
		backgroundColor: 'color-mix(in srgb, var(--accent) 12%, transparent)'
	},
	'&.cm-focused .cm-selectionBackground, .cm-selectionBackground, ::selection': {
		backgroundColor: 'color-mix(in srgb, var(--accent) 28%, transparent)'
	},
	'.cm-panels': { backgroundColor: 'var(--bg-secondary)', color: 'var(--text-primary)' },
	// The find panel's fields and buttons: CodeMirror's own are light grey,
	// which leaves their labels unreadable in dark mode.
	'.cm-textfield': {
		backgroundColor: 'var(--bg-input)',
		color: 'var(--text-primary)',
		border: '1px solid var(--border)',
		borderRadius: '4px'
	},
	'.cm-button': {
		backgroundImage: 'none',
		backgroundColor: 'var(--bg-raised)',
		color: 'var(--text-primary)',
		border: '1px solid var(--border)',
		borderRadius: '4px'
	},
	'.cm-button:hover': { borderColor: 'var(--accent)' },
	'&.cm-focused': { outline: 'none' }
});

/** Markdown highlighting in the same tokens, readable in both themes. */
const highlight = HighlightStyle.define([
	{ tag: tags.heading, fontWeight: '700', color: 'var(--accent)' },
	{ tag: tags.strong, fontWeight: '700' },
	{ tag: tags.emphasis, fontStyle: 'italic' },
	{ tag: tags.strikethrough, textDecoration: 'line-through' },
	{ tag: [tags.link, tags.url], color: 'var(--accent)', textDecoration: 'underline' },
	{ tag: tags.monospace, color: 'var(--accent)' },
	{ tag: [tags.processingInstruction, tags.contentSeparator], color: 'var(--text-secondary)' },
	{ tag: tags.quote, color: 'var(--text-secondary)', fontStyle: 'italic' },
	{ tag: [tags.keyword, tags.operator], color: 'var(--accent)' },
	{ tag: [tags.string, tags.number], color: 'var(--text-secondary)' },
	{ tag: tags.comment, color: 'var(--text-secondary)', fontStyle: 'italic' },
	{ tag: [tags.typeName, tags.className, tags.tagName], color: 'var(--accent)' },
	{ tag: [tags.bool, tags.null, tags.atom, tags.attributeName], color: 'var(--text-secondary)' }
]);

export function createEditor(parent: HTMLElement, options: EditorOptions): EditorHandle {
	const lang = languageFor(options.path);
	const indent = detectIndent(options.doc);
	const language = new Compartment();
	let destroyed = false;
	const view = new EditorView({
		parent,
		state: EditorState.create({
			doc: options.doc,
			extensions: [
				basicSetup,
				// Tab indents rather than leaving the editor; Esc then Tab
				// still moves focus on, so the keyboard is never trapped.
				keymap.of([indentWithTab]),
				// Indent the way the file already does; a new or flat file
				// keeps CodeMirror's two spaces.
				...(indent ? [indentUnit.of(indent)] : []),
				language.of(lang === 'markdown' ? markdownWithCode() : []),
				theme,
				syntaxHighlighting(highlight),
				EditorView.lineWrapping,
				EditorState.readOnly.of(!!options.readonly),
				EditorView.updateListener.of((update) => {
					if (update.docChanged) options.onChange?.(update.state.doc.toString());
				}),
				EditorView.domEventHandlers({
					keydown(event) {
						if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 's') {
							event.preventDefault();
							options.onSave?.();
							return true;
						}
						return false;
					}
				})
			]
		})
	});
	// Other languages are chunks of their own; the text shows plain until
	// one arrives, which is a moment the first time and instant after.
	if (lang && lang !== 'markdown') {
		void lang
			.load()
			.then((support) => {
				if (!destroyed) view.dispatch({ effects: language.reconfigure(support) });
			})
			.catch((e) => console.warn(`No highlighting for ${lang.name}:`, e));
	}
	return {
		getValue: () => view.state.doc.toString(),
		setValue(value) {
			const change = minimalChange(view.state.doc.toString(), value);
			if (change) view.dispatch({ changes: change });
		},
		selection() {
			const { anchor, head } = view.state.selection.main;
			return { anchor, head };
		},
		select(anchor, head = anchor) {
			view.dispatch({ selection: { anchor, head } });
		},
		goToLine(line) {
			const n = Math.min(Math.max(1, Math.floor(line)), view.state.doc.lines);
			const pos = view.state.doc.line(n).from;
			view.dispatch({
				selection: { anchor: pos },
				effects: EditorView.scrollIntoView(pos, { y: 'center' })
			});
		},
		focus: () => view.focus(),
		destroy() {
			destroyed = true;
			view.destroy();
		}
	};
}

/**
 * The one replacement that turns `before` into `after`: the span between
 * their common prefix and common suffix. Null when they are equal.
 */
export function minimalChange(
	before: string,
	after: string
): { from: number; to: number; insert: string } | null {
	if (before === after) return null;
	const max = Math.min(before.length, after.length);
	let start = 0;
	while (start < max && before.charCodeAt(start) === after.charCodeAt(start)) start++;
	let end = 0;
	while (
		end < max - start &&
		before.charCodeAt(before.length - 1 - end) === after.charCodeAt(after.length - 1 - end)
	) {
		end++;
	}
	return { from: start, to: before.length - end, insert: after.slice(start, after.length - end) };
}
