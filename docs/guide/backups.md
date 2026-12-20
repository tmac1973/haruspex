---
title: Backups
description: Back up Haruspex to a folder on a schedule with a Back up job, what a backup holds and leaves out, and how to keep only the newest few.
---

# Backups

A **Back up** job saves Haruspex to a folder on a schedule. It runs no model, so it works in lean mode too and doesn't wait for one to load.

## Back up on a schedule

1. In the Jobs tab, click **+ New** and pick **Back up**.
2. Under **Where & when**, set **Backup folder** to where backups should go, and set **Schedule** (Daily, say).
3. Under **Back up**, set **Keep**: how many backups stay in the folder. The default is 7.
4. Click **Save**. **Run now** makes one straight away.

Each run saves `haruspex-backup-<date>-<time>.tar.gz` in the folder, then removes the oldest of those beyond **Keep**. It never touches any other file there.

Pick a folder outside Haruspex's data folder. A mounted drive, a network share or a folder a sync app copies elsewhere (Syncthing, Nextcloud, Dropbox) keeps the backup off this computer. The folder has to be there already.

## What a backup holds

On the desktop, a backup holds all of Haruspex: conversations, notebooks and their files, jobs and their runs, memory, settings, skills and everything else in the data folder.

It leaves out what can be fetched again: models, MCP server installs, speech voices, the engines, logs and caches. **Include models** puts the models in too, which can make a backup many gigabytes.

Saved secrets, such as API keys, account passwords and MCP sign-ins, aren't included. Enter them again after a restore.

## On a server

A server user's Back up job saves their own data: the same as `haruspex-server export-user` writes for them. The folder has to be one of their folders (Settings → Users lists them). A server with no users backs up the whole instance, as `haruspex-server backup` does.

## Restore a backup

Haruspex can't restore one of these backups from the window yet. A server's admin restores one with `haruspex-server restore` (the whole instance) or `import-user` (one user's data); see the server documentation.

## Back up only the notebooks

Settings → Notebooks → **Back up…** saves just the notebooks, and **Restore…** puts them back on this or another computer (see the `notebook-files` page).

## What it doesn't do

- It doesn't copy backups anywhere but a folder. Google Drive, SFTP and other places aren't offered yet.
- It doesn't encrypt the backup. Anyone who can read the file can read your conversations and notebooks.
- Cancelling a run doesn't stop a backup that has started: it still finishes.
