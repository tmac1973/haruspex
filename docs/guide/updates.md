---
title: Update Haruspex
description: How Haruspex tells you a new version is out, installs it for you, and which installs update through a package manager instead.
---

# Update Haruspex

Haruspex checks GitHub for a newer release each time it starts. When one is out, a notice appears next to the version number at the top of the window. Nothing is downloaded until you click it.

## Install an update from the window

On Windows, on macOS, and with the Linux AppImage, the notice reads **Update to** and the new version number.

1. Click it. Haruspex asks you to confirm, because the update ends with a restart.
2. Click **Update and restart**. The notice shows the download's progress, then **Installing…**.
3. Haruspex closes, installs the new version and opens again.

The restart stops everything that is running: chats and Code turns mid-answer, job runs, terminals, background commands and the model server. Wait for long runs to finish first. Your conversations, sessions, settings and models are kept.

Every update is signed. Haruspex checks the download against the key built into the app and refuses one that doesn't match, so a download that was changed on the way is never installed.

On Windows the installer runs on its own, with a progress window and no questions. On macOS, if Haruspex is in a folder your account can't write to, macOS asks for an administrator password.

## Update a deb or rpm install

On these installs the notice reads **New version available** and opens the release page on GitHub. Haruspex doesn't replace its own files there, because the package manager owns them. Update the way you installed it:

- deb: download the new `.deb` from the release page and open it, or run `sudo apt install ./Haruspex_<version>_amd64.deb`.
- rpm: download the new `.rpm` and run `sudo dnf install ./Haruspex-<version>-1.x86_64.rpm`.

## Update an AUR install

The AUR's `haruspex-bin` updates with the rest of the system, so the notice links nowhere. It reads **Version … is out**, and hovering over it names the package manager. Update with your AUR helper, for example `yay -Syu haruspex-bin`. The AUR package can trail the release by a little while.

## If an update fails

The notice changes to **Update failed** and links to the release page, and Haruspex keeps running the version you have. Hover over the notice to see why it failed. Download the installer from the release page and run it by hand. Your data stays as it is.

Haruspex 0.2.28 and earlier can't install updates. Update to the next release by hand once, and later updates install from the window.

The check needs to reach github.com. With no connection, or when GitHub refuses the request, no notice appears.
