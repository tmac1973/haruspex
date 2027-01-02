// install-container.sh writes its own compose.yaml and AppArmor profile, so
// a curl'd script needs nothing else. These keep its copies the same as the
// ones in the repository that docs/server.md points people at.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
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

const written = (...args) => writtenWith({}, ...args);

/** The files the script writes, with `commands` (name → shell lines) in place of the real ones. */
function writtenWith(commands, ...args) {
	const dir = mkdtempSync(join(tmpdir(), 'haruspex-install-container-'));
	const bin = mkdtempSync(join(tmpdir(), 'haruspex-install-container-bin-'));
	try {
		for (const [name, lines] of Object.entries(commands))
			writeFileSync(join(bin, name), `#!/bin/sh\n${lines}\n`, { mode: 0o755 });
		execFileSync(
			'bash',
			[script, '--files-only', '--yes', '--dir', dir, '--hostname', 'x', ...args],
			{
				stdio: ['ignore', 'ignore', 'pipe'],
				env: { ...process.env, PATH: `${bin}:${process.env.PATH}` }
			}
		);
		return {
			compose: readFileSync(join(dir, 'compose.yaml'), 'utf8'),
			env: readFileSync(join(dir, '.env'), 'utf8')
		};
	} finally {
		rmSync(dir, { recursive: true, force: true });
		rmSync(bin, { recursive: true, force: true });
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

/** A computer at 192.0.2.5 whose DNS has a wildcard for the apps of box.lan, leading to `app`. */
const withApps = (app, { uid = 1000, pasta = '--map-guest-addr ADDR' } = {}) => ({
	id: `echo ${uid}`,
	ip: "echo '2: eth0    inet 192.0.2.5/24 brd 192.0.2.255 scope global eth0'",
	getent: app
		? `case "$2" in *-preview.box.lan) echo '${app}  STREAM' ;; *) exit 2 ;; esac`
		: 'exit 2',
	podman: pasta === null ? 'exit 1' : 'echo fake-pasta',
	'fake-pasta': `echo '${pasta}'`
});
const box = (commands, engine = 'podman') =>
	writtenWith(
		commands,
		...['--engine', engine, '--gpu', 'none', '--app-toolchest', 'https://box.lan:8443']
	).compose;

test('apps with names of their own on this computer need another address for the container', () => {
	const compose = box(withApps('192.0.2.5'));
	assert.match(
		compose,
		/network_mode: 'pasta:-4,-a,10\.0\.2\.100,-n,24,-g,10\.0\.2\.2,--map-guest-addr,none'/
	);
	// Its own name may be the container's too, so the host entry stays.
	assert.match(compose, /extra_hosts:\n\s+- 'box\.lan:host-gateway'/);
	assert.match(compose, /ports:\n\s+- '\$\{HARUSPEX_PORT:-8788\}:8788'/);
});

test("under rootless Podman, this computer's own address needs another one for the container", () => {
	const at = (engine, options) =>
		writtenWith(
			withApps('', options),
			...['--engine', engine, '--gpu', 'none', '--app-toolchest', 'https://192.0.2.5:8443']
		).compose;
	const network = 'pasta:-4,-a,10.0.2.100,-n,24,-g,10.0.2.2';
	assert.ok(at('podman').includes(`network_mode: '${network},--map-guest-addr,none'`));
	assert.ok(at('podman', { pasta: '--map-gw' }).includes(`network_mode: '${network}'`));
	assert.ok(at('podman', { pasta: null }).includes(`network_mode: '${network}'`));
	assert.doesNotMatch(at('podman'), /extra_hosts/);
	for (const other of [at('docker'), at('podman', { uid: 0 })])
		assert.doesNotMatch(other, /extra_hosts|network_mode/);
});

test('an older pasta gets no option it would refuse', () => {
	assert.match(
		box(withApps('192.0.2.5', { pasta: '--map-gw' })),
		/network_mode: 'pasta:-4,-a,10\.0\.2\.100,-n,24,-g,10\.0\.2\.2'/
	);
});

test('the network stays the default where the apps need nothing else', () => {
	for (const [why, commands, engine] of [
		['a port for each app', withApps('')],
		['App Toolchest on another computer', withApps('192.0.2.50')],
		['a wildcard for this computer only', withApps('127.0.0.1')],
		['rootful Podman', withApps('192.0.2.5', { uid: 0 })],
		['no pasta', withApps('192.0.2.5', { pasta: null })],
		['Docker', withApps('192.0.2.5'), 'docker']
	]) {
		const compose = box(commands, engine);
		assert.doesNotMatch(compose, /network_mode/, why);
		assert.match(compose, /- 'box\.lan:host-gateway'/, why);
	}
});

test('its AppArmor profile is the repository one', () => {
	const text = readFileSync(script, 'utf8');
	const inline = text.match(/haruspex-container >\/dev\/null <<'EOF'\n([\s\S]*?)\nEOF\n/);
	assert.ok(inline, 'the profile heredoc is in the script');
	assert.equal(
		body(inline[1]),
		body(readFileSync(join(packaging, 'apparmor-haruspex-container'), 'utf8'))
	);
});
