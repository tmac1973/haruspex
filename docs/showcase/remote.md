---
title: Remote & sharing
description: Let people on your network chat with your Haruspex, and use it from your other computers or from a script.
---

## Let someone chat from their phone

Turn on guest chat and share the link or QR code. Guests chat in a browser using your computer's model, with web tools only.

Tab: a phone or tablet's browser on your network
Required settings: Settings → Guest chat → Let people on your network chat with this Haruspex

Prompt:

> What's a good vegetarian dinner I can make in 20 minutes?

Example output:

The guest's browser shows a small chat page with the answer, plus **Listen**, **Stop** and **New chat**. Their conversation appears in your sidebar under their name.
<!-- media: guest chat page on a phone, next to the QR code in Settings → Guest chat -->

Read more: guest-chat

## Use your Code sessions from another computer's browser

Turn on Remote control and open its page on your laptop. Follow a session, send messages and answer its prompts; turns still run on the main computer.

Tab: a browser on your other computer
Required settings: Settings → Remote control → Let your other computers use this Haruspex; Who can connect

Prompt:

> Run the tests again and fix whatever still fails.

Example output:

The page lists your Code sessions, open ones first. The session runs on the main computer, and a **Run this command?** prompt shows on the page for you to answer.
<!-- media: Remote control page in a laptop browser following a Code session -->

Read more: remote-control, code-sessions

## Download what the agent made to your laptop

Click the folder in a Code session's header to look through its files. Read one, download it, or take a whole folder as a zip.

Tab: a browser on your other computer
Required settings: Settings → Remote control → Let your other computers use this Haruspex, or an account on a haruspex-server

Prompt:

> Build the game for the web, and tell me which folder it's in.

Example output:

The agent runs the build and answers that the game is in `dist/`. Click the folder's name in the header, then the arrow beside `dist` to download `dist.zip`. A zip of the whole project leaves out `.git` and what Git ignores.

<!-- media: a Code session's files in a laptop browser, with the download arrow beside dist -->

Read more: remote-control, code

## Preview a page and get its icons from your laptop

Ask for a web page from your laptop's browser. The main computer draws the icons and writes the page, and **Preview** opens it in a new tab on the laptop.

Tab: a browser on your other computer
Required settings: Settings → Remote control → Let your other computers use this Haruspex; Settings → Image generation → Add model

Prompt:

> Make a landing page for my bakery in site/, with three 64 px icons: bread, cake and coffee. Show me the page.

Example output:

The agent saves `site/icons/bread.png`, `cake.png` and `coffee.png`, writes `site/index.html` and calls `show_preview`. Click **Preview** on the "Previewed" step to open the page in a new tab. Reload the tab after each change.

<!-- media: the bakery page in a laptop browser tab beside the Code session -->

Read more: remote-control, web-preview, images

## Carry on another computer's sessions and chats

Each Haruspex can show your other computers' Code sessions and chats under On <name>. Open one and keep going; it still runs on the computer it belongs to.

Tab: Code or Chat
Required settings: Settings → Remote control on the other computer; Settings → Remote control → Other computers → Show my other computers here; a second computer running Haruspex

Prompt:

> Where did we get to with the login page?

Example output:

The session is listed under **On desktop** and marked **Runs on desktop**. Prompts its turns wait on open here, marked **On desktop**, and what you allow applies there.
<!-- media: Code tab with a section "On desktop" and the Runs on badge -->

Read more: other-computers, remote-control

## Share a home server with your household

Run haruspex-server on a box at home and give each person their own sign-in. Admins manage the users and settings; everyone else just uses it.

Tab: a browser on any computer or phone on your network
Required settings: haruspex-server; Settings → Users → Add a user… from an admin's browser, or `haruspex-server add-user NAME`

Prompt:

> Plan a week of packed lunches that the kids will actually eat.

Example output:

The browser asks for a name and password, then opens the app as that person. Settings → Users lists everyone with an **Admin** box, **New password…** and **Remove**, which can delete their data too. For people who aren't admins it also has **Shell** (off, a sandboxed terminal, or their own login over ssh) and **Folders…**. Each device in Settings → Remote control shows whose it is.
<!-- media: Settings → Users with two people, and the sign-in form on a phone -->

Read more: server-users, remote-control

## Give your household a place for its own web apps

