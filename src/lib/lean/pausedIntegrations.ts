/**
 * What lean mode pauses that the user set up: each integration whose tools
 * a full Chat turn would offer, by the name Settings lists it under. Lean
 * mode leaves their settings and processes alone; the model just isn't
 * offered their tools (see `_leanProfile.ts`).
 */
import { videoEntries } from '#lib/videogen/entries.ts';
import { musicOn } from '#lib/music/entries.ts';
import {
	getSettings,
	hasEnabledCalendarAccount,
	hasEnabledContactsAccount,
	hasEnabledEmailAccount,
	startableMcpServers
} from '#lib/stores/settings.ts';
import { imageEntries } from '#lib/image/entries.ts';

export function pausedIntegrations(): string[] {
	const s = getSettings();
	return [
		...(hasEnabledEmailAccount() ? ['Email'] : []),
		...(hasEnabledCalendarAccount() ? ['Calendar'] : []),
		...(hasEnabledContactsAccount() ? ['Contacts'] : []),
		...(s.screenCaptureEnabled ? ['Screen capture'] : []),
		...(imageEntries().length > 0 ? ['Image generation'] : []),
		...(musicOn() ? ['Music generation'] : []),
		...(videoEntries().length > 0 ? ['Video generation'] : []),
		...(s.sandboxEnabled ? ['Python sandbox'] : []),
		...startableMcpServers().map((m) => `MCP: ${m.label}`)
	];
}
