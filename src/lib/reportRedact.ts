import { callRpc } from '#lib/ipc/transport.ts';
import { inlineSecrets } from '#lib/engine/settings.ts';

/**
 * Lines made fit for a public issue (`feedback.rs`). Passes along the secrets
 * the settings hold inline, on a computer with no secret store, since Rust
 * never sees those otherwise.
 */
export function redactForReport(lines: string[]): Promise<string[]> {
	return callRpc<string[]>('feedback_redact', { lines, inline: inlineSecrets() });
}
