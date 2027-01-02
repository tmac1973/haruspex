/**
 * What a skill needs set up (`metadata.haruspex-needs`), and whether it is.
 *
 * A skill whose need is off is left out of every turn, the `/` menu and
 * `/name`, so `/write-song` with no music backend is never offered rather
 * than failing at its first tool call. The gates are the ones the tools'
 * own schemas are offered by (`agent/tools/registry.ts`).
 *
 * An image skill also gets a note, when it loads, of what the image backend
 * can do now: the same line Settings → Image generation shows, so a skill that branches
 * on it ("only the bundled engine and ComfyUI extend") need not spend a tool
 * call finding out. With several image models, a line for each (`entryLine`),
 * in the order the tools use them.
 */

import type { SkillNeed } from '#lib/ipc/gen/SkillNeed.ts';
import type { ImageBackendKind } from '#lib/image/types.ts';
import { getSettings } from '#lib/stores/settings.ts';
import { imageEntries } from '#lib/image/entries.ts';
import { videoToolsOn } from '#lib/video/binaries.ts';
import { videoEntries } from '#lib/videogen/entries.ts';
import { model3dStores } from '#lib/model3d/entries.ts';
import { musicOn } from '#lib/music/entries.ts';
import { leanOffers } from '#lib/agent/tools/_leanProfile.ts';

/** Why each need is unmet, in the words Settings uses. */
const UNMET: Record<SkillNeed, string> = {
	image: 'Needs an image backend: Settings → Image generation.',
	music: 'Needs a music backend: Settings → Music generation.',
	video: 'Needs the video tools on and ffmpeg, ffprobe and melt found: Settings → Video editing.',
	'video-gen': 'Needs a video model: Settings → Video generation.',
	'3d-gen': 'Needs a 3D model maker: Settings → 3D generation.'
};

/** The image backend as Settings → Image generation names it. */
const BACKEND_NAME: Record<ImageBackendKind, string> = {
	none: 'none',
	local: 'the bundled engine',
	comfyui: 'ComfyUI',
	lemonade: 'Lemonade',
	'llama-toolchest': 'llama-toolchest',
	openrouter: 'OpenRouter'
};

function met(need: SkillNeed): boolean {
	if (need === 'image') return imageEntries().length > 0;
	if (need === 'music') return musicOn();
	if (need === 'video-gen') return videoEntries().length > 0;
	if (need === '3d-gen') return model3dStores['3d'].enabled().length > 0;
	return videoToolsOn();
}

/** Why the skill can't run here, for Settings → Skills; null when it can. */
export function unmetNeed(needs: readonly SkillNeed[]): string | null {
	const missing = needs.find((n) => !met(n));
	return missing ? UNMET[missing] : null;
}

/** Why a skill is out in lean mode, for Settings → Skills. */
export const LEAN_UNMET = 'Off in lean mode: Settings → General → Lean mode.';

/**
 * Lean mode is on and the skill names a tool it doesn't offer
 * (`metadata.haruspex-tools`), such as `write-song`'s `generate_music`. A
 * skill that names none is left in: nothing says it can't run. Core leaves the
 * same ones out of a turn (`TurnSkills` in its `tools/turn_skills.rs`).
 */
export function leanBlocks(tools: readonly string[]): boolean {
	const s = getSettings();
	return s.leanMode && tools.some((t) => !leanOffers(t, s.leanFileWrites));
}

/**
 * Why a Chat turn can't use the skill, or null when it can: lean mode first,
 * then what it needs set up.
 */
export function unmetFor(skill: {
	needs: readonly SkillNeed[];
	tools: readonly string[];
}): string | null {
	return leanBlocks(skill.tools) ? LEAN_UNMET : unmetNeed(skill.needs);
}

/** What a list of image models is told to do with it, after its lines. */
export const MODELS_NOTE =
	'These are the image models in Settings → Image generation, in the order the tools use them; the user ' +
	'can add another there. Pass `model` only when the user names one.';

/**
 * Lines to put after a loaded skill's instructions: what the image backend
 * can do now, and the upscalers that are on. Empty for a skill that needs no
 * image backend, or when the backend can't say.
 */
export async function needsNotes(needs: readonly SkillNeed[]): Promise<string[]> {
	if (!needs.includes('image') || !met('image')) return [];
	const entries = imageEntries();
	// Loaded here, not at the top: the skills client is imported by every
	// tab, and the image modules are only wanted when an image skill loads.
	const { upscalersLine } = await import('#lib/image/modelsPrompt.ts');
	const ups = upscalersLine();
	const upscalers = ups ? [ups] : [];
	if (entries.length > 1) {
		const { entryLine } = await import('#lib/image/capabilityLine.ts');
		return [...entries.map(entryLine), ...upscalers, MODELS_NOTE];
	}
	try {
		const [{ resolveImageBackend }, { capabilityLine }] = await Promise.all([
			import('#lib/image/index.ts'),
			import('#lib/image/capabilityLine.ts')
		]);
		const backend = resolveImageBackend();
		const line = capabilityLine(await backend.capabilities(), backend.kind);
		const how = line.howTo ? ` ${line.howTo}` : '';
		return [
			`The image backend, ${BACKEND_NAME[backend.kind]} (Settings → Image generation). ${line.text}${how}`,
			...upscalers
		];
	} catch (e) {
		console.warn('Could not read the image backend for a skill', e);
		return [];
	}
}
