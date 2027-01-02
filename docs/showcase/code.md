---
title: Code & terminal
description: Build and fix code in a project folder, find your way round a repo, get help in the terminal, and and make 3D models.
---

## Start a new project by typing its name

Name the project and start. Haruspex makes the folder and an empty git repository, and the session opens in it.

Tab: Code
Required settings: Settings → Code → Projects folder

Prompt:

> Set up a small Python command-line tool here that renames photos by the date they were taken. Add a README and commit it.

Example output:

In **New session**, **New project** with the name `photo-renamer` makes `~/projects/photo-renamer`. The agent writes `photo_renamer.py` and `README.md`, runs the tool on a sample folder, and makes the first commit on `main`.

Read more: code, settings-tools

## Build a small web page and watch it live

Ask for a page in your project folder. The agent writes it and opens it in a preview window that reloads whenever its files change.

Tab: Code
Required settings: None

Prompt:

> Mock up a sign-up page in site/ with an email field, a password field and a big button.

Example output:

The agent writes `site/index.html` and `site/style.css`, then a preview window opens on the page. **Phone**, **Tablet** and **Full** in its toolbar show it at each width.

<!-- media: Code session beside the preview window showing the sign-up page at Phone width -->

Read more: web-preview, code, helpers

## Start a web app that is online from the first push

Pick App Toolchest when you name a new project. Haruspex creates the app on your server and opens a session in its starter code, and each push updates a preview you can open on your phone.

Tab: Code
Required settings: Settings → Code → App Toolchest, connected; Settings → Code → Projects folder

Prompt:

> Make a tip calculator with big buttons, push it, and check the preview for errors.

Example output:

In **New session**, **New project** with the name `Tip Calculator` and **Deploy to** set to **App Toolchest** creates the app `tip-calculator` from the static template. The agent edits the starter page, runs `git push toolchest main`, and takes a screenshot of the preview. "It's on the preview, with no console errors. Say the word and I'll publish it."

Read more: app-toolchest, code

## Put a project you already have online

Click **Deploy…** in a session's header to give an existing project an app on your App Toolchest. Its files and history stay as they are until you send the request that's waiting in the message box, and then the agent works out what has to change.

Tab: Code
Required settings: Settings → Code → App Toolchest, connected

Prompt:

> Prepare this project for App Toolchest and push it to the preview.

Example output:

The agent reads the guide for the static template and compares it with the project, a Vite site on the branch `master`. "Two things are missing: the dev server has to listen on port 5173 for other hosts, and `base` must be `/`." It changes `vite.config.ts`, commits, runs `git push toolchest master:main` and checks the preview for errors.

Read more: app-toolchest, code

## Push your own edits without a terminal

Changed a file by hand? Open the app's menu in a session's header and click **Push…**. Haruspex lists what changed, commits the files you pick and waits for the preview. A forgotten `.env` stays out.

Tab: Code
Required settings: Settings → Code → App Toolchest, connected

Prompt:

> Write me a commit message for what I changed in this project.

Example output:

"Round the total up to the next dollar" goes into **Push…** as the message. The list shows `src/main.ts` ticked and `.env` greyed out as "looks like a secret". A few seconds later the dialog says the preview has it, and **Open preview** shows the new total.

Read more: app-toolchest, code

## Publish from the session's header

The header of a session shows its App Toolchest app and whether the preview is ahead of the live site. **Publish** puts one exact commit live, and a failed build leaves the live site alone.

Tab: Code
Required settings: Settings → Code → App Toolchest, connected

Prompt:

> Round the total up to the next dollar and push it to the preview.

Example output:

After the turn, the dot beside `tip-calculator` turns yellow. **Publish** shows `a41c09e7d2 Round the total up` replacing `5be2f03c1a First version`. The build fails on a type error, so **Ask the agent to fix it** puts the log in the message box. The agent corrects the line and pushes, and the second publish goes live.

Read more: app-toolchest, code

## Put your first web app online from a shared server

Got a sign-in on someone's haruspex-server? Name a project, say what you want, and open it on your phone. You need no terminal, no git and no account anywhere else.

Tab: Code, in a browser signed in to haruspex-server
Required settings: An admin ticked Settings → Users → May deploy for you

Prompt:

> Make a page that picks who does the dishes tonight, with a big button. Push it so I can try it.

Example output:

**New session** → **New project** with the name `dishes` and **Deploy to** set to **App Toolchest** makes the app. The agent writes the page and pushes it with `deploy_push`: "It's on the preview. Try the button on your phone." **Publish** in the session's header puts it online for the rest of the house.

