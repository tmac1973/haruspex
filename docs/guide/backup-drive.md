---
title: Back up to Google Drive
description: Send Back up job backups to a folder in your Google Drive, signed in with your own Google client, restore one from Drive, and what it doesn't do.
---

# Back up to Google Drive

A Back up job can send its backups to a folder in your Google Drive. It signs in with a Google client you make for your own account, and asks only for the files Haruspex makes: it can't see or change anything else in your Drive. The rest works as for a folder here (see the `backups` page): the same file names, **Keep**, the passphrase, **Run now** and **Back up now**.

## Set it up

1. Make a Google client for yourself, as the `google-workspace` page describes. If you added the Google Workspace card in Settings → MCP servers with a client of your own, the job can use that one.
2. Turn on the Google Drive API in that client's Google Cloud project: in the Google Cloud console, go to **APIs & Services** → **Library**, find **Google Drive API** and click **Enable**. A project made for the Workspace card doesn't have it on. Without it, the sign-in works but every backup is refused.
3. In the Jobs tab, open the Back up job (or make one with **+ New** → **Back up**).
4. Under **Back up**, set **Save to** to **Google Drive**.
5. **Folder** is the folder's name at the top of My Drive. Empty is `Haruspex backups`. Haruspex makes it the first time.
6. Click **Sign in** to use the Workspace card's client, or **Sign in with a client file…** (**Use a client file…** when the card has one) to choose a client's JSON file. Google's page opens in your browser: sign in and allow access. If you close that page instead, click **Cancel** to stop waiting; otherwise the sign-in gives up after 5 minutes. The sign-in is kept in the system keychain, not in the job.
7. Click **Test connection**. Haruspex finds or makes the folder, checks it takes a file, and says how many backups are there.
8. Click **Save**.

A Drive job needs no folder here, so **Where & when** shows only **Schedule**. Requests go through the proxy in Settings → Network, when one is set. Signing in needs the desktop app; a job signed in there still runs on its schedule.

## How a backup is sent

The backup streams to Drive as a resumable upload, in 32 MB pieces, so it needs no room on this computer beyond a copy of the database. A piece that fails is sent again from where Google got to. The backup appears in Drive only once the upload is whole. A run that fails or is cancelled stops the upload and keeps every older backup.

After a backup, the oldest beyond **Keep** go to Drive's trash. Drive deletes them for good after 30 days, and until then they still count against your Google storage. Nothing else in the folder is touched.

## Restore from Drive

Settings → General → **Backups** lists the backups in the Drive folder under the job, newest first. Click **Restore…** beside one, type its **Passphrase** if it holds saved secrets, then **Restore and restart**. Haruspex downloads it into its data folder first, so this computer needs room for it, then restarts and restores it as it would a file here (see the `backups` page). The download is removed once the restore has run.

## Problems

- **The Google Drive API is off**: turn it on as in step 2. The message links to the page for your project.
- **Google refused the saved sign-in**: you removed Haruspex's access in your Google account, or the client was deleted. Sign in again in the job's Back up section.
- **Your Google Drive is full**: make room, or lower **Keep** and empty the Drive trash.

## What it doesn't do

- It doesn't use a folder you made yourself, even one with the same name: Haruspex sees only the files it made, so it makes its own. You can move that folder elsewhere in your Drive, and the job still finds it. Rename it, though, and the next run makes a new one.
- It doesn't use shared drives.
- It doesn't sign in from the browser client of a Haruspex server.
- If a run stops so suddenly that it can't cancel its upload (the computer loses power, say), Google drops the unfinished upload within a week. Nothing appears in your Drive.
