import type { ToolDefinition } from '#lib/api.ts';
import type { ToolRegistration } from '#lib/agent/tools/types.ts';
import { imageEntries } from '#lib/image/entries.ts';
import { videoEntries } from '#lib/videogen/entries.ts';
import {
	hasEnabledEmailAccount,
	hasSendableEmailAccount,
	hasEnabledCalendarAccount,
	hasEnabledContactsAccount,
	getSettings
} from '#lib/stores/settings.ts';
import { allowedMcpServerIds, isMcpToolEnabled } from '#lib/agent/tools/_mcpNames.ts';
import { memoryActive } from '#lib/stores/memory.svelte.ts';
import {
	CODE_TAB_DESCRIPTIONS,
	type DescriptionOverride
} from '#lib/agent/tools/_codeTabProfile.ts';
import { leanOffers } from '#lib/agent/tools/_leanProfile.ts';
import { videoToolsOn } from '#lib/video/binaries.ts';
import { sessionHelpers } from '#lib/helpers/registry.ts';
import { camerasUsable } from '#lib/agent/tools/_cameraGate.ts';
import { allTools } from '#lib/agent/tools/registry/store.ts';
import {
	IMAGE_TOOLS,
	SAVING_TOOLS,
	SONG_TOOLS,
	feedbackOn,
	isCodeTab,
	isLeanTurn,
	notebooksOn,
	sandboxOn,
	shouldIncludeTool,
	subtaskExcludes,
	type ToolFilterOpts,
	type ToolSchemaOpts
} from '#lib/agent/tools/registry/policy.ts';

/** The schemas this turn sends: today, every tool it is offered. */
export function getToolSchemas(opts: ToolSchemaOpts): ToolDefinition[] {
	return offeredSchemas(opts);
}

function allowlistedSchemas(opts: ToolSchemaOpts): ToolDefinition[] {
	const allow = new Set(opts.toolAllowlist);
	const subtaskHelpers = new Set(opts.subtaskHelpers);
	const schemas: ToolDefinition[] = [];
	for (const reg of allTools()) {
		const name = reg.schema.function.name;
		if (opts.subtask && subtaskExcludes(reg, subtaskHelpers)) continue;
		if (reg.category === 'harness-feedback') {
			const doesWork = [...allow].some((n) => n !== name && !n.startsWith('submit_'));
			if (opts.harnessFeedback && feedbackOn() && (doesWork || allow.has(name))) {
				schemas.push(reg.schema);
			}
			continue;
		}
		if (reg.category === 'mcp' && !isMcpToolEnabled(name)) continue;
		if (
			allow.has(name) &&
			name !== 'email_compose' &&
			reg.category !== 'skills-write' &&
			reg.category !== 'tools-load'
		) {
			schemas.push(reg.schema);
		}
	}
	return schemas;
}

function buildModeFlags(opts: ToolSchemaOpts) {
	return {
		hasWorkingDir: opts.hasWorkingDir,
		interactive: Boolean(opts.interactive),
		deepResearch: Boolean(opts.deepResearch),
		visionSupported: opts.visionSupported ?? true,
		shellMode: Boolean(opts.shellMode),
		codeMode: Boolean(opts.codeMode),
		codeReadOnly: Boolean(opts.codeReadOnly),
		codeRemote: Boolean(opts.codeRemote),
		subtask: Boolean(opts.subtask)
	};
}

function buildFilterOpts(opts: ToolSchemaOpts): ToolFilterOpts {
	const mode = buildModeFlags(opts);
	const s = getSettings();
	return {
		...mode,
		helpers: new Set(sessionHelpers(opts.codeHelpers).map((h) => h.id)),
		helperConfig: opts.codeHelperConfig ?? null,
		mcpServers: allowedMcpServerIds({
			interactive: mode.interactive,
			codeMode: mode.codeMode,
			shellMode: mode.shellMode,
			subtask: mode.subtask,
			codeMcpServers: opts.codeMcpServers
		}),
		subtaskHelpers: new Set(opts.subtaskHelpers),
		hasEmail: hasEnabledEmailAccount(),
		hasCalendar: hasEnabledCalendarAccount(),
		hasContacts: hasEnabledContactsAccount(),
		screenCapture: s.screenCaptureEnabled,
		cameras: mode.interactive && !mode.codeMode && !mode.shellMode && camerasUsable(opts.backend),
		imageGeneration: mode.interactive && imageEntries().length > 0,
		musicGeneration: mode.interactive && s.musicBackendKind !== 'none',
		videoGeneration: mode.interactive && videoEntries().length > 0,
		videoTools: mode.interactive && opts.hasWorkingDir && videoToolsOn(),
		sendableEmail: mode.interactive && hasSendableEmailAccount(),
		sandboxEnabled: sandboxOn(),
		memoryWritable: memoryActive(),
		taskOwner: opts.taskOwner,
		lean: s.leanMode,
		notebooks: notebooksOn(),
		leanFileWrites: s.leanFileWrites
	};
}

/**
 * Every tool this turn may use, after the mode, settings and allowlist
 * filters. Deferred loading divides this set and never widens it.
 */
export function offeredSchemas(opts: ToolSchemaOpts): ToolDefinition[] {
	if (opts.toolAllowlist) return allowlistedSchemas(opts);
	const filter = buildFilterOpts(opts);
	const schemas: ToolDefinition[] = [];
	for (const reg of allTools()) {
		const schema = schemaFor(reg, filter, opts);
		if (schema) schemas.push(schema);
	}
	return schemas;
}

