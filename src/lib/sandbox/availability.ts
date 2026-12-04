/**
 * Whether Python turned out to be unable to run on this computer.
 *
 * Python runs in `haruspex-core`, on the host, in the OS sandbox. When core
 * reports that it cannot run at all (no runtime, or a sandbox the system
 * refuses to start), the sandbox tools stop being offered (see the registry):
 * a model told about a problem it can't fix only tried again, and in a live
 * job twice (#687).
 */

/** What the model is told: nothing it can fix, so do without. */
export const PYTHON_UNAVAILABLE =
	"Python can't run on this computer, and that can't be fixed from here. Do this without Python.";

/**
 * The starts of core's errors for Python that cannot run at all, as opposed to
 * code that failed (`tools/native/python.rs`, `command_sandbox.rs`).
 */
const CANNOT_RUN = ['Python runtime unavailable', "Python's sandbox can't start"];

let runtimeMissing = false;

export function noteRuntimeMissing(): void {
	runtimeMissing = true;
}

export function pythonRuntimeMissing(): boolean {
	return runtimeMissing;
}

/** Note a failed run whose error says Python cannot run here at all. */
export function noteRunError(error: string): void {
	if (CANNOT_RUN.some((start) => error.includes(start))) noteRuntimeMissing();
}
