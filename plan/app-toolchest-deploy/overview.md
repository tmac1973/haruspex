# New Projects and App Toolchest Deploys — Project Overview

This is the haruspex half of a two-repo project. The server half is `plan/templates-export-haruspex/` in the app-toolchest repo. "App Toolchest" is the web app host at `tmac1973/app-toolchest`. It is not Llama Toolchest, the model server that haruspex code already calls `toolchest`.

## Problem

Starting a Code session in haruspex assumes that a project folder already exists. To begin something new, the user leaves haruspex, makes a folder, perhaps runs `git init`, and comes back to pick it.

Publishing is a separate problem. App Toolchest can host what the agent builds, and haruspex can connect to it as a remote MCP server, but the user has to add the server by hand, turn on its tools, and get the agent to create an app and wire up the git remote. That remote contains a token, which today passes through the model's context, and the model may be a cloud model.

## Goals

- Settings → Code has a **Projects folder**.
- The New session dialog has two modes: **New project**, which takes a name and creates the folder, and **Existing folder**, which works as the dialog does today.
- A new project with no deploy target is an empty git repository on a `main` branch.
- The dialog has a **Deploy to** choice. With App Toolchest selected, the user also picks a template.
- App Toolchest has its own setup in Settings: one server, found automatically on this computer or typed as a LAN address, with one browser sign-in.
- Haruspex creates the app, waits for it, and sets up the git remote itself. The model never receives the git token in a tool result or prompt.
- The deploy target belongs to the project folder. New sessions in that folder pick it up, and a session without one can add it from its header.
- The session header shows the deploy target, links to the preview and live sites, and has a **Publish** button.
- The agent works on the preview without asking. Promote and rollback ask the user every time.

## Non-goals

- More than one App Toolchest server.
- Deploy targets other than App Toolchest.
- New projects or deploys through **Where**, on another computer. Those sessions keep today's folder field.
- Managing App Toolchest itself from haruspex: backups, restores, exports, grants and deleting apps stay in its own web UI.
- Installing App Toolchest from haruspex.
- Changing how other MCP servers are added or approved.

## Users & primary flow

The user runs haruspex as a desktop app, or uses the browser client of a `haruspex-server`. App Toolchest runs on the same computer or on the LAN.

First time:

1. In Settings → Code, the user sets the projects folder.
2. In the App Toolchest settings, haruspex offers the server it found on this computer, or the user types an address. The user signs in once in the browser and allows haruspex to create apps.

Each new project:

1. The user clicks **New session**, types a name, sets **Deploy to** to App Toolchest and picks a template.
2. Haruspex creates the app, shows progress, and puts the starter project in `<projects folder>/<name>` with its git remote connected.
3. The session opens. The agent builds, pushes to the preview and checks the result without asking.
4. The user opens the preview from the header, then clicks **Publish**, or approves the agent's request to promote.

An existing project follows the same path from **Existing folder** or from the session header. Haruspex creates an empty app, and the agent adapts the project to the template before the first push.

## Constraints

- The stack stays as it is: Tauri 2, SvelteKit 5, `haruspex-core`, `haruspex-services` and `haruspex-server`. Logic that both the desktop app and the server need lives in the two crates, not in the window.
- The dialog must keep what it does now: worktrees, Windows and WSL folders, the last folder used, and **Where**.
- The MCP HTTP client stops a request after 60 seconds. App creation and promotion therefore need the job tools from the app-toolchest plan.
- The first release works with the job phase of App Toolchest and its PocketBase template. Import and further templates appear when the server reports them, with no haruspex release needed to list a new template.
- Creating a folder never overwrites or reuses one that exists.
- LAN addresses use plain HTTP, and the settings page says so.
- User-facing text always says "App Toolchest" in full.
- The guide pages in `docs/guide/` change with the behaviour.

## Success criteria

- With a projects folder set, typing a name and pressing Enter opens a session in a new git repository.
- A name that already exists in the projects folder gives a clear error and changes nothing on disk.
- Every folder flow that works today still works, including worktrees, WSL and sessions on another computer.
- From a signed-in state, the New session dialog produces a session whose first `git push` updates a live preview, with no setup by the user or the agent.
- The git token appears in no message, tool result or prompt sent to the model.
- Promote and rollback always ask, also with **Auto-approve commands** on. Screenshots, logs and an ordinary push do not ask. A push asks only when it is forced, or when preview and live still share a database and the push could change live data.
- A second session in the same folder shows the same deploy target.
- If App Toolchest is stopped or unreachable, the dialog says so, and a session without a deploy target still starts.
- The same new-project and deploy flow works in the browser client of `haruspex-server`.

## Decisions

- **Plan split** → Two linked plans, one in each repo.
- **Order** → Haruspex first: it starts as soon as App Toolchest has job-based create and promote.
- **Dialog layout** → Two modes, New project and Existing folder, with Deploy to below both. The last mode is remembered.
- **New folder contents** → An empty git repository when there is no deploy target.
- **Server location** → One App Toolchest server, local or LAN.
- **Agent autonomy** → Preview is free, live asks.
- **Adding a deploy target later** → From the dialog or the session header. The target belongs to the project folder.
- **Existing projects** → An empty app, and the agent adapts the project to the template.
- **Other hosts** → The desktop app and `haruspex-server`. Sessions started through **Where** are unchanged.