Put App Toolchest next to haruspex-server and everyone you allow can build web apps and put them online on your network. One sign-in, yours, serves them all, and nobody can touch another person's apps.

Tab: a browser signed in to haruspex-server as an admin
Required settings: App Toolchest in network mode; Settings → Code → App Toolchest, connected; Settings → Users → May deploy

Prompt:

> Which apps are on our App Toolchest, and is any of them failing?

Example output:

After **Find**, Haruspex shows the certificate's fingerprint, which matches the one App Toolchest's installer printed. **Trust and connect**, **Sign in**, and a tick on **May deploy** for Bob and Eve. A week later Settings → Code → App Toolchest lists `shopping-list` under Bob and `dishes` under Eve. The agent calls `apps_list`: "Two apps, both running."

Read more: app-toolchest, server-users

## Share a household's GitHub, and add a server of your own

On haruspex-server, an admin ticks **Everyone** on a server so the whole household can use it. Anyone else can add a remote server of their own, with their own token or sign-in, and nobody else sees it.

Tab: a browser signed in to haruspex-server
Required settings: Settings → MCP servers → Available in → Everyone, as an admin; Settings → MCP servers → Add a remote server, as anyone else

Prompt:

> Which of my issues are due this week, and is anything on the family repo waiting for me?

Example output:

The answer draws on two servers: the shared GitHub an admin set up, and the remote server this person added and signed in to. In Settings → MCP servers they see the shared one greyed out and their own with **Sign out**, **Stop**, **Tools** and **Remove**. Someone else in the household sees only the shared one.
<!-- media: Settings → MCP servers as a user who isn't an admin, a shared server and one of their own -->

Read more: server-users, mcp-servers

## Drive Haruspex from a script

Send operations to Remote control's HTTP API with a token: start chats and sessions, run jobs, or read Home's cards.

Tab: a script on another computer
Required settings: Settings → Remote control → Add a device… → Token for a script; Advanced → Copy certificate

Prompt:

> curl --cacert haruspex.pem -H "Authorization: Bearer $TOKEN" -d '{"type":"jobs.run","jobId":"…"}' https://desktop:8788/api/v1/op

Example output:

```json
{ "value": { "runId": "…" } }
```

Follow the run with `GET /api/v1/events`, which sends `job-run` as its status and steps change.

Read more: remote-control-api, remote-control

## Free the graphics card from a script

Before a game or a render, have a script stop the local model server and the bundled image engine, then start the model again afterwards.

Tab: a script on this or another computer
Required settings: Settings → Remote control → Add a device… → Token for a script, with Drive

Prompt:

> curl --cacert haruspex.pem -H "Authorization: Bearer $TOKEN" -d '{"type":"imageEngine.stop"}' https://desktop:8788/api/v1/op

Example output:

```json
{ "value": { "stopped": true } }
```

`inference.stop` does the same for the local model server. Later, `inference.start` loads the model again, and `inference.server` says when it's `ready`.

Read more: remote-control-api-settings, remote-control-api

## Talk with your own page or script

A page on a wall tablet, or a script on a small computer with a microphone, can use Haruspex to hear and to speak. Ask first whether it can, then open the WebSocket `/api/v1/voice`: the microphone's sound goes up, and what was said and the speech come down.

Tab: a script on this or another computer
Required settings: Settings → Remote control → Add a device… → Token for a script, with Drive; Settings → Audio

Prompt:

> curl --cacert haruspex.pem -H "Authorization: Bearer $TOKEN" https://desktop:8788/api/v1/voice/ready

Example output:

```json
{ "ready": true, "reason": null }
```

When it can't, `reason` says why.

Read more: remote-control-api-voice, remote-control-api

## Add an MCP server from another computer's browser

Open Settings → MCP servers on the Remote control page and add a server from the catalog, pasting its token if setup asks. It installs and runs on the main computer, so its tools are there for every turn.

Tab: a browser on your other computer
Required settings: Settings → Remote control → Let your other computers use this Haruspex; Settings → MCP servers

Prompt:

> What issues are open on my project's GitHub repository?

Example output:

The GitHub server installs with a progress bar and its card shows **Running** with its tools. The answer lists the open issues, read through the server on the main computer.
<!-- media: Settings → MCP servers in a laptop browser, a catalog server installing -->

Read more: mcp-servers, remote-control
