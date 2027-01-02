# haruspex-server

`haruspex-server` is Haruspex with no window. It builds the same core and
services as the desktop app (`src-tauri/crates/haruspex-server/`) and serves
the browser client over HTTPS, as Remote control does. Each release has a
Linux x86_64 tarball of it.

It can run the model itself, on its own GPU, or hand every request to an
inference server you already run (llama.cpp, vLLM, Ollama, LM Studio,
Lemonade) or a hosted one. See "Use your own inference server".

## Install from a release

To run the container image instead, skip the tarball and see "Install the
container with a script".

The tarball `haruspex-server-<version>-x86_64-unknown-linux-gnu.tar.gz`
holds the program, its sidecars and libraries, the web client (`build/`),
a systemd unit, an AppArmor profile and `install.sh`. It runs on Ubuntu
24.04, Debian 13, Fedora 41 or anything newer with glibc 2.39 or later.

```bash
sha256sum -c haruspex-server-*.tar.gz.sha256
tar -xzf haruspex-server-*.tar.gz
cd haruspex-server-*-x86_64-unknown-linux-gnu
sudo ./install.sh --pair laptop
# open the printed link, then Ctrl-C; the service starts after
```

`install.sh` installs the libraries the sidecars take from the system (with
apt on Debian and Ubuntu, dnf on Fedora and RHEL), copies the tarball to
`/opt/haruspex-server`, makes the `haruspex` user, `/var/lib/haruspex-server`
and `/srv/haruspex`, installs the systemd unit and, on Ubuntu, loads the
AppArmor profile. Then it enables and starts the service. On another
distribution it skips the libraries and names them; `--no-deps` skips them
anywhere.

`--pair NAME` pairs a browser as the administrator before the service
starts. For a server several people sign in to, use `--add-user NAME`
instead, which asks for a password; the first user is the administrator.
Either works again later from the installed copy, which stops the service
for the time it takes:

```bash
sudo /opt/haruspex-server/install.sh --add-user bob
```

The server listens on this computer only until a paired browser turns on
Settings → Remote control's choice for other devices. `--bind-all` sets
`bind-all = true` in `/etc/haruspex-server/config.toml` instead, so the
pairing link works from another computer. `--workspaces DIR` moves users'
folders the same way, and `--prefix DIR` the program. `--no-start` leaves
the service stopped.

To upgrade, run the new tarball's `install.sh`. It stops the service,
replaces `/opt/haruspex-server` and starts it again; the data folder and
config file stay as they are.

To remove it, `sudo /opt/haruspex-server/install.sh --uninstall`. That
keeps the data folder, the config file and `/srv/haruspex`. `--purge` also
removes the first two and the `haruspex` user.

### Node and npm for projects

Agents that work on web projects need `node` and `npm` on the server's
`PATH`. Install Node from your distribution or nodejs.org; the copy in
`/opt/haruspex-server` is the server's own and isn't on the `PATH`. The
container image has both already.

### Install by hand

A few libraries come from the system, which a minimal install may not have.
On Fedora they are `libgomp opus alsa-lib pulseaudio-libs fontconfig
freetype vulkan-loader mesa-vulkan-drivers git-core`.

```bash
sudo apt install libgomp1 libopus0 libasound2t64 libpulse0 libfontconfig1 \
  libfreetype6 libvulkan1 mesa-vulkan-drivers git
```

```bash
sudo mkdir -p /opt/haruspex-server
sudo tar -xzf haruspex-server-*.tar.gz -C /opt/haruspex-server --strip-components=1
sudo useradd --system --home-dir /var/lib/haruspex-server --shell /usr/sbin/nologin haruspex
# Where each user's own folder goes, once the server has users (`--workspaces`).
sudo install -d -o haruspex -g haruspex /srv/haruspex
sudo cp /opt/haruspex-server/haruspex-server.service /etc/systemd/system/
```

On Fedora, run `sudo restorecon -R /opt/haruspex-server` too, or SELinux
stops systemd running a program unpacked from a home folder.

On Ubuntu 24.04 and later, AppArmor stops unprivileged user namespaces,
which the sandbox for `run_python` and `run_command` needs. Load the profile:

```bash
sudo cp /opt/haruspex-server/apparmor-haruspex-server /etc/apparmor.d/haruspex-server
sudo apparmor_parser -r /etc/apparmor.d/haruspex-server
```

Pair your first browser by hand as the administrator, then start the service:

```bash
sudo systemd-run --pty --uid=haruspex -p StateDirectory=haruspex-server \
  -E HARUSPEX_DATA_DIR=/var/lib/haruspex-server \
  /opt/haruspex-server/haruspex-server --pair laptop --admin
# open the printed link, then Ctrl-C
sudo systemctl enable --now haruspex-server
```

For a server several people sign in to, add users instead of pairing
(see "Set up folders and logins").

### After installing

