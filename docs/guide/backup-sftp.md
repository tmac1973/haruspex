---
title: Back up to an SFTP server
description: Send Back up job backups to a folder on another computer over SFTP with an SSH key, check the connection and the server's host key, restore one from the server, and what it doesn't do.
---

# Back up to an SFTP server

A Back up job can send its backups to a folder on another computer over SFTP: a NAS, a home server or a rented box. It signs in with an SSH key, never a password. The rest works as for a folder here (see the `backups` page): the same file names, **Keep**, the passphrase, **Run now** and **Back up now**.

## Set it up

1. On the server, make the folder the backups go in, and add the public half of a key (`id_ed25519.pub`, say) to the user's `~/.ssh/authorized_keys`. A key just for backups is a good idea.
2. In the Jobs tab, open the Back up job (or make one with **+ New** → **Back up**).
3. Under **Back up**, set **Save to** to **An SFTP server**.
4. Fill in **Host**, **Port** (22 unless the server says otherwise), **User** and **Folder on the server**. A folder that doesn't start with `/` is inside the user's home folder; leave it empty for the home folder itself.
5. Set **Key file** to the private key on this computer (**Choose…** picks it, and opens in `~/.ssh`). If the key has a passphrase, type it in **Key passphrase**. It's kept in the system keychain, not in the job.
6. Click **Test connection**. Haruspex signs in, checks the folder takes a file, and fills in **Host key**: the server's fingerprint.
7. Click **Save**.

An SFTP job needs no folder here, so **Where & when** shows only **Schedule**.

## The host key

The job trusts only the host key it has. A server that shows any other is refused, so a backup can't go to a machine pretending to be yours. If you rebuilt or replaced the server, click **Test connection** again to trust its new key; the message says when it changed.

To check the fingerprint by hand, run `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` on the server and compare. You can also paste it into **Host key** yourself, which is how to set up the job from a browser, where **Test connection** isn't offered.

## How a backup is sent

The backup streams straight to the server as `<name>.partial` and is renamed once it's whole, so it needs no room on this computer beyond a copy of the database. A run that fails or is cancelled removes the partial file and keeps every older backup. After a backup, the oldest beyond **Keep** are removed from the server folder; nothing else there is touched.

## Restore from the server

Settings → General → **Backups** lists the backups on the server under the job, newest first. Click **Restore…** beside one, type its **Passphrase** if it holds saved secrets, then **Restore and restart**. Haruspex downloads it into its data folder first, so this computer needs room for it, then restarts and restores it as it would a file here (see the `backups` page). The download is removed once the restore has run.

## What it doesn't do

- It doesn't use passwords, `~/.ssh/config`, `known_hosts` or an SSH agent: everything it needs is in the job, so it runs on a schedule with nobody there.
- On a server, a user's key file has to be in one of their folders (Settings → Users lists them).