Read more: app-toolchest, server-users

## Let the people on your server deploy too

Tick **May deploy** beside someone's name on a shared haruspex-server and they can make, push and publish apps of their own, without a shell or an App Toolchest account. You decide how many each person gets, and can hand an app to someone else.

Tab: Code
Required settings: Settings → Users → May deploy; Settings → Code → App Toolchest, connected

Prompt:

> Make a page where the family can add what we need from the shop, and push it to the preview.

Example output:

Bob signs in, names the project `shopping-list` and sets **Deploy to** to **App Toolchest**. The agent builds the page and pushes it. In the admin's Settings → Code → App Toolchest, `shopping-list` is listed under Bob with links to its preview and live site, and **Give to…** beside it.

Read more: app-toolchest, server-users

## Ask how the apps on your own server are doing

Connect App Toolchest, your own server for web apps on this computer or another one on your network, and the agent can read an app's status and logs and look at its preview.

Tab: Code
Required settings: Settings → Code → App Toolchest, connected

Prompt:

> Which of my App Toolchest apps have changes on preview that aren't live yet? Check the logs of any that look unhealthy.

Example output:

The agent calls `apps_list` and finds that `notes` serves commit `4f1c2ab` on preview and `91d07e3` on live, while `recipes` is up to date. `app_logs` for `notes` shows a clean start, and `preview_screenshot` shows the new tag filter working. "Only `notes` has something to publish: the tag filter."

Read more: app-toolchest, mcp-servers

## Let the agent check its page in the preview window

The agent looks at the page it built, as you see it, and reads the page's console for errors, then fixes what's wrong. Nothing to install.

Tab: Code
Required settings: A model that can see images

Prompt:

> Build a pricing page in site/pricing.html with three plans side by side. Check it at Phone width and fix anything that overlaps or throws an error.

Example output:

With **Phone** picked in the preview window's toolbar, the agent opens the page with `show_preview`, then calls `preview_screenshot` and sees the three plans squeezed into one row. `preview_console` reports `Failed to load img: site/img/badge.svg`. The agent stacks the plans below 600 pixels, adds the missing image, and takes a second picture to confirm.

Read more: web-preview, helpers

## Let the agent try out a form in the preview window

The agent fills in a form it built, clicks through it in the preview window while you watch, and fixes what doesn't work. Nothing to install.

Tab: Code
Required settings: None

Prompt:

> Build a sign-up form in site/signup.html that shows a thank-you message when it's sent. Try it in the preview window with a made-up name and email, and fix whatever breaks.

Example output:

The agent opens the page with `show_preview`, then `preview_read` lists the form's fields as `[e1] textbox "Name"`, `[e2] textbox "Email"` and `[e3] button "Sign up"`. It types into both with `preview_act` and clicks the button. A second `preview_read` still shows the form, and `preview_console` has `Uncaught TypeError: form.reset is not a function`. The agent fixes the script, tries again, and this time the page reads "Thanks, Ada".

Read more: web-preview, helpers

## Keep the agent off your game's art

Drawing the art yourself? Untick **Textures** and **Sprites and icons** in the session's **Extras** menu, and the agent has no tool to make either. Other sessions keep theirs.

Tab: Code
Required settings: None

Prompt:

> Add a snow level to the game. Leave the art to me: list the tiles and sprites it needs, with sizes.

Example output:

The agent writes the level and ends with a list: `tiles/snow.png` (32 px), `tiles/ice.png` (32 px) and `sprites/snowman.png` (64 px), each with the line of code that loads it.

Read more: helpers, textures, images

## Edit a config file outside the project

Let one session's agent read and write files anywhere on your computer, for a task that spans folders, while the rest stay in their own.

Tab: Code
Required settings: None

Prompt:

> Add this project's bin folder to PATH in ~/.config/fish/config.fish.

Example output:

With **Files: anywhere** picked in the session's header, the agent reads `~/.config/fish/config.fish`, adds a `fish_add_path` line and shows the diff. With **Files: folder only** it says the file is outside the folder.

Read more: code, settings-tools

## See what the agent has left to do

On longer work the agent writes its steps down first and ticks them off as it goes, in a list above the message box. You can see what is done, what it is doing and what is left, and say so if a step is wrong.

Tab: Code
Required settings: None

Prompt:

> Add dark mode: a switch in the header, remembered between visits, and every page readable in both. Update the tests and the README.

Example output:

Above the message box, **To-do 2/5** and the list:

- ✓ Find where the colours are set
- ✓ Move them into CSS variables
- ▸ Add the switch and remember it
- · Update the tests
- · Update the README

Told "leave the README to me", the agent takes that step out and goes on with the switch.

Read more: to-do-list, code

## Fix a failing test

Point a session at your project and say what's broken. The agent reads the code, edits it and runs the tests; each edit shows as a diff and each command as a card with its output.

Tab: Code
Required settings: None

Prompt:

> `npm test` fails in parseDate.test.ts since yesterday. Find out why and fix it.

Example output:

```
$ npm test -- parseDate
✗ parses "2024-03-31" as a local date (expected 31, got 30)
```

The agent finds the date was read as UTC, changes `src/parseDate.ts`, and runs the test again until it passes. The diff shows the changed lines with line numbers.

Read more: code

## Take back a turn that went the wrong way

When the agent heads somewhere you didn't want, rewind the session to your message. The files its edits changed since are put back, and your message returns to the input box to reword.

Tab: Code
Required settings: None

Prompt:

> Split the settings page into tabs.

Example output:

The agent breaks `src/Settings.svelte` into three tab components. You'd rather keep one page, so you press **Rewind to here** on your message. The dialog lists `src/Settings.svelte` and the three new files; **Rewind** puts the first back, deletes the others and cuts the conversation back to before your message, which waits in the input box. Anything a command changed, such as an `npm install`, stays.

Read more: code-sessions, code

## Find your way round an unfamiliar project

Ask how something works in a repo you haven't read. The agent searches and reads the files, and answers with file names you can click to open. With the Search helper and a reranker it can ask the code in plain words.

Tab: Code
Required settings: None (optional: Settings → Code → Helpers → Search with a reranker server)

Prompt:

> I've just cloned this. Where does a request come in, and how does it reach the database?

Example output:

Requests start in `src/server.ts:18`, which hands each route to the handlers in `src/routes/` …

- `src/routes/orders.ts:42` checks the input, then calls `OrderStore.save` …
- `src/db/orderStore.ts:10` wraps every query in one connection pool …

Read more: code, helpers

## Ask the shell why your disk is full

The Shell tab is a real terminal with an assistant beside it. In Read-only, the default, it suggests commands as cards; **Run** runs one and sends the output back, and risky ones get a red chip.

Tab: Shell
Required settings: None

Prompt:

> Why is my disk full?

Example output:

Let's see which folders are largest in your home folder:

```
du -h --max-depth=1 ~ | sort -h | tail -15
```

**Paste** · **Run**

After you run it: `~/.cache` holds 38 GB, most of it in old downloads …

Read more: shell

## Let the shell assistant clean up for you

Click the **Read-only** lock to switch a Shell tab to Full access. The assistant then runs commands in your terminal itself, and asks first before a risky one.

Tab: Shell
Required settings: None (click the lock in the Shell sidebar to switch that tab to Full access)

Prompt:

> Clear out the pip and npm caches, then tell me how much space that freed.

Example output:

Commands that look safe run on their own and show in your scrollback. A risky one opens **Run this command?** with **Allow for this session**, **Allow once** or **Deny**.

Freed about 4.2 GB: pip cache 3.1 GB, npm cache 1.1 GB.

Read more: shell

## Install something that needs sudo

The Code tab can't type passwords, so it hands a `sudo` command to you: a Shell tab opens with the command typed in, and the agent reads the result once you press Enter.

Tab: Code
Required settings: None

Prompt:

> Install the SDL2 development libraries so this builds, then build it.

Example output:

**Waiting for you in Shell 2 — press Enter there**

**Go to shell** · **Cancel**

After you press Enter, the agent gets the exit code and output, and carries on with the build.

Read more: code, shell

## Make a 3D model and check it

Ask for a 3D asset. The agent writes code that builds the model, and the 3D helper saves it as a `.glb` and reports its size, parts, problems and a sheet of views. The agent usually checks a few times before it's done.

Tab: Code
Required settings: Settings → Code → Helpers → 3D

Prompt:

> Make a low-poly mana potion for my Godot game, about 30 cm tall, in assets/props/.

Example output:

The agent writes `assets/props/mana_potion.js` and checks it with `check_3d`, which saves `mana_potion.glb` beside it. The report gives its width, height and depth in metres and any floating parts; the render sheet shows front, right, back, left, top and three-quarter views. Open the `.glb` to orbit it in the 3D viewer.

<!-- media: render sheet of the potion, then the .glb orbiting in the 3D viewer -->

Read more: helpers, 3d-helper, viewers

## Turn a picture into a rigged character

