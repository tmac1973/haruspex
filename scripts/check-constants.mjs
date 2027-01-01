#!/usr/bin/env node
/**
 * Hand-synced constants drift guard.
 *
 * The sidecar ports and loopback host exist on both sides of the IPC
 * boundary with no codegen: `src/lib/ports.ts` (TS) must match the
 * `ports` module + `LOOPBACK` const in `src-tauri/crates/haruspex-services/src/sidecar_util.rs`
 * (Rust). This script parses both and fails on any mismatch, so a port
 * change that touches only one side breaks CI instead of a user.
 *
 * Also covered: the sd-server pin, in `scripts/fetch-sdcpp.sh` and in
 * `docs/image-generation.md`.
 *
 * And the job types haruspex-core runs: `RUST_OWNED_JOB_TYPES` is written
 * once in Rust and once in TypeScript, and the two lists must name the same
 * types.
 *
 * And which settings section each setting is saved in. The page
 * splits a settings change into sections with `KEY_TO_SECTION`
 * (`src/lib/stores/settings/sqliteSync.ts`), and Rust finds a setting with
 * `section_for_app_key` (`haruspex-core/src/settings/sections.rs`). A key
 * the two place differently is saved in one section and read from another,
 * so Rust sees the default for ever.
 *
 * And how quiet a microphone that sends no sound is: Rust decides it for the
 * window's microphone and for a spoken conversation, and the page for its own
 * push-to-talk and for the frames it sends to the host.
 *
 * And lean mode's tools: core holds a Chat turn to them, and the window
 * holds the tools it hosts for that turn to the same lists.
 *
 * Deliberately NOT covered: context-size defaults — server/mod.rs
 * documents that the user-facing default lives in TS and the Rust side
 * requires the parameter, so there is nothing to drift.
 *
 * Usage:  node scripts/check-constants.mjs
 */
import { readFileSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');

function extract(source, regex, label, file) {
	const m = source.match(regex);
	if (!m) {
		console.error(`check-constants: could not find ${label} in ${file}`);
		process.exit(1);
	}
	return m[1];
}

/** The quoted names in a list literal's body, sorted, as one comparable string. */
function quotedList(body) {
	return [...body.matchAll(/['"]([a-z_]+)['"]/g)]
		.map((m) => m[1])
		.sort()
		.join(', ');
}

const jobTypesTs = 'src/lib/agent/jobs/rustBridge.ts';
const jobTypesRs = 'src-tauri/crates/haruspex-core/src/jobs/pipelines/mod.rs';

const leanTs = 'src/lib/agent/tools/_leanProfile.ts';
const leanRs = 'src-tauri/crates/haruspex-core/src/tools/lean.rs';

const silenceRs = 'src-tauri/crates/haruspex-services/src/voice/silence.rs';
const noSoundRs = extract(
	readFileSync(join(root, silenceRs), 'utf8'),
	/const NO_SOUND: f32 = ([\de.-]+);/,
	'NO_SOUND',
	silenceRs
);

const sdcpp = readFileSync(join(root, 'scripts/fetch-sdcpp.sh'), 'utf8');
const sdcppDoc = readFileSync(join(root, 'docs/image-generation.md'), 'utf8');

const ts = readFileSync(join(root, 'src/lib/ports.ts'), 'utf8');
const rs = readFileSync(
	join(root, 'src-tauri/crates/haruspex-services/src/sidecar_util.rs'),
	'utf8'
);

const pairs = [
	{
		name: 'llama port',
		ts: extract(ts, /llama:\s*(\d+)/, 'PORTS.llama', 'ports.ts'),
		rs: extract(rs, /const LLAMA: u16 = (\d+);/, 'ports::LLAMA', 'sidecar_util.rs')
	},
	{
		name: 'whisper port',
		ts: extract(ts, /whisper:\s*(\d+)/, 'PORTS.whisper', 'ports.ts'),
		rs: extract(rs, /const WHISPER: u16 = (\d+);/, 'ports::WHISPER', 'sidecar_util.rs')
	},
	{
		name: 'tts port',
		ts: extract(ts, /tts:\s*(\d+)/, 'PORTS.tts', 'ports.ts'),
		rs: extract(rs, /const TTS: u16 = (\d+);/, 'ports::TTS', 'sidecar_util.rs')
	},
	{
		name: 'pocket port',
		ts: extract(ts, /pocket:\s*(\d+)/, 'PORTS.pocket', 'ports.ts'),
		rs: extract(rs, /const POCKET: u16 = (\d+);/, 'ports::POCKET', 'sidecar_util.rs')
	},
	{
		name: 'nano port',
		ts: extract(ts, /nano:\s*(\d+)/, 'PORTS.nano', 'ports.ts'),
		rs: extract(rs, /const NANO: u16 = (\d+);/, 'ports::NANO', 'sidecar_util.rs')
	},
	{
		// An unpinned sidecar is a reproducibility hole, and a pin recorded in
		// two places is a pin that drifts. The doc is what a human reads; the
		// script is what actually fetches.
		name: 'sd-server version',
		tsFile: 'scripts/fetch-sdcpp.sh',
		rsFile: 'docs/image-generation.md',
		ts: extract(sdcpp, /SDCPP_VERSION="([^"]+)"/, 'SDCPP_VERSION', 'fetch-sdcpp.sh'),
		rs: extract(
			sdcppDoc,
			/\| Pinned version \| `([^`]+)` \|/,
			'the pinned version row',
			'image-generation.md'
		)
	},
	{
		name: 'loopback host',
		ts: extract(ts, /LOOPBACK = '([^']+)'/, 'LOOPBACK', 'ports.ts'),
		rs: extract(rs, /const LOOPBACK: &str = "([^"]+)";/, 'LOOPBACK', 'sidecar_util.rs')
	},
	...['src/lib/audio/browserMic.ts', 'src/lib/audio/conversation/voiceWorklet.js'].map(
		(tsFile) => ({
			name: 'the level of no sound',
			tsFile,
			rsFile: silenceRs,
			ts: extract(
				readFileSync(join(root, tsFile), 'utf8'),
				/const NO_SOUND = ([\de.-]+);/,
				'NO_SOUND',
				tsFile
			),
			rs: noSoundRs
		})
	),
	...['LEAN_CHAT_TOOLS', 'LEAN_WRITE_TOOLS'].map((list) => ({
		name: `lean mode's ${list}`,
		tsFile: leanTs,
		rsFile: leanRs,
		ts: quotedList(
			extract(
				readFileSync(join(root, leanTs), 'utf8'),
				new RegExp(`${list}[^=]*= new Set\\(\\[([^\\]]*)\\]\\)`),
				list,
				leanTs
			)
		),
		rs: quotedList(
			extract(
				readFileSync(join(root, leanRs), 'utf8'),
				new RegExp(`${list}: &\\[&str\\] =\\s*&\\[([^\\]]*)\\]`),
				list,
				leanRs
			)
		)
	})),
	{
		// The job types haruspex-core runs. The window's runner skips them and
		// the core's refuses the rest, so a type in one list only would run
		// twice or not at all.
		name: 'Rust-owned job types',
		tsFile: jobTypesTs,
		rsFile: jobTypesRs,
		ts: quotedList(
			extract(
				readFileSync(join(root, jobTypesTs), 'utf8'),
				/RUST_OWNED_JOB_TYPES[^=]*= new Set\(\[([^\]]*)\]\)/,
				'RUST_OWNED_JOB_TYPES',
				jobTypesTs
			)
		),
		rs: quotedList(
			extract(
				readFileSync(join(root, jobTypesRs), 'utf8'),
				// rustfmt breaks after the `=` once the list is long.
				/pub const RUST_OWNED_JOB_TYPES: &\[&str\] =\s*&\[([^\]]*)\];/,
				'RUST_OWNED_JOB_TYPES',
				jobTypesRs
			)
		)
	}
];

