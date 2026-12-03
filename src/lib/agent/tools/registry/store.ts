import type { ToolRegistration } from '#lib/agent/tools/types.ts';

export type ArgsMap = (args: Record<string, unknown>) => Record<string, unknown>;

const tools = new Map<string, ToolRegistration>();

/** Retired tool names, each routed to the tool that replaced it. Never offered. */
const aliases = new Map<string, { target: string; args: ArgsMap }>();

export function registerTool(reg: ToolRegistration): void {
	tools.set(reg.schema.function.name, reg);
}

/**
 * Route calls to a retired tool name to `target`, with `args` rewriting the
 * call for it. A model keeps calling a name it saw in an old conversation or
 * learned elsewhere, and an alias costs no schema characters.
 */
export function registerToolAlias(alias: string, target: string, args: ArgsMap = (a) => a): void {
	aliases.set(alias, { target, args });
}

/**
 * Remove a tool. Only MCP tools are ever withdrawn — built-ins register once at
 * module load and stay — but the registry does not need to know that, so this
 * is the general operation rather than an MCP-shaped one.
 */
export function unregisterTool(name: string): void {
	tools.delete(name);
}

/** Look up a registered tool by exact name. */
export function getTool(name: string): ToolRegistration | undefined {
	return tools.get(name);
}

/** Iterate all registered tools in registration order. */
export function allTools(): IterableIterator<ToolRegistration> {
	return tools.values();
}

/** The tool a call runs and the arguments it runs with, following an alias. */
export function resolveCall(
	name: string,
	args: Record<string, unknown>
): { name: string; args: Record<string, unknown> } {
	const alias = tools.has(name) ? undefined : aliases.get(name);
	return alias ? { name: alias.target, args: alias.args(args) } : { name, args };
}

/** Whether the tool calls the model itself (`usesModel`). False for a name not registered. */
export function toolUsesModel(name: string): boolean {
	return tools.get(name)?.usesModel === true;
}

/** The category of a registered tool, or undefined for an unknown name. */
export function toolCategory(name: string): ToolRegistration['category'] | undefined {
	return tools.get(name)?.category;
}

/** Every registered tool's name, in registration order. */
export function registeredToolNames(): string[] {
	return [...tools.keys()];
}

function editDistance(a: string, b: string): number {
	if (Math.abs(a.length - b.length) > 3) return 99;
	const prev = new Array(b.length + 1).fill(0).map((_, i) => i);
	for (let i = 1; i <= a.length; i++) {
		let diag = prev[0];
		prev[0] = i;
		for (let j = 1; j <= b.length; j++) {
			const tmp = prev[j];
			prev[j] = Math.min(prev[j] + 1, prev[j - 1] + 1, diag + (a[i - 1] === b[j - 1] ? 0 : 1));
			diag = tmp;
		}
	}
	return prev[b.length];
}

/**
 * Closest registered tool name for a hallucinated one, so the model can
 * recover in one step instead of dead-ending on "Unknown tool".
 */
export function nearestToolName(name: string): string | null {
	let best: string | null = null;
	let bestDist = 4; // suggest only within edit distance 3
	for (const candidate of tools.keys()) {
		const d = editDistance(name, candidate);
		if (d < bestDist) {
			bestDist = d;
			best = candidate;
		}
	}
	if (best) return best;
	const lower = name.toLowerCase();
	for (const candidate of tools.keys()) {
		const cLower = candidate.toLowerCase();
		if (cLower.includes(lower) || lower.includes(cLower)) return candidate;
	}
	return null;
}
