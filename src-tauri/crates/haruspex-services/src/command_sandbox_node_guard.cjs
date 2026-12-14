'use strict';
// Loaded into every Node a sandboxed Windows command starts (NODE_OPTIONS
// --require, set by command_sandbox.rs). libuv before 1.53 names a child's
// stdio pipes \\?\pipe\uv\..., which an AppContainer may not create, and it
// takes the refusal for a name clash and retries forever on a full core
// (libuv/libuv#5181, #1763). A child whose stdio has no pipe starts fine, so
// only those spawns are stopped, at once and with a reason, instead of
// spinning until the command's time limit.
(function () {
	const [major, minor] = String(process.versions.uv || '0.0')
		.split('.')
		.map(Number);
	if (major > 1 || (major === 1 && minor >= 53)) {
		return;
	}
	const cp = require('child_process');

	const piped = (stdio) => {
		if (stdio == null) {
			return true;
		}
		if (typeof stdio === 'string') {
			return stdio === 'pipe' || stdio === 'overlapped';
		}
		if (!Array.isArray(stdio)) {
			return true;
		}
		for (let i = 0; i < Math.max(3, stdio.length); i++) {
			const s = stdio[i];
			if (s == null ? i < 3 : s === 'pipe' || s === 'overlapped' || s === 'ipc') {
				return true;
			}
		}
		return false;
	};

	const refuse = () => {
		const err = new Error(
			`Node ${process.version} (libuv ${process.versions.uv}) can't start a child process ` +
				"with piped stdio inside Haruspex's Windows sandbox: it would hang. " +
				'A Node release with libuv 1.53 or later fixes this. ' +
				"A child with stdio 'inherit' or 'ignore' works."
		);
		err.code = 'EHARUSPEXSANDBOXPIPE';
		return err;
	};

	// spawn, exec, execFile and fork all come through here, with the
	// caller's own stdio (fork's carries 'ipc').
	const spawn = cp.ChildProcess.prototype.spawn;
	cp.ChildProcess.prototype.spawn = function (options) {
		if (piped(options && options.stdio)) {
			throw refuse();
		}
		return spawn.apply(this, arguments);
	};

	// The sync ones call each other through the module's own bindings, so
	// each is wrapped. Their options follow an optional argument list.
	const options = (args) => {
		const rest = args.slice(1);
		const last = Array.isArray(rest[0]) ? rest[1] : rest[0];
		return last && typeof last === 'object' ? last : {};
	};
	for (const name of ['spawnSync', 'execSync', 'execFileSync']) {
		const original = cp[name];
		cp[name] = function (...args) {
			if (piped(options(args).stdio)) {
				throw refuse();
			}
			return original.apply(this, args);
		};
	}
	// ES modules that import child_process see the wrapped ones too.
	require('module').syncBuiltinESMExports();
})();