/** `key → section` from the TypeScript `KEY_TO_SECTION` literal. */
function tsSettingsSections() {
	const file = 'src/lib/stores/settings/sqliteSync.ts';
	const body = extract(
		readFileSync(join(root, file), 'utf8'),
		/const KEY_TO_SECTION[^=]*=\s*\{([\s\S]*?)\n\};/,
		'KEY_TO_SECTION',
		file
	);
	return new Map([...body.matchAll(/^\s*(\w+):\s*'(\w+)',?\s*$/gm)].map((m) => [m[1], m[2]]));
}

/** `key → section` from the arms of Rust's `section_for_app_key`. */
function rustSettingsSections() {
	const file = 'src-tauri/crates/haruspex-core/src/settings/sections.rs';
	const body = extract(
		readFileSync(join(root, file), 'utf8'),
		/pub fn section_for_app_key[^{]*\{\s*match key \{([\s\S]*?)\n {4}\}\n\}/,
		'section_for_app_key',
		file
	);
	const sections = new Map();
	// Each arm is a run of quoted keys, then `=> SettingsSection::Name`, which
	// rustfmt wraps in braces when the keys fill the line.
	const arms = /((?:\s*\|?\s*"\w+")+)\s*=>\s*\{?\s*SettingsSection::(\w+)/g;
	for (const arm of body.matchAll(arms)) {
		for (const key of arm[1].matchAll(/"(\w+)"/g)) sections.set(key[1], arm[2].toLowerCase());
	}
	return sections;
}

/** Settings the two sides save in different sections; unlisted means `ui` on both. */
function settingsSectionDrift() {
	const ts = tsSettingsSections();
	const rust = rustSettingsSections();
	if (ts.size === 0 || rust.size === 0) {
		console.error('check-constants: could not read the settings section maps');
		process.exit(1);
	}
	return [...new Set([...ts.keys(), ...rust.keys()])]
		.map((key) => ({ key, ts: ts.get(key) ?? 'ui', rust: rust.get(key) ?? 'ui' }))
		.filter((entry) => entry.ts !== entry.rust);
}

const misplaced = settingsSectionDrift();
for (const { key, ts: tsSection, rust } of misplaced) {
	console.error(
		`check-constants: setting ${key} is saved in section "${tsSection}" by ` +
			`src/lib/stores/settings/sqliteSync.ts and read from "${rust}" by ` +
			`haruspex-core/src/settings/sections.rs`
	);
}

const drifted = pairs.filter((p) => p.ts !== p.rs);
if (drifted.length > 0) {
	for (const p of drifted) {
		// Named per pair: most of these are the TS/Rust port constants, but
		// not all, and a message pointing at the wrong file costs more time
		// than the drift it reports.
		console.error(
			`check-constants: ${p.name} drifted — ${p.tsFile ?? 'src/lib/ports.ts'} has ${p.ts}, ` +
				`${p.rsFile ?? 'src-tauri/crates/haruspex-services/src/sidecar_util.rs'} has ${p.rs}`
		);
	}
}
if (drifted.length > 0 || misplaced.length > 0) process.exit(1);

console.log(
	`check-constants: OK — ${pairs.length} hand-synced constants and the settings sections match`
);
