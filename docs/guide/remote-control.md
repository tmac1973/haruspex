---
title: Remote control
description: Use your Code sessions and chats from your other computers' browsers or from scripts, letting trusted computers in without a token, or each device with its own token.
---

# Remote control

Remote control lets your other computers use this one's Code sessions and chats, from a browser, from their own Haruspex (see `other-computers`), or from a script (see `remote-control-api`). Turns run here, with this computer's files and models. Off by default, and needs Haruspex open.

It is not the same as Guest chat (see the `guest-chat` page), which lets other people chat with your Haruspex. Remote control is for you.

## Turn it on

1. Open Settings → Remote control.
2. Turn on **Let your other computers use this Haruspex**.
3. Choose **Who can connect** (below).

Allow port 8788 through the firewall.

## The certificate warning

The page uses HTTPS with a certificate Haruspex makes itself, so a browser warns on the first visit. Check that the SHA-256 fingerprint in its certificate details matches Settings → Remote control → Advanced → Certificate, then continue; the browser remembers. Expect it again yearly, or after a new link address.

## Who can connect

- **Devices with a token**: only devices you add. Click **Add a device…**, give it a name, choose what it may do, and click **Create link**. Open its link on that computer, or scan the QR code: it works once, within 10 minutes, and the browser stays signed in. For a script, open **Token for a script**. Neither is shown again.
- **These computers**: the computers you list, by name or IP address, connect without a token. Names are looked up on your network; the list shows where each points.
- **My whole network**: any computer on your local network connects without a token. Only for a network you trust.

With either of the last two, open the address shown under **Open on your other computer** on that computer. Those computers can do everything a device can, except change settings: tick **Let them change settings** to allow that too (scripts only; see `remote-control-api`). Devices with a token work in every mode.

Each device with a token has its own permissions: **Read** (list and follow sessions), **Drive** (start, send, steer and stop), **Approve** (answer **Run this command?** and the agent's questions) and **Settings** (off for a new device, which then sees Settings without changing it; on haruspex-server, every setting). **New link** gives a device a fresh link and a new token; **Revoke** cuts it off at once.

On a haruspex-server with users, everyone signs in with a name and password (see `server-users`).

## Use it from a browser

The page lists your Code sessions, the open ones first. Pick one to follow it, send messages, steer or stop a turn, and answer what a turn asks: commands, the agent's questions, MCP tools, skill writes (edit the file first if you like) and whether to use a repo's instructions. **New session** starts one in a folder on this computer, in a new worktree if you tick it; on Windows, pick This PC or a WSL distro first.

Attach pictures with 📎 or a paste, up to 8 a message. `/name` runs a skill, and `/compact`, `/skills` and `/new` work as in the Code tab (see `code-sessions`). File names in a session are links: click one to read the file (not edit it). Click a picture in a message for full size. A picture, song or clip made in the background shows its card, with Stop; its chat or session hears when it ends.

**Home**, first in the switch atop the list, shows this computer's Home band and cards, read-only (see `home`); tap a Code session to open it. **Notebooks** reads, searches and edits your notebooks (see `notebooks`).

In lean mode (see `lean-mode`) the page shows Chat only, with a **Lean mode** label; turn it off at this computer.

**Chat** shows your chats, newest first. Open one to read it or carry it on; its working folder, Python sandbox and memory work as usual, and this computer stays on its chat. Chats answer at once, and sending to one that's answering steers it (see `chat-conversations`); each is marked Writing, Waiting or New. You can stop, continue or retry a reply, edit one of your messages, and answer **Run this Python?**, **Remember this?**, **Take a screenshot?** and **File already exists** from the page.

## Advanced

- **Port**: 8788; guest chat shares it.
- **Listen on all networks**: on, so other computers can reach it; **These computers** or **My whole network** turns it on. Off, only this computer (or a proxy on it) can use it, even with guest chat on.
- **Link address**: the address other computers use to reach this one, if it isn't the one shown, for example a name your router gives it. Links use it, and the page accepts it as this computer's name.
- **Certificate**: its fingerprint, and **Copy certificate** for a script.

## Remote shell access

In Settings → Remote control, **Allow remote shell access** is off by default. Turn it on to use the **Shell** tab from a browser, and for remote Code sessions to run commands.

## What it doesn't do

- Change who connects or what this computer runs: Remote control, accounts, custom MCP servers, proxies, cameras, skill folders, the Python sandbox and program paths are set on this computer.
- Work outside a project folder: not the home folder, a top-level folder or Haruspex's data.
- Open file pickers: folder pickers list this computer's folders, and **New folder** makes one where you are; files upload or download.
- Hand a command to this computer's Shell tab; the agent tells you what to run.

## Security notes

- Traffic is encrypted. Checking the fingerprint on the first visit is what tells you it's this computer you reached.
- Tokens are stored only as hashes, so Haruspex can't show one again.
- Ten wrong tokens or passwords in a minute from one address block it for the rest of the minute.
- Web pages on other sites can't use it, even from a trusted computer: requests must come from the page itself and name this computer.
