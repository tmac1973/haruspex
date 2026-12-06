/**
 * The audit job's default instructions, shown (and overridable) in its
 * editor. Core's runner builds the sample and verify prompts from them.
 */

/**
 * Default per-sample investigation instructions, appended after the user's
 * audit prompt. Exposed (and overridable) per job; load-bearing parts (call
 * submit_findings, don't write files) are also enforced by the loop's
 * forced-final-tool, so an edited version can't break capture.
 */
export const DEFAULT_SAMPLE_INSTRUCTIONS =
	'Investigate using the read-only tools available to you. Be efficient — you do ' +
	'not need to read every file; once you have enough evidence, stop and report. ' +
	'When you are done, report EVERY finding by calling the submit_findings tool ' +
	'exactly once with all findings. Anchor each finding to a concrete file and ' +
	'line/range. Reporting findings is ONLY done by calling submit_findings — a ' +
	'written summary will be discarded. Do not write any files.';

/**
 * Default verification rubric, shown after the finding-under-review block.
 * Overridable per job; submit_verdict is force-called regardless, so an edit
 * affects verdict QUALITY, not whether a verdict is captured.
 */
export const DEFAULT_VERIFY_INSTRUCTIONS =
	'Rigorously verify the finding above against the ACTUAL source using the read-only ' +
	'tools, then call submit_verdict.\n\n' +
	'Read EVERY site the claim refers to — the primary location AND any other sites it ' +
	'names — before deciding. The cited line numbers may be off; locate the real code by ' +
	'name/content rather than trusting them. Then:\n' +
	'- CONFIRM if the specific relationship the claim asserts genuinely holds in the ' +
	'source, not merely that related or similar-looking code exists. For a duplication ' +
	'claim, the cited sites must contain substantially the SAME logic (copy-pasted or ' +
	'near-identical), such that changing one would force the same change in the other. ' +
	'Shared names, matching signatures, the same return type, or a similar general purpose ' +
	'are NOT duplication on their own — if the actual logic differs, REFUTE. But a wrong or ' +
	'imprecise line number is NOT grounds to refute: if the code is real, confirm it and ' +
	'report its true location.\n' +
	'- REFUTE only if the described code/relationship does not actually exist anywhere, or ' +
	'is superficial and does not hold.\n' +
	'- Use UNCERTAIN only when the tools genuinely cannot settle it.\n' +
	'\nThe finding may also propose a fix (e.g. "extract a helper named X"). That proposal ' +
	'is NOT part of the claim — never refute because a suggested helper, function, or ' +
	'abstraction does not already exist; judge only whether the issue itself is present.\n' +
	'\nIn submit_verdict, set "location" to the actual file and line range where the code ' +
	"lives (corrected if the finding's was wrong). Default to refuted when the evidence is " +
	'weak — a wrong "confirmed" is worse than a wrong "refuted". Only confirm what you have ' +
	'concretely checked in the source.';