Ask for a 3D model of a picture, then for a skeleton. The agent checks the model's size between the two steps, and how it bends at the end. Make weapons and other held items as models of their own.

Tab: Code
Required settings: Settings → 3D generation → 3D models and Rigging models (a llama-toolchest with TRELLIS.2 and SkinTokens), and Settings → Code → Helpers → 3D

Prompt:

> Turn art/goblin.png into a 1.2 m tall model in assets/goblin.glb, then rig it for Godot and check how it bends.

Example output:

The agent calls `generate_3d_model`, sets the height and puts the feet on the floor with `check_3d`, and calls `rig_3d_model`. It answers with the two files, such as `assets/goblin.glb` with 14,694 triangles and `assets/goblin-rigged.glb` with 34 bones, and says the main bones have Godot names. The bend test shows it with its arms raised, sitting and so on, and the agent says where the skin pulls, such as at the armpits.

<!-- media: the picture, the render sheet, the bend sheet, then the rigged .glb in the 3D viewer -->

Read more: 3d-generation, 3d-helper, viewers

## Go from a sentence to an animated character

Describe a character, and the `image-to-3d` skill takes the agent from a drawing to a rigged model with clips, looking at each step before the next. The hammer becomes a model of its own, to attach to the hand.

Tab: Code
Required settings: Settings → Image generation → an image model, Settings → 3D generation → 3D models and Rigging models (a llama-toolchest with TRELLIS.2 and SkinTokens), and Settings → Code → Helpers → 3D

Prompt:

> Make an ogre blacksmith with a big hammer for this Godot game, about 2.3 m tall, with an idle and a wave. Save under assets/.

Example output:

The agent draws the ogre with its arms out and its hands empty, turns the picture into a model of about 15,000 triangles, scales it to 2.3 m, and rigs it with Godot bone names. It shows how the ogre bends, then writes `Idle` and `Wave` and looks at both moving. The hammer is drawn and modelled the same way, without a skeleton. It ends with the files, the seeds it used and how to attach the hammer to the hand bone.

<!-- media: the drawing, the bend sheet, then the ogre waving in the 3D viewer -->

Read more: 3d-generation, skills, viewers

## Build a sea with a boat on it

Ask for water, fog or cloth in a 3D scene, and the agent starts from code that ships with Haruspex instead of writing the hard part from memory. It works for three.js, plain WebGL2 and Godot 4.

Tab: Code
Required settings: None

Prompt:

> /graphics-techniques A stormy sea at sunset in three.js, seen from the top of a cliff, with a small boat riding the waves.

Example output:

The agent copies the skill's ocean and its sample scene into the project, runs it, then changes it: a wind of 20 m/s, the sun just above the horizon, a cliff under the camera, and a boat that rises and tilts with the water. It ends with the settings that change the look most: `windSpeed` for the height of the waves, `foamAmount` for the white caps, and the sun's height for the colour.

<!-- media: the finished sea, from the cliff, with the boat on a wave -->

Read more: graphics-skill, skills

## Hand a 3D character to a stronger model

Keep a local model as the session's model and let a frontier model on OpenRouter do just the 3D work. The agent writes the brief, the delegate builds and checks the asset until it is clean, and the card shows its steps, render sheets and cost.

Tab: Code
Required settings: Settings → Code → Helpers → 3D → Delegate to

Prompt:

> Make a goblin for assets/goblin.glb: about 1.2 m tall, low-poly, with Idle and Walk clips, to match the other characters in assets/.

Example output:

The agent reads the other characters to get their scale and style, then calls `delegate_3d` with path `assets/goblin.glb` and a task naming the height, style, pivots and clips. The delegate writes `goblin.js` and `goblin.anim.js`, checks them with `check_3d` until both clips pass, and writes `goblin.glb`. It runs in the background, so you can keep talking to the agent meanwhile. When it finishes, the agent gets its report, "Final check: clean.", the files and the cost, and wires the goblin into the scene.

<!-- media: the delegate's card with its steps, render sheet and cost, then goblin.glb walking in the 3D viewer -->

Read more: 3d-delegate, 3d-helper, helpers

## Work on a branch without touching your checkout

Tick **Work in a new worktree** when you start a session. It works in its own folder on a new branch, so your checkout stays as it is. Merging back is ordinary git.

Tab: Code
Required settings: None (a git repository)

Prompt:

> Try switching the config loader from JSON to TOML and see what breaks.

Example output:

The session works in `myapp-worktrees/session` on a new branch `session`, starting from the last commit. The agent sets up dependencies first, then makes the change and runs the tests there.