function skillsWriteSchema(
	reg: ToolRegistration,
	filter: ToolFilterOpts,
	opts: ToolSchemaOpts
): ToolDefinition | null {
	if (!opts.hasSkills || !filter.interactive || filter.codeReadOnly || filter.subtask) return null;
	if (reg.schema.function.name === 'write_agents_md') {
		return filter.codeMode ? reg.schema : null;
	}
	return filter.codeMode ? reg.schema : withoutWhere(reg.schema);
}

function specialCategorySchema(
	reg: ToolRegistration,
	filter: ToolFilterOpts,
	opts: ToolSchemaOpts
): ToolDefinition | null | undefined {
	if (reg.category === 'tools-load') return null;
	if (reg.category === 'guide') return filter.interactive && !filter.subtask ? reg.schema : null;
	if (reg.category === 'harness-feedback') return feedbackOn() ? reg.schema : null;
	if (reg.category === 'recall') return reg.schema;
	if (reg.category === 'skills-write') return skillsWriteSchema(reg, filter, opts);
	if (reg.category === 'skills') {
		const names =
			reg.schema.function.name === 'read_skill_file' ? opts.skillFileNames : opts.skillNames;
		return names?.length ? withSkillEnum(reg.schema, names) : null;
	}
	return undefined;
}

function shapeIncludedSchema(
	schema: ToolDefinition,
	name: string,
	filter: ToolFilterOpts
): ToolDefinition {
	const canSave = filter.codeMode ? !filter.codeReadOnly : filter.hasWorkingDir;
	const stripWrite = SAVING_TOOLS.has(name) && !canSave;
	let out = stripWrite ? withoutProjectWrite(schema) : schema;
	const backgroundable = IMAGE_TOOLS.has(name) || SONG_TOOLS.has(name);
	if (backgroundable && !(filter.taskOwner && filter.interactive && !filter.shellMode)) {
		out = withoutParams(out, ['background']);
	}
	return stripWrite ? out : profileSchema(out, filter);
}

function schemaFor(
	reg: ToolRegistration,
	filter: ToolFilterOpts,
	opts: ToolSchemaOpts
): ToolDefinition | null {
	if (isLeanTurn(filter) && !leanOffers(reg.schema.function.name, filter.leanFileWrites)) {
		return null;
	}
	const special = specialCategorySchema(reg, filter, opts);
	if (special !== undefined) return special;
	if (!shouldIncludeTool(reg, filter)) return null;
	const live = reg.liveSchema ? reg.liveSchema(reg.schema, opts) : reg.schema;
	return live ? shapeIncludedSchema(live, reg.schema.function.name, filter) : null;
}

function profileSchema(schema: ToolDefinition, filter: ToolFilterOpts): ToolDefinition {
	if (schema.function.name === 'delegate') return delegateSchema(schema, filter);
	const override = isCodeTab(filter) ? CODE_TAB_DESCRIPTIONS[schema.function.name] : undefined;
	return override ? withDescription(schema, override) : schema;
}

function delegateSchema(schema: ToolDefinition, filter: ToolFilterOpts): ToolDefinition {
	if (getSettings().codeSubtasks === 'write' && !filter.codeReadOnly) return schema;
	const params = schema.function.parameters as {
		properties: Record<string, Record<string, unknown>>;
	};
	return {
		...schema,
		function: {
			...schema.function,
			parameters: {
				...params,
				properties: {
					...params.properties,
					mode: {
						type: 'string',
						enum: ['read'],
						description: 'read: the subtask reads and searches the project only.'
					}
				}
			}
		}
	};
}

function withDescription(schema: ToolDefinition, override: DescriptionOverride): ToolDefinition {
	const params = schema.function.parameters as {
		properties: Record<string, Record<string, unknown>>;
	};
	const properties = { ...params.properties };
	for (const [name, description] of Object.entries(override.params ?? {})) {
		if (properties[name]) properties[name] = { ...properties[name], description };
	}
	return {
		...schema,
		function: {
			...schema.function,
			description: override.description,
			parameters: { ...params, properties }
		}
	};
}

function withoutProjectWrite(schema: ToolDefinition): ToolDefinition {
	const stripped = withoutParams(schema, ['path', 'overwrite']);
	const params = stripped.function.parameters as { properties: Record<string, unknown> };
	const properties = { ...params.properties };
	for (const [name, prop] of Object.entries(properties)) {
		const items = (prop as { items?: { properties?: Record<string, unknown> } }).items;
		if (!items?.properties || !('path' in items.properties)) continue;
		const itemProps = { ...items.properties };
		delete itemProps.path;
		properties[name] = { ...(prop as object), items: { ...items, properties: itemProps } };
	}
	return {
		...stripped,
		function: { ...stripped.function, parameters: { ...params, properties } }
	};
}

function withoutParams(schema: ToolDefinition, names: string[]): ToolDefinition {
	const params = schema.function.parameters as { properties: Record<string, unknown> };
	const properties = { ...params.properties };
	for (const name of names) delete properties[name];
	return {
		...schema,
		function: { ...schema.function, parameters: { ...params, properties } }
	};
}

function withoutWhere(schema: ToolDefinition): ToolDefinition {
	const params = schema.function.parameters as { properties: Record<string, unknown> };
	if (!('where' in params.properties)) return schema;
	const properties = { ...params.properties };
	delete properties.where;
	return {
		...schema,
		function: { ...schema.function, parameters: { ...params, properties } }
	};
}

function withSkillEnum(schema: ToolDefinition, names: string[]): ToolDefinition {
	const params = schema.function.parameters as {
		properties: Record<string, Record<string, unknown>>;
	};
	return {
		...schema,
		function: {
			...schema.function,
			parameters: {
				...params,
				properties: { ...params.properties, name: { ...params.properties.name, enum: names } }
			}
		}
	};
}
