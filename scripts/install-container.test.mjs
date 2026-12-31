// install-container.sh writes its own compose.yaml and AppArmor profile, so
// a curl'd script needs nothing else. These keep its copies the same as the
// ones in the repository that docs/server.md points people at.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { networkInterfaces, tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

const packaging = 'src-tauri/crates/haruspex-server/packaging';
const script = join(packaging, 'install-container.sh');

/** The lines that mean something: no comments, no blank lines. */
const body = (text) =>
	text
		.split('\n')
		.filter((l) => l.trim() !== '' && !l.trim().startsWith('#'))
		.join('\n');

function written(...args) {
	const dir = mkdtempSync(join(tmpdir(), 'haruspex-install-container-'));
	try {
		execFileSync(
			'bash',
			[script, '--files-only', '--yes', '--dir', dir, '--hostname', 'x', ...args],
			{ stdio: ['ignore', 'ignore', 'pipe'] }
		);
		return {
			compose: readFileSync(join(dir, 'compose.yaml'), 'utf8'),
			env: readFileSync(join(dir, '.env'), 'utf8')
		};
	} finally {
		rmSync(dir, { recursive: true, force: true });
	}
}

test("Docker with an AMD or Intel GPU writes the repository's compose.yaml", () => {
	const { compose } = written('--engine', 'docker', '--gpu', 'dri');
	// An AppArmor or SELinux host adds a line; CI's runner may be either.
	const trimmed = compose
		.replace(/^\s+- apparmor=haruspex-container\n/m, '')
		.replace(/^\s+- label=type:container_engine_t\n/m, '')
		.replaceAll(':/var/lib/haruspex-server:z', ':/var/lib/haruspex-server')
		.replaceAll(':/srv/haruspex:z', ':/srv/haruspex');
	assert.doesNotMatch(compose, /extra_hosts/);
	assert.equal(body(trimmed), body(readFileSync(join(packaging, 'compose.yaml'), 'utf8')));
});

test('Podman swaps the sandbox options, and no GPU drops the devices', () => {
	const { compose, env } = written('--engine', 'podman', '--gpu', 'none');
	assert.match(compose, /- unmask=ALL/);
	assert.doesNotMatch(compose, /seccomp=unconfined|devices:|group_add:/);
	assert.doesNotMatch(env, /RENDER_GID/);
	// Relabelled folders and the type that may mount: both or neither.
	assert.equal(/:z$/m.test(compose), /- label=type:container_engine_t/.test(compose));
});

test('App Toolchest on this computer is found on the host under its own name', () => {
	const { compose, env } = written(
		...['--engine', 'podman', '--gpu', 'none'],
		...['--app-toolchest', 'https://box.lan:8443/apps']
	);
	assert.match(compose, /extra_hosts:\n\s+- 'box\.lan:host-gateway'\n\s+ports:/);
	assert.match(env, /^HARUSPEX_APP_TOOLCHEST=https:\/\/box\.lan:8443$/m);
	for (const bad of ['http://localhost:8080', "https://a'b"])
		assert.throws(() => written('--app-toolchest', bad));
});

test('an App Toolchest at an IP address gets no host entry', () => {
	// Another computer's: the container gets there by itself.
	const { compose } = written(
		...['--engine', 'podman', '--gpu', 'none'],
		...['--app-toolchest', 'https://192.0.2.10:8443']
	);
	assert.doesNotMatch(compose, /extra_hosts|network_mode/);
});

const own = Object.values(networkInterfaces())
	.flat()
	.find((a) => a.family === 'IPv4' && !a.internal)?.address;

test(
	"under rootless Podman, this computer's own address needs another one for the container",
	{ skip: !own || process.getuid() === 0 },
	() => {
		const at = (engine) =>
			written('--engine', engine, '--gpu', 'none', '--app-toolchest', `https://${own}:8443`)
				.compose;
		assert.match(at('podman'), /network_mode: 'pasta:-a,10\.0\.2\.100,-n,24,-g,10\.0\.2\.2'/);
		assert.doesNotMatch(at('podman'), /extra_hosts/);
		assert.doesNotMatch(at('docker'), /extra_hosts|network_mode/);
	}
);

test('its AppArmor profile is the repository one', () => {
	const text = readFileSync(script, 'utf8');
	const inline = text.match(/haruspex-container >\/dev\/null <<'EOF'\n([\s\S]*?)\nEOF\n/);
	assert.ok(inline, 'the profile heredoc is in the script');
	assert.equal(
		body(inline[1]),
		body(readFileSync(join(packaging, 'apparmor-haruspex-container'), 'utf8'))
	);
});
