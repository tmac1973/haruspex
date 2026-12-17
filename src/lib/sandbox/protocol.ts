// What a Python sandbox run hands back to the chat, the notebooks and the
// tool cards. Core runs the code in its uv sandbox (`rpc.core_run_python`).

export type Artifact =
	| { kind: 'image'; mime: string; dataUrl: string; alt?: string }
	/** Generated audio, by its cache URL (`haruspex-audio:`), played on the step card. */
	| { kind: 'audio'; mime: string; src: string; title: string }
	/** A background task (a render, an upload, a generation), followed on a card of its own. */
	| { kind: 'task'; taskId: string; label: string }
	/** What a background render or upload was called before every kind had a card. Read only. */
	| { kind: 'videoTask'; taskId: string; label: string }
	| {
			kind: 'html';
			html: string;
			truncated?: { shown: number; total: number };
			/** When true the chat renders this artifact inside a sandboxed
			 *  iframe (srcdoc) so embedded <script> tags execute as part of
			 *  a normal document load. Used for plotly / bokeh / altair
			 *  output. Plain HTML (DataFrame tables) leaves this unset and
			 *  renders via {@html ...}. */
			interactive?: boolean;
	  };

export interface ToolResult {
	stdout: string;
	stderr: string;
	result: string;
	error: string | null;
	artifacts: number;
	artifactsList: Artifact[];
	notes: string[];
	duration_ms: number;
}