Read more: code-sessions, code

## Keep an eye on the PR a session opened

When a session opens a pull request, its header shows the PR's number with a dot for its checks. Haruspex keeps checking GitHub, so you see a failing check without leaving the app, and Auto-fix can hand it back to the session.

Tab: Code
Required settings: gh signed in to github.com, or GitHub started in Settings → MCP servers

Prompt:

> Make the change on a new branch, push it, and open a pull request.

Example output:

The agent creates `fix-date-parsing`, commits, pushes and runs `gh pr create`. When the turn ends, **#214** appears in the header after the branch name, with a grey dot while CI runs. A few minutes later the dot turns red. A desktop notification says "#214 Fix date parsing: Failed: e2e-ui". Clicking the badge lists `e2e-ui` under **Failing**, and clicking that opens its log on GitHub.

Tick **Auto-fix** in that menu and you don't have to read the log yourself. The session wakes with an `[Auto-fix]` message holding the failed part of the `e2e-ui` log, fixes the test, commits and pushes. The dot goes grey, then green.

<!-- media: the session header with the PR badge, and its menu listing a failing check -->

Read more: code-prs, code-sessions

## Hand parts of a big question to subtasks

List several asks and the agent can hand each to a subtask: a sub-agent that looks into one thing and reports back, so the session's context stays small. Each shows as a card with its steps and report.

Tab: Code
Required settings: None (Settings → Code → Subtasks → Read and write lets them change files too)

Prompt:

> Before I refactor the cache:
>
> 1. Find every caller of `getCached`.
> 2. Work out how the tests mock Redis.
> 3. List the config keys the cache reads.

Example output:

Three subtask cards run, then fold away behind **Show N steps** with a **Report** each. The agent sums them up:

- `getCached` is called from 7 places, all in `src/api/` …
- Tests swap Redis for an in-memory map in `test/setup.ts` …

Read more: code-subtasks

## Have the agent set up a GitHub requests job for this repo

In a Code session on your checkout, ask for the job that acts on `/haruspex` comments. The agent reads the repository's name from its `origin`, asks about the daily limit, and opens the job in the Jobs tab with the repository and checkout filled in. You set a schedule and save it.

Tab: Code
Required settings: Settings → MCP servers → GitHub, started

Prompt:

> Watch this repo for /haruspex comments on its issues.

Example output:

The agent asks one question, "How many requests a day?", then answers:

> The GitHub requests job is open in the Jobs tab, watching `you/notes` from `/home/you/src/notes`, up to 5 requests a day. Set **Schedule** to **Every hour** and save it. Then comment `/haruspex investigate` or `/haruspex fix` on an open issue.

Read more: github-requests, jobs

## Ask Haruspex to look into an issue from your phone

Comment on an issue in one of your repositories, from GitHub's app or anywhere else. Haruspex picks it up within a few minutes, reads the code in a fresh worktree of your checkout and posts what it finds on the issue.

Tab: Home
Required settings: Settings → MCP servers → GitHub, started; Home → Add card → GitHub requests… with the repository and your checkout of it

Prompt:

> /haruspex investigate the export button does nothing on Safari since 2.3

Example output:

A comment appears on the issue: **Haruspex** · Picked up on `desk`. Investigating. A few minutes later a second one follows:

> **What the issue reports**: clicking Export on Safari does nothing.
>
> **Where it happens**: `src/export/download.ts:31`, where the file is saved with `showSaveFilePicker`.
>
> **Likely cause**: Safari has no `showSaveFilePicker`, and the call throws before the fallback runs. Fairly sure: 2.3 is when the picker was added.
>
> **Suggested fix**: check `'showSaveFilePicker' in window` first, and use the `<a download>` path otherwise.

Read more: github-requests, job-types

## Ask Haruspex for a draft PR that fixes an issue

Comment `/haruspex fix` on an issue. Haruspex plans the change, has a coding job make it in a worktree with the network off, runs the project's tests itself, and opens a draft pull request when they pass.

Tab: Home
Required settings: Settings → MCP servers → GitHub, started; Home → Add card → GitHub requests… with the repository and your checkout of it

Prompt:

> /haruspex fix add a test for the empty-file case too

Example output:

**Haruspex** · Picked up on `desk`. Working on a fix. Later, when the coding job and the tests have finished, a second comment:

> Opened https://github.com/you/notes/pull/42.

The draft pull request is titled "Fix #17: Export crashes on an empty file", says `Fixes #17`, and lists the commits on `haruspex/issue-17`.

Read more: github-requests, job-types
