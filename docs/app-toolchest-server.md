# App Toolchest for the people on your server

[App Toolchest](https://tmac1973.github.io/app-toolchest/) runs web apps in
containers on a machine of yours. Connect it to
[`haruspex-server`](./server.md) and everyone who signs in there can build an
app in the Code tab, look at its preview and put it online, without a shell or
an App Toolchest account.

Two programs work together, and each has its own job:

- **App Toolchest** builds and serves the apps. It has one account, the
  admin's, and knows nothing about the people on your server.
- **haruspex-server** holds the one sign-in to App Toolchest. It knows who
  made which app, checks that on every request, and pushes people's code for
  them.

You need to be an admin of both. The examples use two names. Put your own in
their place:

| Name                               | What                              |
| ---------------------------------- | --------------------------------- |
| `https://toolchest.home.arpa:8443` | App Toolchest, in network mode    |
| `https://myserver.lan:8788`        | haruspex-server, in your browsers |

## 1. Put App Toolchest on the network

On its own, App Toolchest answers only the computer it runs on. In network
mode it has a name on your network and serves HTTPS. Follow
[Running it for your network](https://tmac1973.github.io/app-toolchest/network)
until you can open its address in a browser on another computer. Three things
from that page matter most here:

- **How apps are addressed.** By default each app gets a name of its own, such
  as `shop.toolchest.home.arpa`, so your DNS needs a wildcard entry. An
  ordinary host entry gives you App Toolchest without its apps. If you can't
  add one, install it with `--ports --network auto`: each app is then served on
  a port of one address, and no DNS setup is needed.
- **The certificate.** App Toolchest signs its own unless you give it one.
  Every device that opens an app has to trust it once.
- **The fingerprint.** The installer prints it at the end. You compare it in
  step 3.

Create the admin account right away. Until you do, anyone on the network can.

## 2. Make sure haruspex-server can reach it

haruspex-server has to find App Toolchest by the same name your browsers use.
What that takes depends on where the two run.

Your browsers have to reach haruspex-server too. If its machine has a firewall,
open port 8788 there, as [Run the container
image](./server.md#run-the-container-image) shows. App Toolchest's own ports are
part of step 1.

### On two machines

Nothing special, as long as the server's machine uses your network's DNS and
App Toolchest's firewall lets it in on port 8443. A container asks the DNS
server of the computer it runs on. To check, from the machine
haruspex-server runs on:

```bash
curl -k https://toolchest.home.arpa:8443/api/info
```

The answer starts with `{"name":"app-toolchest"`. `-k` skips the certificate
check, which is fine for this one question.

### On one machine, haruspex-server in a container

Their ports don't clash: haruspex-server uses 8788, App Toolchest 8443 and 8080. But the container has to be told that App Toolchest's name means the
computer it runs on.

`install-container.sh` does that. It notices an App Toolchest on the same
computer, suggests its address and checks afterwards that the container gets
through, to App Toolchest and to the apps' own names. Set up the DNS wildcard
from step 1 first: under rootless Podman the script looks for it, and gives the
container an internal address of its own so that agents can open the apps'
previews. If haruspex-server is already installed, run the script again with
its folder:

```bash
bash install-container.sh --dir ~/haruspex-server --app-toolchest https://toolchest.home.arpa:8443
```

If you wrote the Compose file or the `docker run` command yourself, add the
host entry by hand. [App Toolchest on the same
computer](./server.md#app-toolchest-on-the-same-computer) has the lines, a way
to test them, and what to do under rootless Podman.

### On one machine, without a container

Installed from the tarball, haruspex-server uses the computer's own DNS, so
there is nothing to set up. The `curl` command above tells you whether the
name works.

### When App Toolchest serves each app on a port

Its address may then be an IP address or a `.local` name.

- **An IP address** works from a container on another machine as it is. On the
  same machine under rootless Podman, `install-container.sh` gives the container
  an internal address of its own, without which it can't reach the host's.
- **A `.local` name** works in a container only on the same machine, where the
  script adds the host entry. A container can't look up `.local` names on the
  network: from another machine, use the IP address or a name your router knows.
- **The address can change** unless the router reserves it. Connect again if it
  does.

## 3. Connect them

Do this once, signed in to haruspex-server as an admin.

1. In the browser you use for this, [trust App Toolchest's
   certificate](https://tmac1973.github.io/app-toolchest/network#trusting-the-certificate).
   The sign-in opens a page there.
2. Open Settings → Code → App Toolchest, type the address and click **Find**.
3. If App Toolchest signs its own certificate, Haruspex shows a fingerprint.
   Compare it with the one from App Toolchest's installer. If they match,
   click **Trust and connect**. Otherwise click **Connect**.
4. Click **Sign in**. On App Toolchest's page, log in, allow **Create new
   apps** and approve.

The section then says **Connected**. The certificate is trusted for this
connection, for the git pushes and, on Linux, by the browser of the Browser
(Playwright) MCP server, so that agents can open previews. It is not trusted
for the whole computer. If Browser (Playwright) is already running, stop and
start it in Settings → MCP servers.

If the page that opens at the end doesn't load, copy its address into the
field that appeared in Haruspex and click **Finish**.

## 4. Choose who may deploy

Nobody but the admins can deploy yet. In Settings → Users, tick **May deploy**
beside a name. It works at once, also in a page that person has open. On the
command line, with the server stopped, it is:

```bash
haruspex-server allow-deploy bob
```

**Apps per person**, in Settings → Code → App Toolchest, says how many apps
each of them can have. It starts at 5 and counts apps that are still being
made. Admins have no limit, and can give somebody an app beyond it.

People don't need **Shell** for any of this. Without it their agent writes the
code and Haruspex pushes it. App Toolchest builds it in the app's container.
The exception is adding npm packages: that needs `npm` to write the lock file,
so an agent without a shell can't do it properly. **Sandboxed** is enough, with
**Allow remote shell access** on in Settings → Remote control. The container
image has Node and npm; on other installs, put them on the server first.

## What to tell people

Everyone who wants to open the apps has to trust App Toolchest's certificate
on their own devices, phones included. Its address with `/certificate` at the
end explains how for each system.

After that it takes three steps:

1. In Code, click **New session** → **New project**, set **Deploy to** to **App
   Toolchest**, and pick a template and a name.
2. Ask the agent for what you want. When it has pushed, the app's menu in the
   session's header opens the preview.
3. Click **Publish** to put it online.

The guide's
[App Toolchest page](./guide/app-toolchest.md)
has the rest, including how to deploy a project they already have.

## Who sees what

|                                              | Its owner | Others who may deploy | Admins |
| -------------------------------------------- | --------- | --------------------- | ------ |
| Open the preview and the live site           | yes       | yes                   | yes    |
| Find the app in Haruspex                     | yes       | no                    | yes    |
| Push, publish, roll back, read logs and data | yes       | no                    | yes    |
| Run commands in the app's container          | no        | no                    | yes    |
| Give it to someone else                      | no        | no                    | yes    |

A few things follow from that:

- **The sites themselves are open.** Previews and live sites have no login of
  their own, so anyone on the network who knows an app's name can visit both,
  and a preview also hands out its source code. An app with something private
  in it needs accounts of its own.
- **Names are shared.** All the apps sit side by side on one App Toolchest, so
  a name someone else has taken is refused. That tells a person the name
  exists, and nothing more.
- **Agents are held to the same rules.** Somebody's agent can use only their
  apps, and tools that reach further are missing from its sessions.
- **Git tokens stay on the server.** They live in haruspex-server's data
  folder, outside every project, and the model never gets to see one.

## When things change

**Someone else takes over an app.** In Settings → Code → App Toolchest, click
**Give to…** beside it. The new owner clones it with **New session** → **New
project** → **Open your app**. The old owner loses access immediately; the
files in their project folder stay.

**Someone may no longer deploy.** Untick **May deploy**. Their apps stay
online and belong to the admins from then on. Ticking the box again doesn't
bring them back, but you can give them out one by one.

**Someone leaves.** **Remove** in Settings → Users does the same with their
apps, even with **Delete their data too**. To take an app off the network as
well, delete it on App Toolchest.

In all three cases Haruspex also replaces the app's git token, so a copy of the
old one is worthless. If App Toolchest is off at that moment, the list says
**Replacing its git token…**, and Haruspex keeps trying until it answers, even
after a restart.

**The certificate changes.** That happens if App Toolchest loses its data
folder. The connection stops with **Certificate changed** until an admin has
compared the new fingerprint and trusted it. Every device then has to trust
the new certificate too.

## Backups

Each program keeps half of the picture. App Toolchest has the apps, their code
and their data; haruspex-server has the record of whose they are. Back up both:
[App Toolchest's data directory](https://tmac1973.github.io/app-toolchest/upgrading#back-up-the-data-directory) and
[Back up and restore](./server.md#back-up-and-restore).

## If something doesn't work

| What you see                                                         | What to do                                                                                                                                                                |
| -------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Find** gets no answer, but the address opens in your browser       | haruspex-server can't look up the name, or a firewall is in the way. Go through step 2 again.                                                                             |
| "answers, but the server behind it doesn't"                          | Its web server runs and App Toolchest doesn't. `systemctl --user status app-toolchest` on that machine says why.                                                          |
| **Offline**                                                          | Start App Toolchest, then click **Check again**.                                                                                                                          |
| The app's address isn't found, though App Toolchest's own page opens | The DNS entry covers only the name itself. It needs the wildcard.                                                                                                         |
| Previews open in your browser, but an agent's connection is refused  | Under rootless Podman, get the newest `install-container.sh` and run it again with the same folder.                                                                       |
| The browser warns about the preview                                  | That device doesn't trust the certificate yet.                                                                                                                            |
| Someone isn't offered **Deploy to**                                  | Tick **May deploy** for them. In a new project it shows once they have chosen a projects folder.                                                                          |
| "This server can't run git in its sandbox"                           | The container lacks an option the sandbox needs, on Fedora and RHEL the one for SELinux. Run `install-container.sh` again, or see [The sandbox](./server.md#the-sandbox). |
| "You already have 5 apps"                                            | Raise **Apps per person**, or delete an app they no longer need on App Toolchest.                                                                                         |
