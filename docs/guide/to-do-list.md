---
title: The agent's to-do list
description: The Code tab's To-do list helper — where the agent's steps show, when it writes a list, switching it off in Settings or for one session, and what a long session or a rewind does to it.
---

# The agent's to-do list

In the Code tab, the agent can write down the steps of longer work and tick them off as it goes. The list shows above the message box, so you can see what is done, what it is doing now and what is left.

## Read the list

**To-do 2/5** is how many steps are done. Below it, **✓** marks a finished step, **▸** the one in progress and **·** one still to do. Click the line to fold the list; folded, it shows the step in progress. Each update is also a step in the conversation: **To-do list: 2 of 5 done**.

When a turn ends, a list with work left stays, for example when you pressed **Stop** or the agent has a question. A finished list goes, and so does one that the next turn didn't touch.

## Get a list

The agent decides. It is told to write one for work of three steps or more, and none for a question or a small change. To be sure of one, ask: "make a to-do list first". To change the plan, say so while it works; you can't edit the list yourself.

## Switch it off

It is on from the start.

- For one session: untick **To-do list** in **Extras** in the session's header.
- For every session that hasn't chosen for itself: Settings → Code → Helpers → To-do list.

Either applies from the next message. Off, the agent has no list tool, and its prompt is a little shorter.

## In a long session

When a long turn fills the model's context, Haruspex leaves out the oldest messages but keeps the newest list while it has work left. When older turns are summarised, the open list is copied into the summary. See the `context` and `code-sessions` pages.

The list is part of the conversation. A fork has it, and **Rewind to here** brings it back to what it was then.

## What it doesn't do

- The list is what the agent says it did. A ticked step is not a check: look at the diffs and the test output.
- It doesn't start or schedule work, and nothing in Haruspex acts on it.
- A small model may forget to update it.
- It is for Code sessions only: not Chat, the Shell, or subtasks. An Autonomous coding job has a checklist of its own (see the `job-types` page), and notebooks have checklist cards you can edit (see the `notebooks` page).
