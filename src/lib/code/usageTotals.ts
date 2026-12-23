/**
 * A Code session's running count of tokens and cost: every model call its
 * agent and its sub-agents (`delegate`, in a turn or in the background) make,
 * summed across turns and saved with the thread (see
 * `CodeSessionSnapshot.usage`). Compaction calls are not counted.
 *
 * Cost is known for OpenRouter (the price it reports with each call, or one
 * worked out from the model's catalogue prices) and for Anthropic (core
 * prices each call at list price). A paid call with neither adds its tokens
 * only, and marks the total `estimated`. Local and self-hosted servers cost
 * nothing here.
 */
import type { Usage } from '#lib/api.ts';

export interface SessionUsage {
	promptTokens: number;
	completionTokens: number;
	/** Model calls counted. */
	calls: number;
	/** USD; null until a call with a known price. */
	costUsd: number | null;
	/**
	 * `costUsd` is not exact: a call was priced from the catalogue, or was
	 * paid with no known price. With `costUsd` null, no paid call had a price.
	 */
	estimated: boolean;
	/** The part of the token count, and of `calls`, that sub-agents made. */
	subagentTokens: number;
	subagentCalls: number;
}

/** Per-token USD prices, as the OpenRouter catalogue gives them. */
export interface TokenPrices {
	prompt: number;
	completion: number;
}

export function emptyUsage(): SessionUsage {
	return {
		promptTokens: 0,
		completionTokens: 0,
		calls: 0,
		costUsd: null,
		estimated: false,
		subagentTokens: 0,
		subagentCalls: 0
	};
}

/**
 * `totals` with one more call. `paid`: the call went to OpenRouter or
 * Anthropic; `prices` is its model's catalogue entry, for a call that reports
 * no cost.
 * `subagent`: a sub-agent made it.
 */
export function addCall(
	totals: SessionUsage,
	usage: Usage,
	paid: boolean,
	prices: TokenPrices | null,
	subagent = false
): SessionUsage {
	const prompt = usage.prompt_tokens || 0;
	const completion = usage.completion_tokens || 0;
	const next: SessionUsage = {
		...totals,
		promptTokens: totals.promptTokens + prompt,
		completionTokens: totals.completionTokens + completion,
		calls: totals.calls + 1
	};
	if (subagent) {
		next.subagentTokens = totals.subagentTokens + prompt + completion;
		next.subagentCalls = totals.subagentCalls + 1;
	}
	if (!paid) return next;
	const cost = callCostUsd(usage, prices);
	if (cost !== null) next.costUsd = (totals.costUsd ?? 0) + cost;
	// Unpriced too: the total is short, so it is marked as an estimate.
	if (!reportedCost(usage)) next.estimated = true;
	return next;
}

/**
 * `totals` with one call of the session: its agent's, or a sub-agent's.
 * `session` is how the session's own model is priced: whether it is paid
 * (OpenRouter or Anthropic), and its catalogue prices. A sub-agent on the session's model
 * is priced as the session is. One on a model of its own (`ownModel`, a
 * subtask profile's) brings its cost with the call, or has none: the
 * session's prices are another model's.
 */
export function addSessionCall(
	totals: SessionUsage,
	usage: Usage,
	session: { paid: boolean; prices: () => TokenPrices | null },
	opts: { subagent?: boolean; ownModel?: boolean } = {}
): SessionUsage {
	const subagent = opts.subagent === true;
	if (subagent && opts.ownModel) {
		return addCall(totals, usage, reportedCost(usage), null, true);
	}
	const paid = session.paid || (subagent && reportedCost(usage));
	const prices = paid && usage.cost === undefined ? session.prices() : null;
	return addCall(totals, usage, paid, prices, subagent);
}

/** Whether the server reported what the call cost. */
function reportedCost(usage: Usage): boolean {
	return typeof usage.cost === 'number' && Number.isFinite(usage.cost);
}

/**
 * What one paid call cost in USD: the price the server reported, else one
 * worked out from the model's catalogue `prices` (null without them).
 */
export function callCostUsd(usage: Usage, prices: TokenPrices | null): number | null {
	if (reportedCost(usage)) return usage.cost as number;
	const prompt = usage.prompt_tokens || 0;
	const completion = usage.completion_tokens || 0;
	return prices ? prompt * prices.prompt + completion * prices.completion : null;
}

/** A saved count, or null when there is none or it doesn't parse. */
export function decodeUsage(value: unknown): SessionUsage | null {
	if (!value || typeof value !== 'object') return null;
	const u = value as Partial<SessionUsage>;
	const count = (n: unknown) => (typeof n === 'number' && Number.isFinite(n) && n >= 0 ? n : null);
	const prompt = count(u.promptTokens);
	const completion = count(u.completionTokens);
	const calls = count(u.calls);
	if (prompt === null || completion === null || calls === null) return null;
	return {
		promptTokens: prompt,
		completionTokens: completion,
		calls,
		costUsd: count(u.costUsd),
		estimated: u.estimated === true,
		// Absent in a count saved before sub-agents were counted.
		subagentTokens: count(u.subagentTokens) ?? 0,
		subagentCalls: count(u.subagentCalls) ?? 0
	};
}

/** `$0.04`, `$12.30`; under a cent shows as `<$0.01`. */
export function formatCost(usd: number): string {
	if (usd > 0 && usd < 0.01) return '<$0.01';
	return `$${usd.toFixed(2)}`;
}

/**
 * The prices for `modelId` in the OpenRouter catalogue, or null when it is
 * not there or its prices don't parse.
 */
export function catalogPrices(
	catalog: { id: string; pricing: { prompt: string; completion: string } }[] | null,
	modelId: string
): TokenPrices | null {
	const entry = catalog?.find((m) => m.id === modelId);
	if (!entry) return null;
	const prompt = Number(entry.pricing.prompt);
	const completion = Number(entry.pricing.completion);
	if (!Number.isFinite(prompt) || !Number.isFinite(completion)) return null;
	return { prompt, completion };
}

/** `stored` with what `local` counted since `base`, which both started from. */
export function mergeUsage(
	base: SessionUsage | null | undefined,
	local: SessionUsage | null | undefined,
	stored: SessionUsage | null | undefined
): SessionUsage {
	const from = base ?? emptyUsage();
	const mine = local ?? from;
	const total = stored ?? emptyUsage();
	const since = (a: number, b: number) => Math.max(0, a - b);
	const cost = since(mine.costUsd ?? 0, from.costUsd ?? 0);
	return {
		promptTokens: total.promptTokens + since(mine.promptTokens, from.promptTokens),
		completionTokens: total.completionTokens + since(mine.completionTokens, from.completionTokens),
		calls: total.calls + since(mine.calls, from.calls),
		costUsd: total.costUsd === null && mine.costUsd === null ? null : (total.costUsd ?? 0) + cost,
		estimated: total.estimated || mine.estimated,
		subagentTokens: total.subagentTokens + since(mine.subagentTokens, from.subagentTokens),
		subagentCalls: total.subagentCalls + since(mine.subagentCalls, from.subagentCalls)
	};
}