Keep Code projects and chats' working folders in `/srv/haruspex`, made
by the install. Nothing under `/var` (the service's home included) can be a working
folder from a browser, and the data folder is hidden from the sandbox. On
a server with users each gets `/srv/haruspex/<name>` of their own (see
"Users"); with none, make project folders there that `haruspex` can write: the folder
picker opens there.

The data folder is `/var/lib/haruspex-server`. The server listens on this
computer only until a paired browser turns on Settings → Remote control's
choice for other devices, or the config file sets `bind-all = true`.
Logs go to `journalctl -u haruspex-server`.

The server won't open a database a newer release has changed, so going
back a version can't damage it: it says so and exits. Before an upgrade
changes the database, it copies it to `backups/` in the data folder
(`haruspex-db-v<schema>-<time>.db`, the newest three kept). If the copy
fails (a full disk, usually), the database is left as it was and the
server doesn't start.

## Run the container image

Each release is also an image, `ghcr.io/tmac1973/haruspex-server`, tagged
with its version (`0.3.0`), its minor version (`0.3`) and, for the newest
release, `latest`. It's the same tarball on Ubuntu 26.04, run as the user
`haruspex` (uid and gid 10001). It serves on port 8788 and always listens
on every address, since a published port can't reach 127.0.0.1 inside a
container.

### Install the container with a script

Each release has `install-container.sh` beside the tarball. It sets the
container up with Docker Compose or Podman Compose and needs nothing else
from the release:

```bash
curl -fsSLO https://github.com/tmac1973/haruspex/releases/latest/download/install-container.sh
bash install-container.sh
```

Run it as yourself, not with sudo. It asks where to put things, the name
the certificate should cover, and whether the model runs on this computer's
GPU or on an inference server of your own (see "Use your own inference
server"). Then it writes `compose.yaml` and `.env` into a folder of their
own, makes the data and workspaces folders, pulls the image, pairs your
first browser or adds the first user, and starts the server.

It fits the file to the computer: Docker or Podman, rootful or rootless, an
AMD, Intel or NVIDIA GPU or none, and the extra AppArmor or SELinux setup a
host needs. It uses sudo only to hand the folders to uid 10001 and to load
the AppArmor profile. `--help` lists the options, and `--yes` takes the
defaults without asking.

To upgrade, run it again with `--dir` and the same folder. It reads its
answers back from `.env`, pulls the new image and restarts the container.
The data and workspaces folders aren't touched.

If App Toolchest runs on the same computer, the script asks for its address
and checks afterwards that the container reaches it (see "App Toolchest on
the same computer").

The rest of this section is the same setup done by hand.

It keeps everything in two folders. Mount both, or the next container
starts empty:

| Folder                     | What                                                                         |
| -------------------------- | ---------------------------------------------------------------------------- |
| `/var/lib/haruspex-server` | the data folder (`HARUSPEX_DATA_DIR`): database, models, caches, certificate |
| `/srv/haruspex`            | each user's own folder (`--workspaces`)                                      |

Named volumes are simplest. A bind-mounted folder has to belong to uid
10001 (`sudo chown -R 10001:10001 DIR`).

```bash
docker volume create haruspex-data
docker volume create haruspex-work
docker run -d --name haruspex --restart unless-stopped \
  --hostname "$(hostname)" -p 8788:8788 \
  -v haruspex-data:/var/lib/haruspex-server \
  -v haruspex-work:/srv/haruspex \
  --device /dev/dri \
  --group-add "$(getent group render | cut -d: -f3)" \
  --group-add "$(getent group video | cut -d: -f3)" \
  --security-opt seccomp=unconfined \
  --security-opt systempaths=unconfined \
  ghcr.io/tmac1973/haruspex-server:latest
docker logs -f haruspex
```

Other devices reach it only if the computer's firewall lets port 8788
through. With firewalld (Fedora):

```bash
sudo firewall-cmd --permanent --add-port=8788/tcp && sudo firewall-cmd --reload
```

or with ufw (Ubuntu), `sudo ufw allow 8788/tcp`.

Docker starts the container again after a reboot. Podman leaves that to a
systemd unit, which is off at first. For rootless Podman, turn it on as the
user who runs the container, and let that user's services run without a login:

```bash
systemctl --user enable podman-restart.service
sudo loginctl enable-linger "$USER"
```

With rootful Podman it is `sudo systemctl enable podman-restart.service`.
`install-container.sh` tells you when this is missing.

`--hostname` gives the container this computer's name. The server's
certificate covers its name, so without it each new container (each
upgrade) makes a new certificate, and every browser warns again.

The image has `node`, `npm` and `npx` for the commands agents run and for
the Shell tab, so a project can add packages, run its tests and build. They
are the Node and npm the server ships for itself. There is no compiler or
Python beside them, so an npm package that builds native code needs a
prebuilt version. Agents run commands only once you allow it (see "The Shell
tab").

The image also has the system libraries and fonts that Chromium needs, for the
Browser (Playwright) MCP server. Add the server in Settings → MCP servers → Add
from the catalog. Its setup downloads Chromium (400 MB on disk) into the data
folder, so it survives an upgrade.

The image has a Chromium of its own, Debian's build, for browser-assisted
search (Settings → Search → Search provider). Its settings stop it from
contacting Google by itself: no sign-in, metrics, Safe Browsing lists or
updates. The pages it opens load what they load in any browser. A new image
brings a newer Chromium. It needs the namespaces that the sandbox needs: with
Docker, add the options in "The sandbox" below, or searches fall back to the
normal rotation.

That Chromium can't draw 3D in a container, so `check_3d` and the 3D models job
use the one Playwright downloads, as soon as it is there. They draw on the CPU.
They keep Chromium's own sandbox on, which needs the container options in "The
sandbox" below.

Anything after the image name goes to `haruspex-server`, as on the command
line: `--port`, `--cert`, `--trusted-proxy` and the rest. A changed
`--port` needs a matching `-p`.

### The GPU

llama-server, whisper-server and sd-server use the GPU through Vulkan. The
second llama-server, which hears voice input, runs on the CPU. The image has
Mesa's drivers, for AMD and Intel GPUs. `--device /dev/dri` passes the GPU
in, and the two `--group-add` flags let the `haruspex` user
open it. Give the groups as the host's numbers, as above: the image's group
numbers aren't the host's. With rootless Podman, use
`--group-add keep-groups` in their place. Without the GPU everything runs on
the CPU, much more slowly. With your own inference server (see "Use your
own inference server") the GPU flags can go.

For an NVIDIA GPU, install the NVIDIA Container Toolkit, and pass
`--gpus all -e NVIDIA_DRIVER_CAPABILITIES=graphics,compute,utility` (Docker)
or `--device nvidia.com/gpu=all` (Podman) in place of `--device /dev/dri`.

### The sandbox

`run_python` and `run_command` run in a sandbox made of unprivileged user,
mount, PID and network namespaces. A container's defaults stop it two ways:

- Docker's seccomp profile refuses the namespaces.
  `--security-opt seccomp=unconfined` allows them. Podman's profile already
  does.
- Docker and Podman hide parts of `/proc`, so the sandbox can't mount its
  own. `--security-opt systempaths=unconfined` (Docker) or
  `--security-opt unmask=ALL` (Podman) uncovers them.

With Podman, then, `--security-opt unmask=ALL` is enough on most hosts.

On a host that enforces SELinux (Fedora, RHEL), an ordinary container may not
mount anything, whatever the other options say. Add
`--security-opt label=type:container_engine_t`, the type SELinux has for
containers that run containers. The container stays confined by SELinux.

On a host with AppArmor (Ubuntu, Debian), Docker's own profile refuses the
sandbox's mounts too, and Ubuntu 23.10 and later refuse the namespaces. Load
a profile that allows them, from the repository's
`src-tauri/crates/haruspex-server/packaging/apparmor-haruspex-container`:

```bash
sudo cp apparmor-haruspex-container /etc/apparmor.d/haruspex-container
sudo apparmor_parser -r /etc/apparmor.d/haruspex-container
```

and add `--security-opt apparmor=haruspex-container` to `docker run`.

None of this needs `--privileged` or any capability. Without it the server
still runs, but `run_python` and `run_command` refuse to run, and say
which of these options to add. Chat, jobs, documents and the other tools
work as before.

### App Toolchest on the same computer

This is one step of setting up [App Toolchest for the people on your
server](https://github.com/tmac1973/haruspex/blob/main/docs/app-toolchest-server.md),
which has the whole of it.

Inside the container, `localhost` is the container, and this computer's own
name is too, since `--hostname` gives it that name. So an App Toolchest
running beside Haruspex on one computer needs two things.

First, App Toolchest has to be in network mode, which gives it an address
other than `localhost`. Its
[network guide](https://tmac1973.github.io/app-toolchest/network) shows how.

Second, the container has to look for that address on the host. Give it App
Toolchest's host name, without the scheme or the port:

```bash
docker run … --add-host myserver.lan:host-gateway …
```

or, in `compose.yaml`:

```yaml
extra_hosts:
  - 'myserver.lan:host-gateway'
```

Then check that something answers:

```bash
docker exec haruspex bash -c ': <>/dev/tcp/myserver.lan/8443' && echo reached
```

If each app has a name of its own, check one of those too, such as
`shop-preview.myserver.lan`. Agents open these addresses to look at what they
made. They come from your DNS, which gives this computer's own address. Under
rootless Podman the container has that same address itself, so the connection
is refused, and a host entry can't stand for every app. Give the container
another address, and keep the host entry above:

```yaml
network_mode: 'pasta:-4,-a,10.0.2.100,-n,24,-g,10.0.2.2,--map-guest-addr,none'
```

Leave out `,--map-guest-addr,none` if your version of pasta doesn't know that
option (`pasta --help` lists them). Newer versions need it, or the host entry
and `host.containers.internal` stop working.

If App Toolchest is known by an IP address, a host entry doesn't apply. Under
rootless Podman the container has that same address itself, so give it another
with the same `network_mode` line as above.

Under some versions of rootless Podman `host-gateway` is an address the
container can't use. Podman's own name for the host works there. Print its
address and put it in place of `host-gateway`:

```bash
podman exec haruspex getent ahostsv4 host.containers.internal
```

`install-container.sh` does all of this for you, including the fallback. It
looks up an app's name on this computer to see whether your DNS has the
wildcard, and checks that the container reaches that name too. If you set up the
wildcard later, or installed with an older version of the script, download the
script again and run it with the same folder. If nothing gets through, look at
the computer's firewall, which may keep containers away from App Toolchest's
port.

An App Toolchest on another computer needs none of this, as long as the
container can look up its name.

### Pair the first browser, or add users

`--pair` serves as it pairs, so run it in a container of its own before the
real one, with the same volume, name and port:

```bash
docker run --rm -it --hostname "$(hostname)" -p 8788:8788 \
  -v haruspex-data:/var/lib/haruspex-server \
  ghcr.io/tmac1973/haruspex-server:latest --pair laptop --admin
# open the printed link, then Ctrl-C
```

If the link's name doesn't reach the server from your browser, use the
server's address in its place, and set Settings → Remote control → Link
address to it.

For a server several people sign in to, add users instead. The commands
need the server stopped:

```bash
docker stop haruspex
docker run --rm -it -v haruspex-data:/var/lib/haruspex-server \
  ghcr.io/tmac1973/haruspex-server:latest add-user ann --admin
docker start haruspex
```

`backup`, `restore`, `users` and the other commands run the same way. A
backup file has to go in a folder mounted for it, which uid 10001 can
write:

```bash
docker run --rm -it -v haruspex-data:/var/lib/haruspex-server \
  -v /srv/backups:/backups \
  ghcr.io/tmac1973/haruspex-server:latest backup /backups/haruspex.tar.gz
```

### Run it with Compose

`install-container.sh` writes this for you. By hand, the repository's
`src-tauri/crates/haruspex-server/packaging/compose.yaml` holds the same
`docker run` as above, with the data and the workspaces in two folders on
the host. Put it in a folder of its own, with a `.env` file beside it:

```bash
HARUSPEX_HOSTNAME=myserver   # this computer's name
RENDER_GID=992               # getent group render | cut -d: -f3
VIDEO_GID=39                 # getent group video | cut -d: -f3
# HARUSPEX_DATA=/srv/haruspex-data   (./data when unset)
# HARUSPEX_WORK=/srv/haruspex-work   (./work when unset)
```

Make the two folders and hand them to uid 10001 before the first start,
since a folder Docker makes for a mount belongs to root:

```bash
mkdir -p data work && sudo chown -R 10001:10001 data work
docker compose run --rm --service-ports haruspex --pair laptop --admin
docker compose up -d
```

For a server several people sign in to, run `docker compose run --rm
haruspex add-user ann --admin` in place of `--pair`. Those commands need the
server stopped (`docker compose stop`). To upgrade, `docker compose pull`
and then `docker compose up -d`. Under Podman, follow the file's comments:
`unmask=ALL` in place of the two `security_opt` lines and, rootless,
`keep-groups` in place of the two group numbers.

### Upgrade

Pull the new image and start a new container on the same volumes:

```bash
docker pull ghcr.io/tmac1973/haruspex-server:latest
docker stop haruspex && docker rm haruspex
# then the same docker run as before
```

The server backs up its database before it changes it, as above. To stay on
one minor version, use its tag (`:0.3`) in place of `latest`. Settings →
Shell → Memory limit does nothing in the container, which has no systemd;
give the container a `--memory` limit instead.

To build the image yourself from a tarball:

```bash
scripts/server-image.sh dist/haruspex-server-<version>-x86_64-unknown-linux-gnu.tar.gz
```

The build stops when a program in the tarball needs newer libraries than the
image has. That happens when you built the sidecars on a distribution newer
than Ubuntu 26.04, such as Arch. Pack the tarball with the sidecars of a
release instead, or pass a newer Ubuntu with `--base`.

## Use your own inference server

The server doesn't have to run the model. If you already have an inference
server, point Haruspex at it and the server never starts llama-server: it
needs no GPU and no model download, and a small VM or a container with no
`--device` flags will do.

The first browser to open the server gets the setup wizard. Choose
**Connect to an existing server** there, or later pick **Remote server
(advanced)** in Settings → Inference → Inference backend. Give it the
server's URL and an API key if it wants one, and press **Probe connection**.
Anything that speaks the OpenAI API works; Amazon Bedrock, Anthropic and
OpenRouter are there too (see the guide's `models` and `saved-servers`
pages). Keys go in the server's secret store, described under "What it
runs".

Settings → Inference is the server's, so only an admin changes it, and
every user's chats, Code sessions and jobs use the model it names. A job
can still name a model of its own (see the guide's `jobs` page). If the
inference server handles parallel requests, turn on **Allow parallel
inference** so users don't queue behind each other.

In a container, `localhost` is the container itself. To reach an inference
server on the same host, use `host.docker.internal` (add
`--add-host=host.docker.internal:host-gateway` on Linux) or, with Podman,
`host.containers.internal`.

The speech model (Cohere Nano, port 8769) and koko still run in the server
for voice input and reading aloud, on the CPU. Whisper runs there for the
video tools and cameras, on the CPU when there is no GPU. Image generation
is off until Settings → Image generation picks a backend, and ComfyUI, Lemonade and llama-toolchest are all servers of your
own too.

## Spoken conversations

A page or a script can hold a spoken conversation over `/api/v1/voice` (see
the guide's `remote-control-api-voice` page), up to four at a time.
They are heard by the speech model above and spoken by Kyutai's Pocket TTS
(port 3002) on the CPU, or by koko. Each user has their own spoken language
and voice. The first conversation downloads the models it needs.

Copying a saved voice needs a model that Kyutai gives out only to people who
accept their terms, and it is too big to upload from a browser. Accept them
at `huggingface.co/kyutai/pocket-tts`, download
`languages/english/model.safetensors`, and put it in the server's models
folder under this name:

```
/var/lib/haruspex-server/models/voice/pocket/cloning.safetensors
```

The `haruspex` user has to be able to read it. Then every user can have
their own saved voices copied.

## Use your own certificate, or a reverse proxy

Out of the box the server makes its own certificate, so each browser warns
once and has to be told to trust it. If you have a certificate for the
server's name (from Let's Encrypt, say, or your own CA), hand it over with
`--cert` and `--key`. The certificate file is PEM, with the chain after the
server's certificate, as `fullchain.pem` is. The server reads both files at
start and won't start if they don't match. It never renews them, so restart
it after a renewal. Set Settings → Remote control → Link address to the
certificate's name, so the links it shows use that name.

The service's user has to be able to read both files. Let's Encrypt keeps
its keys readable by root only, so copy them somewhere the `haruspex` user
can read, from a deploy hook that restarts the service:

```bash
# /etc/letsencrypt/renewal-hooks/deploy/haruspex-server
install -o haruspex -m 600 "$RENEWED_LINEAGE/fullchain.pem" /var/lib/haruspex-server/tls/
install -o haruspex -m 600 "$RENEWED_LINEAGE/privkey.pem" /var/lib/haruspex-server/tls/
systemctl restart haruspex-server
```

Then add the flags to the unit's `ExecStart` with a drop-in
(`sudo systemctl edit haruspex-server`):

```ini
[Service]
ExecStart=
ExecStart=/opt/haruspex-server/haruspex-server \
  --cert /var/lib/haruspex-server/tls/fullchain.pem \
  --key /var/lib/haruspex-server/tls/privkey.pem
```

Behind a reverse proxy (nginx, Caddy, Traefik), every request seems to come
from the proxy. One person's wrong sign-ins would then lock everyone out for
a minute, and "These computers" and "This computer only" would see only the
proxy. Name the proxy with `--trusted-proxy ADDR`, an address or a range
like `10.0.0.0/24`. Give it once for each proxy. For a request from one of
them, the server takes the client's address from `X-Forwarded-For`: the
right-most entry that isn't a trusted proxy, so whatever a client writes in
that header itself is ignored. A request from any other address keeps its
own, whatever it sends. With the proxy on the same computer, that's
`--trusted-proxy 127.0.0.1`. Then nobody reaching the server through the
proxy counts as this computer, though the proxy itself still does.

The server speaks only HTTPS, so the proxy connects to it over HTTPS. It
also has to pass on the `Host` the browser asked for, since the server
checks it. For nginx:

```nginx
location / {
    proxy_pass https://127.0.0.1:8788;
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    # The event streams (replies, the Shell tab's output) stay open.
    proxy_buffering off;
    proxy_read_timeout 1h;
    # Spoken conversations (/api/v1/voice) are a WebSocket.
    proxy_http_version 1.1;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection $connection_upgrade;
}
```

`$connection_upgrade` comes from this, beside the `server` block:

```nginx
map $http_upgrade $connection_upgrade {
    default upgrade;
    ''      '';
}
```

Caddy and Traefik pass WebSockets on by themselves.

## Back up and restore

`haruspex-server backup FILE` writes the whole instance to one `.tar.gz`
while the server keeps running: the database (a consistent copy), notebook
files, pictures, sounds, voices, skills, paired devices and the
certificate, and anything else in the data folder it doesn't know to skip.
It leaves out what can be fetched again (models, MCP server installs,
speech voices, the engines, logs and caches); `--with-models` adds the
models. Run it as the service's user:

```bash
sudo -u haruspex HARUSPEX_DATA_DIR=/var/lib/haruspex-server \
  /opt/haruspex-server/haruspex-server backup /srv/backups/haruspex.tar.gz
```

Saved secrets (API keys, account passwords, MCP tokens) go in only
encrypted, with a passphrase it asks for, or reads from
`--passphrase-file` or `$HARUSPEX_BACKUP_PASSPHRASE` (for cron). With no
passphrase they're left out. Keep the passphrase somewhere apart from the
backup: without it the secrets can't be read back. `--encrypt` encrypts the
whole archive with the passphrase too, so nothing in it can be read without
it; name the file `.tar.gz.enc`. A Back up job's **Encrypt the whole
backup** writes the same kind of file. A secret saved in a
system keychain before this version is included once the server has used
it. When a saved secret can't be read (the keychain is locked, say), the
backup fails and names it.

`haruspex-server restore FILE` puts a backup back. Stop the service first:
the running server holds `server.lock` in the data folder and a restore
won't start without it. The restore checks the backup and the passphrase
before it changes anything (an encrypted one needs the passphrase), then moves whatever it replaces into
`restore-previous-<time>/` in the data folder; delete that once you're
happy. A restore that fails, or is cut short, is undone: a cut-short one
when the server next starts. What the backup doesn't hold (models, say) is left alone. A backup
from an older release restores, and the server upgrades its database when
it next starts; one from a newer release is refused.

```bash
sudo systemctl stop haruspex-server
sudo -u haruspex HARUSPEX_DATA_DIR=/var/lib/haruspex-server \
  /opt/haruspex-server/haruspex-server restore /srv/backups/haruspex.tar.gz
sudo systemctl start haruspex-server
```

Each user can also back up their own data on a schedule, from the browser,
with a **Back up** job (the guide's `backups` page). It writes what
`export-user` writes into a folder of theirs, with their saved secrets
sealed in when the job has a passphrase, and keeps the newest few. On a server with no users the same job backs up the
whole instance, as `backup` does. Restore those with `import-user` or
`restore`.

An admin's Back up job can back up the whole server instead, so a
scheduled `backup` needs no cron: set **What** to **The whole server** in
the job's Back up section. It writes what `backup` writes, every user's
data and every saved secret included (sealed with the job's passphrase),
to any target the job can use: a folder on the server, SFTP, an S3 bucket
or Google Drive, keeping the newest **Keep**. Restore one with `restore`
as above, after downloading it from a remote target. A job whose owner
stops being an admin fails rather than back up only their own data.

## Build and run

```bash
npm run build                                   # the web client, into build/
cd src-tauri
cargo build --release -p haruspex-server
# The sidecars sit beside the program, as in the tarball (after dev-setup.sh)
for bin in binaries/haruspex-*-x86_64-unknown-linux-gnu; do
  name=$(basename "$bin" -x86_64-unknown-linux-gnu)
  ln -sfn "../../$bin" "target/release/$name"
done
ln -sfn ../../binaries target/release/binaries
./target/release/haruspex-server --resources target/release --web ../build --pair laptop --admin
```

Without the sidecars beside it, the server runs but can't start speech,
voice input, the bundled image engine or the media tools.

On a server with users (see Users below), add an admin with `add-user`
instead of `--pair`.

`--pair NAME` adds a device and prints a link that pairs a browser with it.
The link works for 10 minutes. Each run with `--pair` adds another device.
`--admin` gives the device the Settings permission, which on a server makes
it the administrator (see below). Without it the device can read, drive and
approve, but not change settings.

| Option                      | Default                                                                                               |
| --------------------------- | ----------------------------------------------------------------------------------------------------- |
| `--config FILE`             | `$HARUSPEX_CONFIG`, else `/etc/haruspex-server/config.toml` when it's there                           |
| `--data-dir DIR`            | the config file's, else `$HARUSPEX_DATA_DIR`, else `~/.local/share/haruspex-server`                   |
| `--resources DIR`           | the folder the program is in; holds the `haruspex-*` sidecars and `binaries/libs/`                    |
| `--web DIR`                 | `RESOURCES/build`                                                                                     |
| `--port N`                  | Settings → Remote control's port, else 8788                                                           |
| `--bind-all`                | Settings → Remote control's choice, else this computer only                                           |
| `--admin`                   | with `--pair`: the device administers the server; with `add-user`: the user does                      |
| `--workspaces DIR`          | `/srv/haruspex`: each user's own folder is `DIR/<name>`; the folder picker starts there with no users |
| `--cert`, `--key`           | a certificate the server makes (see "Use your own certificate")                                       |
| `--trusted-proxy`           | none (see "Use your own certificate, or a reverse proxy")                                             |
| `--metrics-token-file FILE` | no `/api/v1/metrics` (see "Watch it with Prometheus")                                                 |

`$HARUSPEX_CONFIG` and `$HARUSPEX_DATA_DIR` have to be absolute paths, and the
server won't start with a data folder that is a file.

The server follows the settings it keeps in its own database: who connects
without a token (Settings → Remote control → Access), Inference, Image
generation and the rest.

## Keep the options in a config file

Anything you'd pass on the command line, bar `--pair` and `--admin`, can go
in a TOML file instead. The server reads `/etc/haruspex-server/config.toml`
when it's there, or the file `--config FILE` or `$HARUSPEX_CONFIG` names
(that one has to exist). Keys are the option names without the dashes:

```toml
# /etc/haruspex-server/config.toml
data-dir = "/var/lib/haruspex-server"
port = 8788
bind-all = true
workspaces = "/srv/haruspex"
cert = "/var/lib/haruspex-server/tls/fullchain.pem"
key = "/var/lib/haruspex-server/tls/privkey.pem"
trusted-proxy = ["127.0.0.1", "10.0.0.0/24"]
metrics-token-file = "metrics-token"
notify-email-to = "admin@example.com"
# notify-email-account = "server@example.com"
# resources = "/opt/haruspex-server"
# web = "/opt/haruspex-server/build"
```

The command line wins over the file, and the file over the defaults.
`trusted-proxy` is a list; one `--trusted-proxy` on the command line
replaces all of it. `--cert` and `--key` replace the file's pair together.
`bind-all = false` doesn't undo `--bind-all`. A relative path is taken from
the file's folder.

`data-dir` wins over `$HARUSPEX_DATA_DIR`, which the systemd unit sets, so
the file can move the data without a drop-in. `backup`, `restore` and the
user commands read the file too, but take only its `data-dir`.

A key the server doesn't know, or a value of the wrong type, stops it with
the file, the line and what's wrong (for a typo like `bind_all`, "unknown
field `bind_all`" and the keys it expected), rather than being ignored.

The file lives outside the data folder because it can say where the data
folder is. Settings → Remote control's port and network choice are still
used when neither the file nor the command line sets them.

## Watch it with Prometheus

`--metrics-token-file FILE` (or `metrics-token-file` in the config file)
serves `/api/v1/metrics` in Prometheus' text format. The first line of the
file is the token, at least 16 characters; a scraper sends it as
`Authorization: Bearer`. Without the option the path isn't served.

```bash
sudo sh -c 'head -c 32 /dev/urandom | base64 > /etc/haruspex-server/metrics-token'
sudo chown haruspex /etc/haruspex-server/metrics-token
sudo chmod 600 /etc/haruspex-server/metrics-token
```

```yaml
# prometheus.yml
scrape_configs:
  - job_name: haruspex
    scheme: https
    tls_config:
      insecure_skip_verify: true # or ca_file, with your own certificate
    authorization:
      credentials_file: /etc/prometheus/haruspex-token
    static_configs:
      - targets: ['box.lan:8788']
```

The token reads the numbers and nothing else, and no device token or
signed-in browser reads them: a scraper can't sign in, and an admin's
password shouldn't sit in a scraper's config. It isn't limited to this
computer, since a scraper usually runs somewhere else, and behind a proxy
every request would look local anyway. Restart the server after changing
the token.

| Metric                               | What it counts                                  |
| ------------------------------------ | ----------------------------------------------- |
| `haruspex_build_info{version}`       | always 1; the label is the server's version     |
| `haruspex_uptime_seconds`            | seconds since the server started                |
| `haruspex_users`                     | users who can sign in (0 on a server with none) |
| `haruspex_turns_running{kind}`       | turns running now, `chat`, `code` or `shell`    |
| `haruspex_job_runs{state}`           | job runs `queued` or `running`                  |
| `haruspex_inference_queue{state}`    | requests for the model, `waiting` or `running`  |
| `haruspex_llama_server_up`           | 1 while llama-server is ready                   |
| `haruspex_http_requests_total{code}` | requests answered, by class `1xx` to `5xx`      |
| `haruspex_http_auth_failures_total`  | requests answered 401 or 403                    |

Every number is a count across all users. No metric names a user, a chat,
a model or a setting.

## Email job notices to the admin

The desktop app shows a desktop notification when a job that ran while
nobody watched finishes or fails. The server has no desktop, so it writes
each notice to its log, and with `--notify-email-to ADDR` (or
`notify-email-to` in the config file) it emails them to ADDR as well.

The mail goes out from one of an admin's email accounts in Settings →
Integrations → Email, which must have **Allow sending** on.
`--notify-email-account ACCOUNT` picks one by its address, label or id;
without it the server uses the first admin account that may send. On a
server with no users yet, that's the account saved before there were any.
The account is looked up at each send, so adding one, or fixing its
password, takes effect from the next email without a restart.

Notices are gathered for a minute after the first one, then sent as one
email. No more than six go out in any hour: past that, notices keep
gathering and go together in the next email the cap allows. One email holds
up to 100 notices and counts the rest, which the log still has. A send that
fails is logged as a warning and isn't retried, so a broken mail server
doesn't stall jobs or pile up mail for later.

The address can't be changed from a browser: restart the server with a new
one. Leave the option out and notices go to the log only.

## The administrator

The desktop app keeps some settings to its own window: who connects, API
keys, accounts, MCP servers, proxies, cameras, skill folders and program
paths. A server has no window, so a paired device with the Settings
permission administers it instead. From its browser it can change
Settings → Remote control (add devices, give them a new link, revoke them,
turn on **Allow remote shell access**), Guest chat (see "Let guests chat"),
API keys, Network, Integrations (email, calendars and contacts), MCP
servers, Skills and Cameras, as well as everything any device with Settings
can. Secrets can be set from it but are never sent back to a browser. A
trusted computer ("These computers", "My whole network") never administers,
whatever Settings → Remote control allows it.

Settings → Skills lists the signed-in person's own skills
(`users/<id>/skills`, or `<data>/skills` on a server with no users), the
folders added under **Other skill folders**, and `~/.agents/skills` of the
account the server runs as. Each user has the section, and only an admin
changes the other folders. **Open skills folder** and each skill's
**Folder** aren't there: a browser can't open a folder on the server. A Code
session's folder is different: its button in the session's header lists the
folder's files (`code_session_list_files`) and downloads one, or a folder as
a zip, from `/api/v1/code-session/<id>/download?path=<path>`. Both stay
inside the session's folder, which has to be one its user may work in, and
follow no link out of it. The zip is written as it is sent, so it takes no
room on the server, and leaves out `.git` and what Git ignores.

Settings → Cameras reaches the cameras from the server, so it finds
network cameras on the server's network and webcams plugged into it.
**Test**'s picture and the room references come back in the page's answer
from the server, never as a file on it. A camera is checked before anything
reaches it: a network camera's address starts `rtsp://` or `rtsps://`, a
webcam is a `/dev/video` device, and its password must be a camera's own.
Each test uses the ffmpeg Settings → Video editing saved, and an alert's
**Send test** goes from the email account as saved. The watchers follow the
saved cameras within a minute (see "What it runs"), and
the Activity list shows new entries when it is opened again, not as they
are logged.

Changing the port or **Listen on all networks** moves the server just after
the page saves it, so reload the page at the new address. If the server
can't start there (the port is in use), it stays where it was. The command
line's `--port` and `--bind-all` win over Settings. Each settings change and
device change goes to the audit log with the device and user that made it
(see "See who did what").

If every administrator's device is gone, pair a new one with `--pair NAME
--admin`.

## Users

A server can have users, each signing in with a name and a password. An
admin manages them in Settings → Users, or from the command line with the
server stopped:

```bash
haruspex-server add-user ann --admin
haruspex-server add-user bob
haruspex-server users
haruspex-server reset-password bob
haruspex-server allow-deploy bob
haruspex-server deny-deploy bob
haruspex-server delete-user-data <id>
```

The password comes from `--password-file F`, `$HARUSPEX_PASSWORD` or a
prompt, and needs at least 8 characters. It is kept as an argon2id hash.
The first user is always an admin, and takes over every device paired
before there were users, so nothing that worked stops working. A server
keeps at least one admin: the last one can't be demoted or removed, so
sign-in can't be turned off again from a browser. Removing a user revokes
their devices and stops what they have going: their job runs and the
follow-ups of their mail, their inbox watchers, their terminals, their
Shell turns (with a terminal or not), their chat and Code turns, and their Code sessions'
background commands (`stop_users_work` in the server's `admin.rs`).
**Delete their data too** in the dialog then waits up to 30 seconds for that
work to end and deletes their folder in the data folder (`users/<id>/`) and
their saved secrets (`u:<id>:…`). Their folder under `--workspaces` stays,
since it may hold work shared with their own login; delete it yourself if you
want it gone. Without the tick their data stays. `haruspex-server users`
lists the folders removed users left, with their size, and
`delete-user-data <id>` deletes one, with its secrets.

`allow-deploy` lets a user who isn't an admin make and publish apps on the
App Toolchest an admin connected; Settings → Users → **May deploy** does the
same without a restart. App Toolchest itself knows only the admin's sign-in.
Whose app is whose is kept in the server's own database, and every command and
tool call checks it there. `deny-deploy`, removing the user, or **Give to…** in
Settings → Code → App Toolchest changes that one record, which ends the old
owner's access at that moment. Afterwards the server stops their running work
on the app, forgets their projects' deploy targets and replaces the app's git
token. It keeps trying, also after a restart, until App Toolchest answers. The
apps themselves stay online and belong to the admins, even with **Delete their
data too**. [App Toolchest for the people on your
server](https://github.com/tmac1973/haruspex/blob/main/docs/app-toolchest-server.md)
goes through the setup from the start.

Once a server has a user, nobody gets in without being someone:

- A browser shows a name and password form. A sign-in lasts 30 days from
  the last time the page was opened, and ends at once on **Sign out**, a new
  password, or when the user is removed. Wrong passwords count toward the
  same one-minute lockout as wrong tokens.
- Every device belongs to a user, shown beside it in Settings → Remote
  control; **Belongs to** picks whose a new one is (the admin's own by
  default). `--pair` is refused.
- Trusted computers ("These computers", "My whole network") get nothing:
  a computer is no one in particular.
- Only admins change the server's settings and run anything as the
  server's own account. Everyone else changes only their own settings (see
  below), sees the rest read-only, and gets the Shell tab's terminal only
  as Settings → Users → Shell says (below). Their chat, Code and notebook
  turns, subtasks included, never get `install_package` or the terminal
  tools. With a shell (Sandboxed or Own login) and remote shell access on,
  their `run_command` runs in the command sandbox, as a sandboxed terminal
  does (below), and only in a folder of theirs; with Shell Off they get no
  `run_command`. A subtask is never offered a tool its parent turn was
  denied, and its commands stay where its parent's do. Their jobs follow
  the same rule, however a run starts (by hand, on a schedule, from an
  inbox): a job's `run_command` and a pipeline's own commands (autonomous
  coding's git and checks, a GitHub request's checks) run confined to
  their folders, with no network where the job asks for none, or don't run
  at all (`HaruspexCore::command_reach_for`, `tools::reach::host_for`).
  A confined command's home is the user's first folder, so git reads their
  own `.gitconfig` there; with none, it commits with
  `EMAIL=<folder>@haruspex.invalid` and the server account's name.

Events carry the user whose work they are (`userId` on `/api/v1/events`):
their chat, Code and shell turns, Code subtasks and session names, jobs,
notebooks, memories, background tasks and the output of terminals they open.
Settings, model downloads and the server's own events carry none. A user's devices get only their own events and those that
carry none (settings, downloads). Only the user whose turn asks a question
or an approval can answer it.

Each user has their own chats, Code sessions, notebooks, jobs and their
runs, memories, saved prompts, pictures, sounds, voices and skills, in
`users/<id>/` in the data folder: a `haruspex.db` of their own beside those
folders. What the server keeps once is shared: its settings, models, MCP
servers, cameras and search statistics, in the data folder's `haruspex.db`. The first time the server starts with users, it
moves everything from before to the first admin, along with the devices
paired before. A user added while the server runs gets their own data at the
next start; until then they share what is there, and deleting their data
when they are removed deletes only their saved secrets. A backup takes every user's folder.
Pictures, sounds, notebook files, voices and files on their way to or from a
browser are served only from the asking user's own data, so knowing a link
isn't enough to fetch someone else's.

Each user also has settings of their own, kept in their own `haruspex.db`
(`settings::personal`): the look, reply format, the Home and Notebooks tabs,
their system prompts and step limits for Chat, Code and notebooks, thinking
and effort, memory's switches, the voice, Code helpers and skills they
switched off or trusted. A key a user never set reads the server's value,
and an admin's change to the look, the tabs, step limits, thinking, memory,
the voice or helpers is also the server's, so it is everyone else's default
too. An admin's prompts, folders, notebooks and skills stay their own. The
folders skills are read from (Settings → Skills → Other skill folders) are
the server's: only an admin changes them.

A repo's `AGENTS.md` and skills reach a user's turns only once that user has
said yes to **Use this repo's instructions?**, which the page asks before the
first Code or Shell turn in the repo (`skills_project_root`,
`skills_project_info`, held to the user's folders). On a server with no users
the administrator's device is asked, and its answer counts for everyone. A yes
is for the repo as it was: when its `origin` is another, or it has gained a
skill, the page asks again, and a turn started where nobody is asked goes
without its `AGENTS.md` and skills (`turn_skills::trusted_project_root`). A
repo whose `AGENTS.md` or skills folder links to something outside the repo
isn't used on a server with users: the server's account could read another
user's file through it. The desktop's page doesn't ask: the answer is given in
its window, and the page gets a repo's skills and `AGENTS.md` only after a
yes there. It can run skills with `/name`, but not add, change or delete
them, or name other folders to read them from (`owner::skills_rpc`).

An open page follows a setting changed on another of the user's pages, by an
admin, or in the desktop's window: core says which section changed
(`settingsChanged`), and the page reads that section again. A page that was
away reads them all when it is back.

**Reset to defaults** forgets a user's own settings; an admin's also resets
the server's.

Email and calendar accounts are each user's too, and never fall back to the
server's: a user with none has none. Their passwords are kept under the
user's own prefix in the secret store (`u:<id>:email:…`, `u:<id>:dav:…`), so
a browser's `secret_set` and `secret_delete` reach only the caller's own.
Every other saved secret (API keys, proxy and MCP passwords) is the server's,
and only an admin changes it. The first start after this change gives the
accounts saved before there were users, and their passwords, to the first
admin. Someone who isn't an admin adds and changes theirs in Settings →
Integrations from their own browser, and adds remote MCP servers of their
own in Settings → MCP servers (below). MCP servers stay the server's: installing,
saving, starting, stopping and signing them in is for admins. They run with
the account an admin set them up with, so someone who isn't an admin uses
only a server an admin shared (**Everyone** under **Available in**; `shared`
in its config, `core::tools::mcp::access::server_usable`). The rest are left
out of their turns' tools, a Code session's own server list, the GitHub
requests job and the PR watcher (which falls back on `gh`), and out of the
settings they read; its log, status and tools are refused them.

They may add remote servers of their own (`mcp_rpc::save_own_servers`), kept
as `ownMcpServers` in the Integrations section of their own file
(`access::OWN_SERVERS_KEY`) and listed after the shared ones when they read
it. Each is a remote server at a public address: the URL is checked when it
is saved, and the connection resolves names to public addresses only and
checks every redirect, as a fetch of a model-chosen URL does. Its token is
kept as `u:<user id>:mcp:<server id>:remoteToken`, whatever id a browser
names, so it never reaches the instance's or anyone else's. An id must not be
any other server's on the instance, since the supervisor and the tools'
names know a server by id alone. **Sign in** works on them from a browser
(`oauth::Whose`): the sign-in's tokens and client are kept under the same
prefix, and every endpoint its metadata names must be a public address,
checked by host and by every name lookup. "Your own app", which listens on a
fixed port of the host, stays an admin's. No catalog installs, at most 32
each. They connect at start (`mcp_rpc::start_all_own`), stop, end their
sign-in (revoked when the service allows it) and lose their tokens when
removed from the list or when their owner is removed, and survive their
owner's reset to defaults. Turns, the GitHub
requests job (their own GitHub first, then a shared one) and the PR watcher
use them for their owner alone.

Someone who isn't an admin works only in their own folders: `DIR/<name>`
under `--workspaces` (`/srv/haruspex` unless you name another; the server
makes it at start and when you add them), and any more you give them in
Settings → Users → Folders… (`core::workspaces`). A chat's or Code session's
working folder, a job's, Python's and the folder picker are held to them,
and so is `<folder>-worktrees` beside one, where Code puts a repository's
worktrees. The file tools stay inside their turn's working folder and Python
sees only its own, so that keeps the agent in them too. A job saved with
another folder before doesn't run. Admins work in any folder a remote client
may name, as before; their folder picker opens in their own. Make sure the
server's account can write `--workspaces`; a folder it can't make is logged,
and that user then has only the folders you give them.

**The Shell tab.** An admin's terminal is the server's own account, as
before. Anyone else's is what Settings → Users → Shell gives them
(`users_shell_options` says which this server can):

- **Off**, the default: no Shell tab.
- **Sandboxed**: bash as the server's account in the command sandbox, with
  the view of the disk Python gets (`python_confine.rs`). Their folders and
  their worktree folders are writable, and their own folder is `$HOME`; the
  system is read-only; the server's data folder, other users' folders, the
  server account's home, other disks and `/tmp` are gone. It keeps the
  network, so `git clone` and package installs work. Linux only.
- **Own login**: `ssh -t -l <login> localhost`, to the user's own account
  on the server. sshd asks for its password, so Haruspex keeps no
  credential for it, and the unit keeps `NoNewPrivileges=true`. Agent and
  X11 forwarding are off, and localhost's host key is kept in the data
  folder's `ssh_known_hosts`. Needs `ssh` and an sshd listening on port 22
  on the server; without them the choice is greyed out. See "Set up
  folders and logins" below for sshd and for sharing the user's folder
  with that login.

A terminal is its user's alone: nobody else can type into it, read it or
close it, admins included. So is a Shell turn: a tab with no terminal
names its session after the tab, so two users' tabs can share a name, but
each one's turn is kept under its user and only they steer or stop it. A
page that closes or reloads ends its terminals, and the turns in them. One
that vanishes (its browser crashed, its computer went away) can't, so the
server ends them once the page has had no event stream for an hour. A
laptop that sleeps for longer loses its terminals too. A terminal a script
starts over the API with no `page` stays until it is closed.
Settings → Remote control → Allow remote shell access still has to be on.

The Shell agent is for admins and for sandboxed users. A sandboxed user's
agent drives only their own terminal, works in one of their folders, and
runs `run_command` sandboxed like the terminal; it gets no
`install_package`. An own login terminal gets no agent: its commands would
run as that login.

Folders aren't a full sandbox. A confined command still runs as the
server's account, which can read everything every user has, and an MCP
server runs as it too. Give accounts only to people you'd trust with the
server's own login.

**Sign in** on a hosted MCP server (Settings → MCP servers) works from any
device's browser: the service sends it back to the address that browser uses
for the server, at `/oauth/callback`. A service that only takes a
`127.0.0.1` redirect leaves the tab on a page that won't load, and the card
asks for that address.

Google's calendars, contacts, Drive and mail come through the Google Workspace
card in Settings → MCP servers, which signs in like any hosted MCP server
with a client each user makes for their own Google account. The old **Sign in
with Google** under Settings → Integrations is retired, and so is
`--google-client`: the server still accepts it, so an old config starts, but
logs that it does nothing. The email and calendar commands a browser calls run with the
caller's own saved passwords, never another user's, through Settings →
Network's proxy as stored. Home's cards and the Review email window name an
account by its id, and the server uses it as it is saved.

**Logs.** Search stats are everyone's to read. The app's, the speech
servers', ComfyUI's and the crash log cover what everyone did, so only an
admin reads them, and only an admin clears a log or resets the stats.

**A job's files.** Saving a proposed job with its spec, and **Review assets**,
work on files in the job's folder (`owner/project_files.rs`). The folder is one
the caller may work in. A page writes only `.json` files there, moves a file
only into the `.history` folder beside it, and never names a hidden file or
folder. Opening more folders to the command sandbox from the GitHub requests
editor needs an administrator's device.

`scripts/check-browser-commands.mjs` fails CI when the page calls a command
nothing serves. `scripts/browser-commands.json` lists the calls only the
desktop window makes.

## Move a user to another server

`haruspex-server export-user NAME FILE` writes one person's data to a
`.tar.gz` while the server runs: their own database (chats, Code sessions,
notebooks, jobs and their runs, memories, saved prompts, their own
settings and MCP servers), with their pictures, sounds, voices and skills.
Their saved secrets (email and calendar passwords, their MCP servers'
tokens) go in encrypted with a passphrase, as in a backup, and are left
out without one.

```bash
sudo -u haruspex HARUSPEX_DATA_DIR=/var/lib/haruspex-server \
  /opt/haruspex-server/haruspex-server export-user bob /srv/backups/bob.tar.gz
```

`haruspex-server import-user FILE` adds them to another server. Stop it
first, and give it its admin before (`add-user`), so the data already
there stays the admin's. They get a new id and the password you give
(`--password-file`, `$HARUSPEX_PASSWORD` or a prompt); `--name` gives them
another name, and `--admin` makes them an admin. Shell is Off and they have
no folders beyond their own, since the logins and folders of the server
they left mean nothing here: set those in Settings → Users. Their
workspace folder isn't in the export: copy it across yourself (`rsync -a
/srv/haruspex/bob/ newserver:/srv/haruspex/bob/`). An export from an older
release imports, and the server upgrades their database when it starts;
one from a newer release is refused. If their data or secrets can't be
saved, the new user is taken away again, so you can fix the cause and run
it again.

One of their own MCP servers whose id another server here already has
doesn't start, and says so in the log; they add it again under another
name.

## Set up folders and logins

This is the setup for a household or small team: everyone signs in with
their own name, works in their own folder under `/srv/haruspex`, and
some of them get a terminal on their own account.

### Add the first users

Stop the service, add yourself as an admin and the others as users, and
start it again. The server makes each user's folder when it starts.

```bash
sudo systemctl stop haruspex-server
sudo -u haruspex HARUSPEX_DATA_DIR=/var/lib/haruspex-server \
  /opt/haruspex-server/haruspex-server add-user ann --admin
sudo -u haruspex HARUSPEX_DATA_DIR=/var/lib/haruspex-server \
  /opt/haruspex-server/haruspex-server add-user bob
sudo systemctl start haruspex-server
```

From then on, add people from Settings → Users while it runs; their
folder is made as you add them. To put the folders somewhere else, add
`--workspaces DIR` to the unit's `ExecStart` with a drop-in
(`sudo systemctl edit haruspex-server`). Keep it out of `/var`, which
remote clients may not name as a working folder, and out of the data
folder, which the sandbox hides.

### Keep each folder to its user

The server makes `/srv/haruspex/<name>` owned by `haruspex` with mode
755, so anyone with a login on the machine can read it. Close them:

```bash
sudo chmod 700 /srv/haruspex/*
```

Haruspex itself already keeps users apart: someone who isn't an admin can
only name their own folders, and a sandboxed command or terminal sees no
one else's. The mode matters for people who also have a login on the
server.

### Share a folder with a user's own login

To let Bob edit his folder from his own account (an **Own login**
terminal, or ssh from his laptop) while the agent edits it as
`haruspex`, give the folder a group that holds just the two of them. The
setgid bit keeps new files in that group, and the default ACL keeps them
writable by it, whatever umask Bob's shell or the service has.

```bash
sudo groupadd hx-bob
sudo usermod -aG hx-bob bob
sudo usermod -aG hx-bob haruspex
sudo chgrp -R hx-bob /srv/haruspex/bob
sudo chmod -R g+rwX,o-rwx /srv/haruspex/bob
sudo find /srv/haruspex/bob -type d -exec chmod g+s {} +
sudo setfacl -R -m d:g::rwX /srv/haruspex/bob
sudo systemctl restart haruspex-server   # haruspex picks up its new group
```

`setfacl` comes in the `acl` package; ext4, XFS and Btrfs all take ACLs.
Git refuses to work in a repository someone else owns, so each side lists
the other's repositories as safe: Bob in his own `~/.gitconfig`, and
the agent in `/srv/haruspex/bob/.gitconfig`, which is the home its
commands run with:

```bash
git config --global --add safe.directory /srv/haruspex/bob/project
```

A Folder… you add in Settings → Users needs the same treatment if Bob is
to edit it from his login.

### Turn on Own login terminals

**Own login** in Settings → Users → Shell needs `ssh` and an sshd
listening on port 22 of the server. Install them (`openssh-server` on
Debian and Ubuntu, `openssh-server` and `systemctl enable --now sshd` on
Fedora), then reload Settings → Users: the choice stops being greyed out.

Bob types his own password each time the terminal opens, so sshd must
take passwords from localhost at least. If the rest of the network should
use keys only, allow passwords from this computer alone, at the end of
`/etc/ssh/sshd_config`, and reload sshd:

```text
PasswordAuthentication no
Match Address 127.0.0.1,::1
    PasswordAuthentication yes
```

Haruspex keeps no key of its own for these terminals. Don't put a key of
the `haruspex` account in anyone's `authorized_keys`: every Own login
terminal runs ssh as `haruspex`, so whoever was given that login in
Settings → Users would get in without the password.

## Let guests chat

Guest chat gives people a link to a chat of their own, with web tools only,
as in the desktop app. An administrator turns it on in Settings → Guest
chat. The server makes the link's secret the first time, keeps it in its
secret store, and shows the link and its QR code to administrators only.
**Rotate link** cuts off everyone using the old one; **Disconnect** sends
one guest away until they open the link again. Guest chat that was on
comes back on when the server restarts.

Guests use the server's port, the one Remote control uses. Unlike the
desktop app, turning guest chat on doesn't open that port to every network:
the server stays on the network `--bind-all` or Settings → Remote control →
Listen on all networks gives it. On a server that listens on this computer
only, guests need a reverse proxy in front of it.

The link names the address the administrator's browser reached the server
at, so behind a reverse proxy it is the proxy's public address, with no
port of the server's. If that address is loopback (`localhost`, or an SSH
tunnel), the link names the server's network address and port instead, or,
on a server that listens on this computer only, the page asks for a Link
address. A new Link address gives the server's own certificate a new name,
so the server restarts just after the page saves it. With the certificate
the server makes, browsers warn about the new one once. Set
Settings → Guest chat → Link address to name another: a bare name
(`box.lan`) gets the server's port, and a full address
(`https://chat.example.com`) is used as typed. With your own certificate
(`--cert`), use the certificate's name. "These computers" and "My whole
network" go by the guest's real address behind a `--trusted-proxy`.

Guests' chats are saved with the first admin's chats. The page lists who is
connected, but not what they're asking as they type, as the desktop's panel
does.

## See who did what

The server keeps an audit log in its database: who signed in, who failed
to, which addresses the sign-in throttle locked out, which pairing links
were used, and every call that changes the server or matters for its
security. That covers devices (added, given a new link, revoked), users
(added, removed, made admin, given a new password, folders, shell),
Remote control, guest chat (turned on or off, a guest disconnected, the
link's secret read), settings writes, saved secrets set or deleted, terminals
started and killed, Python runs, jobs made, changed, run, cancelled or
deleted, MCP servers installed, removed, started, stopped or saved, chats,
Code sessions and memories deleted, and models deleted. An administrator's
command refused to someone who isn't one is there too. The server's own
`add-user`, `reset-password`, `delete-user-data`, `export-user`,
`import-user`, `backup` and `restore` add a line each, as the command line.

Each line has the time, the user and the device (with the names they had
then, so a revoked device is still named), the client's address (the real
one behind a `--trusted-proxy`), the command, the id it acted on (a
settings section, a secret's name, a user's, device's or job's id), and
whether it went through, was refused or failed. It never holds a secret's
value, a token, a password or what anyone wrote: a failed sign-in keeps the
name only when it is a user's, in case a password went in the name box.

Read it while the server runs:

```bash
sudo -u haruspex HARUSPEX_DATA_DIR=/var/lib/haruspex-server \
  /opt/haruspex-server/haruspex-server audit --since 7d
sudo -u haruspex HARUSPEX_DATA_DIR=/var/lib/haruspex-server \
  /opt/haruspex-server/haruspex-server audit --user ann --json
```

`--since` takes an age (`30m`, `24h`, `7d`) or a time (`2026-12-01`,
`2026-12-01 14:00`, in local time), `--user` a user's or device's name or
id, and `--limit` how many of the newest to show (200 if not given). Lines
come oldest first. An administrator's browser can read the same rows with
the `audit_log_list` RPC (`{ "since": <unix ms>, "who": "ann", "limit": 50
}`); Settings doesn't show them yet. Lines older than 90 days go, and past
50,000 the oldest go, as new ones come in. The desktop app keeps the same
log of what its paired devices do, with nothing to show it.

## What it runs

It runs `run_python` in the same operating-system sandbox as the app (see
`docs/windows-python-sandbox.md` for Windows). Python and its packages live
under the cache folder (`python/`), and the sandbox hides the data folder.
The server starts itself as the sandbox's helper, so keep the binary where
it was started from while it runs.

A Code session's `run_command` runs on the server as in the app, with
Settings → Shell → Memory limit, and its background processes keep their logs
under the cache folder (`code-bg/`). A watched background command is
followed by the server, which has no window to do it: when the command ends,
the session gets its notice turn as the user whose turn started it, with
that turn's tools and folders, once the session has no turn running. Core
saves the turn into the session's thread, so it is there whether or not a
browser has the session open. One that has it open follows the turn as its
own: the text streams in, its steps show, a message steers it and Stop stops
it. Its questions and approvals (a read-only session's commands) go to that
browser, and wait up to ten minutes for an answer. With no page following
the turn, or none that answers in time, they are declined. If a page saves
an older copy of the thread before it has read the turn, the server keeps
the turn in the thread anyway. A command stopped before it ends, or one the
server stops when it shuts down, gets no notice.

A background task works the same way. When a render, a picture, a song or
a clip that a chat or Code session started ends, the server runs the turn
that reports it, in that chat or session, as the user whose turn started
the task and with that turn's tools and command reach. Several tasks that
end together share one turn. The turn waits while the chat or session has
a turn running, and core saves it, so every browser with the chat or
session open sees it, and none takes the notice for itself: two devices
see the same turn, and neither runs it twice. The desktop app gives the
turn the same way. A
turn that can't run, because no model answers, is tried again after 30
seconds, then after twice as long each time; after six tries the server
gives up and logs a warning, and the task's card still shows how it ended.
A task that ends while the server is stopped is reported when it starts
again. A notebook's chat gets no notice turn.

Auto-fix for a Code session's pull request runs on the server the same way
(`code::github_pr::fixer`). When the PR watcher holds a failed check, a
conflict or a comment for a session with Auto-fix on, the server waits until
the session has no turn running, takes what is held (re-checked against
GitHub), and core runs the fix turn as the session's user and saves it into
the session's thread. The turn's commands run where that user's do with no
device to go by: as the server for an admin and on a server with no users,
in the sandbox for a user with a shell, and not at all for anyone else or
while remote shell access is off (then it can't push). A turn that starts
meanwhile is steered with the message instead. Settings → Code → Auto-fix
tries is read from the user's own settings. When Auto-fix gives up, the
notification goes to the log. Events held before a restart are taken when
the server starts. The window builds the same opening message through the
same code (`code::github_pr::fix`), so both say the same thing.

A browser shows a session's PR badge and drives it: the `code_pr_*` commands
are host RPCs (`code::github_pr::ops`), run in the caller's own sessions, and
an MCP server they may not use is never asked. `code_pr_take_fix` isn't one:
the server's Auto-fix takes what is held, so a browser never runs the fix
turn. The watcher's news goes on core's bus as `codePrChanged` and
`codePrEvent`, stamped with the session's user (`watch::BusPrSink`), so a
user's browsers follow their own badges; the desktop's window follows the
same events. `gh` runs as the server's own account for everyone.

Turns get the same host tools as the app with its window closed: document
readers and downloads, pictures, clips, speech and music on the servers
Settings names, video editing and transcription, documents, spreadsheets and
decks on the bundled Node, PDF pages, `check_3d` in an installed Chromium
(or the one Browser (Playwright) downloaded),
calendars, contacts and cameras. The office builder and `check_3d`'s helpers
come from the web client's `helpers/` (`--web`); a dev build reads the
repository's `static/helpers/`.

When a turn writes or edits a `.py` file, its result lists what the bundled
ruff finds (syntax errors and pyflakes), as in the app. Before `run_python`
runs code, ruff checks it for undefined names, comparison mistakes and
mutable default arguments; code with one of those doesn't run, and the model
gets the findings instead. The tarball ships `haruspex-ruff` beside the
program; without it, writes carry no findings and every run goes ahead.
Notebooks → ⋯ → Check links runs on the server, through the proxy saved in
Settings → Network, never one the browser names.

A job's pictures, clips and music are made as the app makes them with its
window closed. The MCP servers turned on in Settings → MCP servers start
with the server, as they do with the app, and turns see their tools. Code
turns take a folder's lease, save files for Rewind and get worktrees for
jobs and writing subtasks, as in the app. The server names a Code session
after its first reply, so a phone that closed its tab mid-turn still finds
it named. Leaving a chat in a browser distils it into memory then, as in
the app. Memory's embedder and notebooks'
scratch folder (`notebook_work/`) live in the data folder. A job's notice, which the app shows as a desktop notification,
goes to the log, and by email to the admin when `--notify-email-to` is set
(see "Email job notices to the admin"). The Shell tab's live terminal works from a browser, when
Settings → Remote control → Allow remote shell access is on; its output goes
out as core events. Research by email's inbox watchers start
with the server and follow the saved jobs and accounts, checked every
minute. The cameras' watchers follow Settings → Cameras the same way; their
events go to the database, with no window to show them. The PR watcher polls the pull requests
Code sessions are bound to and saves what it sees, and Auto-fix runs the
fix turns it holds (see below). The scheduler, the inbox watchers and the PR watcher
go through every user's data on each pass, so a user added while the server
runs is picked up within a minute. The cameras are the server's, an admin's
to set up. **1×** in Jobs (`jobsOneAtATime`) holds each user to one run at a
time, and never makes one wait for another's; lean mode, or a model too small
to share, holds everyone to one. The model's slots are shared fairly too
(`inference_queue`): when a slot frees, it goes to the user with the fewest
calls running there, then the one served longest ago, so one person's
batch of jobs doesn't keep everyone else's turns waiting. A turn taking its
slot back after a tool, and the order of foreground, camera and Home-card
calls, come first as before. The skills Haruspex ships are copied into the data folder's
`skills/` at start, as the app copies them.

Code's web preview works from a browser, as it does on the desktop app's
Remote control. A page `show_preview` serves, or
one the user opens from its link in a Code session, opens in a new tab at
`/preview/<token>/<path>` on the server's own address, so it comes through
the same port, certificate and reverse proxy as the rest. Each session has
a random token of its own, and the server finds the session's folder
itself: a browser can only name a page inside it, and dotfiles are never
served. The token is the only key, since a page's own scripts and styles
can't send the sign-in cookie, so the address shouldn't be shared. It lasts
until the server restarts, or a day after the session last used it.

A previewed page is the model's writing, so every response under
`/preview/` carries `Content-Security-Policy: sandbox` without
`allow-same-origin`. The page runs in an opaque origin of its own, in a tab
or a frame: it can't read the web client's cookie or storage, script its
pages, or call `/api` as the user, which the API refuses as cross-site. The
same sandbox means a page can't use `localStorage`, cookies or a service
worker of its own. The tab doesn't reload when the files change, as the
desktop's preview window does: reload it. The model gets the page's
address on the server's loopback too, for the Browser (Playwright) MCP
server. Settings → Code → Helpers → Web preview turns `show_preview` off.

Saved secrets go in the system keychain when the server's user has one,
under the service `com.haruspex.server`, and otherwise in an encrypted file
in the data folder. A service user with no login session has no keychain,
so the file is what it uses. Before this release the server filed its
keychain entries under the desktop app's service, `com.haruspex.app`, so on
a computer running both, a key saved in one replaced the other's. On its
first start the server copies the ones it saved into its own service and
leaves the old entries for the desktop app.

It starts llama-server from Settings → Inference, as the app does. No page
talks to llama-server, so its CORS lets no page read a reply. Stop it
with Ctrl-C or SIGTERM; it stops its sidecars and MCP servers first.

## What it doesn't do yet

- Anything that needs the desktop window: the window's own Code engine
  (`/api/v1/op`), screen capture and keeping the computer awake.
- Other computers: the Other computers list lives in the desktop app. A
  new device's link has no QR code.
