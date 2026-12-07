---
title: Loading tools when needed
description: How Chat and the Code tab send a short tool list and load groups of tools such as video editing or an MCP server only when a request needs them, and the Auto, On and Off choices.
---

# Loading tools when needed

Every tool the assistant can use is described to the model at the start of each message. With several integrations on (email, pictures, music, video editing, an MCP server), those descriptions come to about 27,000 tokens before you type anything. That fills a small context window early and makes every reply slower to start.

With **Load tools when needed** on, Chat and the Code tab send the tools used most (web search and pages, reading and writing files, Python, the guide, memory, skills) and list the rest by group in one line each. When a request needs a group, the model loads it first. The same message then starts at about 7,000 tokens.

## Turn it on or off

Settings → General → Load tools when needed:

- **Auto** (default) — on for models above 12B, and for models whose name doesn't give a size. Off for 9B and smaller models, which choose the right group less reliably.
- **On** — always, whatever the model.
- **Off** — every tool is sent with every message, as before.

The choice can't be changed while lean mode is on: lean mode already sends a short fixed list (see the `lean-mode` page).

## The groups

Documents (reading PDF, Word and spreadsheets, writing slides and spreadsheets, downloading files), deleting or moving files and viewing pictures in the folder, email, calendar, contacts, screen capture, cameras, and video editing. A group that a setting has turned off, such as video editing or screen capture, isn't listed. Other tools (pictures, music, speech, video generation) are always sent.

Each MCP server is a group of its own, named after the server: `mcp-notion`, `mcp-github`. Only the tools you switched on for it in Settings → MCP servers load with it.

## What you see

The first time a request needs a group, the steps under the answer usually show a **load_tools** step before the tool itself. That is one extra step. The tools then show as usual, for example **Looking at clips in ep012**. When the model calls a tool of the group straight away with the right details, the tool runs without the extra step.

A group stays loaded for the rest of the turn. A later message loads it again when it needs it.

## What it doesn't do

- It never adds a tool you have turned off, and never removes one you have on: it changes when the model sees a tool, not which tools it has.
- The Shell assistant, jobs, guests on Guest chat and subtasks get their full tool list (lean mode aside, which shortens it everywhere).
- A model that doesn't load a group it needs answers without those tools. If a request about video, email or another group gets a vague answer, name the group ("use the video tools to…") or set this to Off.
