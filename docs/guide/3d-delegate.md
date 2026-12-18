---
title: The 3D delegate
description: Hand 3D modelling in the Code tab to another model with delegate_3d — setting the model, the files it writes, its round and cost limits, the final check and its report.
---

# The 3D delegate

The 3D delegate lets a Code session hand 3D modelling to a different, usually stronger, model. The session's own model keeps reading code, running tests and talking to you; the delegate sees only the 3D brief and its own checks, so you pay a frontier model only for the 3D work. It is part of the 3D helper: see the `3d-helper` page for `check_3d`, which the delegate uses, and the `helpers` page for all helpers.

## Set a delegate model

Turn on the 3D switch in Settings → Code → Helpers, then set:

- **Delegate to**: the model, picked as for a job: **Remote server** (any OpenAI-compatible server, a llama-server on this computer included) or **OpenRouter (cloud)**, then **Save**. Pick **None** and **Save** to turn the delegate off.
- **Rounds per asset**: the most model calls one asset may take, 5 to 500. The default is 80.
- **Cost limit per asset**: the most one asset may spend, in dollars. **Unlimited**, the default, sets no limit.

With no delegate model, the agent has no `delegate_3d` and uses `check_3d` itself, as before. The delegate's model must call tools, or it can't run its checks.

## Use a different delegate in one session

With the 3D helper on, a session's **Extras** menu shows its **3D delegate**. **Change…** opens the same picker with a **Settings** choice first. Pick a model to use it in that session only, marked "this session"; **None** turns the delegate off there, so the agent builds 3D assets itself with `check_3d`; **Settings** puts the session back on Settings → Code → Helpers → 3D. **Save** applies the choice. Two sessions can each hand work to a different model. The round and cost limits always come from Settings, and a change applies from the next message.

## Ask for an asset

Ask as usual: "make a goblin with a walk cycle for assets/goblin.glb" (for a `.glb`), or "build a hero module at src/models/hero.js" (for native Three.js without a `.glb`). The agent calls `delegate_3d` with:

| Argument | What it does                                                                          |
| -------- | ------------------------------------------------------------------------------------- |
| `path`   | where the `.glb` goes, or a `.js`/`.mjs` path for a native Three.js module (required) |
| `task`   | what to make: size in metres, style, engine, clips, what it must fit (required)       |
| `images` | up to 3 reference pictures in the project: PNG, JPEG or WebP, 8 MB each               |
| `label`  | the card's name; otherwise "3D: " and the file name                                   |
| `wait`   | wait for the report in the same turn, when the next step needs the finished asset     |

The delegate starts with an empty context. It can't see the conversation, so the agent writes the task in full. It can list, read, search and look at images anywhere in the project, and run `check_3d`. With a `.glb` path, it writes the build module beside it (`goblin.js`), the `.glb`, and an animation module (`goblin.anim.js`) only when the task asks for clips. With a `.js`/`.mjs` path, it runs in native Three.js mode (`check_3d` with `glb: false`) and writes `hero.js`, and `hero.anim.js` for clips, with no `.glb`. Any other write is refused. It has no shell, web or subtasks.

It runs in the background: the agent's turn goes on, or ends, and you can keep talking. The report arrives as a new turn, shown as **Subtask finished**, which the agent answers. With `wait`, the turn waits for the report instead. While it runs, its files belong to it: the agent, other sessions on the folder, and a second `delegate_3d` call can't write them.

To change an asset, the agent calls again with the same path once the first call has finished. The delegate is told the modules exist, and edits them.

## When it's done

The delegate runs `check_3d` as soon as its module builds, then after each change, until it reports no errors. When it stops, Haruspex runs the same check on the files on disk. If that fails, or the module was never written, the delegate is sent back once to fix it. At the round or cost limit it stops and gives its report without another check of its own. The agent is told which limit stopped it, and doesn't start another delegate on that asset unless you ask.

The agent then gets the delegate's report (files, size, parts, clips, problems left, what it assumed), **Final check: clean** or **Final check: errors remain** with the errors, the files written and the cost. The final render sheet comes with it when the session's model reads images.

## Follow it

Each call shows as a subtask card with its steps, the newest render sheet, and the tokens and cost so far. At the end the card shows the final render sheet. **Stop** on the card stops it, and so does closing the session. The turn's Stop stops it only when the turn waits for it. Its tokens and cost count toward the session's total.

It counts toward the 8 subtasks a turn may start, but follows Settings → Code → Helpers → 3D, not Settings → Code → Subtasks.

## What it doesn't do

- Only the Code tab: not Chat, the Shell, jobs or the 3D models job.
- It writes no textures, but can use PNGs already in the project.
- It keeps nothing between calls: each starts fresh from the files.
- A shell command can still change its files while it runs; only the file tools and `check_3d` are held off.
- The cost limit counts what the server reports after each call, and is checked between calls, so one large call can go past it. A server that reports no cost has none to limit.
- Its `check_3d` and final check need the Haruspex window open, or a Chromium-family browser.
- Rewind doesn't undo what a background delegate wrote.
- A report that arrives while no window has the session open is lost.
