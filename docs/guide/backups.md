---
title: Backups
description: Back up Haruspex to a folder on a schedule with a Back up job or straight away with Back up now, what a backup holds and leaves out, how to keep only the newest few, and how to restore one.
---

# Backups

A **Back up** job saves Haruspex on a schedule: to a folder here, to one on another computer over SFTP (see the `backup-sftp` page), to an S3 bucket (see the `backup-s3` page), or to a folder in your Google Drive (see the `backup-drive` page). It runs no model, so it works in lean mode too and doesn't wait for one to load.

## Back up on a schedule

1. In the Jobs tab, click **+ New** and pick **Back up**.
2. Under **Where & when**, set **Backup folder** to where backups should go, and set **Schedule** (Daily, say).
3. Under **Back up**, set **Keep**: how many backups stay in the folder. The default is 7. To take your saved secrets along, type a **Passphrase** (see below).
4. Click **Save**. **Run now** makes one straight away.

To back up outside the schedule, click **Back up now** beside the job in Settings → General → **Backups**. It runs the job, so the backup goes to the same folder and counts toward **Keep**. A message says when it's done or why it failed.

Each run saves `haruspex-backup-<date>-<time>.tar.gz` in the folder, then removes the oldest of those beyond **Keep**, and touches no other file there. If the clock went back since the last one, the new name repeats its time and adds `-2`. Cancelling a run leaves no partial file and removes no older backup.

Pick a folder outside Haruspex's data folder. A mounted drive, a network share or a folder a sync app copies elsewhere (Syncthing, Dropbox) keeps the backup off this computer. The folder has to be there already.

## What a backup holds

On the desktop, a backup holds all of Haruspex: conversations, notebooks and their files, jobs and their runs, memory, settings, skills and everything else in the data folder.

It leaves out what can be fetched again: models, MCP server installs, speech voices, the engines, logs and caches. **Include models** puts the models in too, which can make a backup many gigabytes.

## Saved secrets and the passphrase

Saved secrets, such as API keys, account passwords and MCP sign-ins, go in only when the job has a **Passphrase**. They're sealed with it inside the backup, and a restore needs it to put them back. Without one they're left out, and you enter them again after a restore. If the keychain can't be read, the run fails and says so.

The passphrase is kept in the system keychain (or Haruspex's encrypted file), never in the job's settings. Keep a copy somewhere safe: nobody can open the sealed secrets without it. **Remove** stops putting secrets in. Deleting the job deletes its passphrase too. A server user's backup holds only their own secrets.

## Encrypt the whole backup

Turn on **Encrypt the whole backup**, under the passphrase, to encrypt everything in each backup with it before it leaves this computer, not only the saved secrets. The file's name then ends in `.tar.gz.enc`, and nobody can read your conversations or notebooks from it without the passphrase. Restoring it needs the passphrase too: lose it and the backup is lost.

## On a server

A server user's Back up job saves their own data: the same as `haruspex-server export-user` writes for them. The folder has to be one of their folders (Settings → Users lists them). A server with no users backs up the whole instance, as `haruspex-server backup` does.

An admin can back up the whole server on a schedule instead: set **What** to **The whole server** under **Back up**. It saves every user's data and the server's settings, as `haruspex-server backup` does, with every saved secret sealed in when the job has a passphrase. Restore it on the server with `haruspex-server restore`; for SFTP, S3 or Drive, download the backup first.

## Restore a backup

1. Go to Settings → General → **Backups**. Each Back up job lists its backups, newest first, whether they're in a folder here, on an SFTP server, in an S3 bucket or in Google Drive.
2. Click **Restore…** beside one. For a file somewhere else, click **Restore another file…** (or **Restore…** when there's no Back up job) and pick it. Haruspex checks it and says when it was made, by which version, and how big it is.
3. If the backup holds saved secrets, type its **Passphrase** to restore them too. Leave it empty to keep the secrets here as they are. An encrypted backup shows only when it was made and its size, and it needs the passphrase.
4. Click **Restore and restart**, then confirm. A wrong passphrase is refused before anything restarts.

Haruspex restarts and puts the backup back before it opens anything. What the backup replaces is moved to `restore-previous-<date>-<time>` in Haruspex's data folder: delete it once you're happy. What the backup doesn't hold, such as models, stays as it is. After the restart a message says whether it worked. A restore that fails changes nothing; one cut short, by a power cut say, is undone at the next start. In its job's history, the run that made the backup says so; any other run going then shows as interrupted.

Restored secrets replace any here with the same name; the others here stay. A backup from a newer version of Haruspex is refused. The file must be outside Haruspex's data folder.

Restore works in the desktop app only, not from a browser. A server's admin restores with `haruspex-server restore` (the whole instance) or `import-user` (one user's data); see the server documentation. A user's own backup from a server can't be restored in the desktop app.

## Back up only the notebooks

Settings → Notebooks → **Back up…** saves just the notebooks, and **Restore…** puts them back on this or another computer (see the `notebook-files` page).

## What it doesn't do

- Without **Encrypt the whole backup**, the backup isn't encrypted. Anyone who can read the file can read your conversations and notebooks.
