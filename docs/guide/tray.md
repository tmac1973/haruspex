---
title: Run in the background
description: Keep Haruspex running in the tray, start it at login, and quit it.
---

# Run in the background

Scheduled jobs, Home cards and research requests sent by email only run while Haruspex is running. To keep them going without the window in the way, let Haruspex live in the tray.

## Keep Haruspex running when you close the window

Turn on Settings → General → Background → Keep running in the tray. An icon appears in the system tray (the menu bar on macOS), and closing the window now frees the window instead of quitting, while Haruspex keeps running in the tray.

With the window closed, scheduled Research, Audit, Email digest, News digest, Research by email, Refresh notebook, Camera digest and GitHub requests jobs still run, and an Autonomous coding, Guided planning, Asset generation, 3D models or Video sequence run keeps going to the end and tells you how it went. A run that has to ask you something (an attended one) stops if the window is closed when it asks. A request sent by email is still answered when it arrives, a `/haruspex` comment on GitHub within 5 minutes, guest chat still answers, and remote access stays on.

- Click the tray icon, or choose **Show Haruspex** from its menu, to reopen the window.
- On macOS, clicking the Dock icon does the same.
- Launching Haruspex again while it runs in the tray reopens the window; it never starts a second copy.

If the switch turns itself back off with a message, your desktop has no tray for the icon to sit in. Haruspex won't close to the tray in that case, since there would be no way to get the window back.

## Quit Haruspex

With the tray on, closing the window no longer quits. Right-click the tray icon and choose **Quit Haruspex**. Editor and Code windows still ask about unsaved changes or running commands before they close, just as they do when you close the main window with the tray off.

## Start Haruspex when you log in

Turn on Settings → General → Background → Start at login. The next time you log in, Haruspex starts by itself.

- With Keep running in the tray on, it starts quietly in the tray, with no window.
- With it off, the window opens as usual.

The switch adds an entry to your system's own startup list (an autostart file on Linux, a login item on macOS, a startup entry on Windows), so you can also remove it from there. Turning the switch off removes the entry.

With the AppImage, the entry starts the AppImage file you last opened Haruspex from. After you download a new version, open it once so the next login starts it rather than the old file.

## Things to know

- **GNOME on Linux** shows no tray icons unless you install the AppIndicator extension. KDE Plasma, Cinnamon, XFCE and most other desktops show them.
- Some Linux trays open the menu on any click rather than showing the window. Use **Show Haruspex** from the menu.
- Documents, spreadsheets and slide decks are still made with the window closed. A file already there is replaced without asking. A model that can see images still checks the pages it wrote, and reads a PDF's pages as pictures. A few tools are only for turns you start in the window itself: looking at a web preview (see `web-preview`), composing an email, and moving a camera. Files, web research, Python, notebooks, video editing (see `video-editing`), reading email and MCP servers work either way.
- Speech is still made with the window closed, and so is a song on Settings → Music generation's llama-toolchest server or ace-server, in the background too when asked. That includes a song that borrows another's sound. Changes to a song need the window.
- A picture is still drawn or changed with the window closed, by any image model in Settings → Image generation that can. Asked for in the background from a chat or a Code session, it runs there with its card. Changing only part of a picture, or extending it past its edges, works too, on the image models that can. A picture is upscaled with the window closed too, by an upscaler or an image model that can.
- A clip is still made with the window closed, by any video model in Settings → Video generation. From a chat or a Code session it runs in the background with its card; a job's turn waits for it.
- Whatever runs in the background with the window closed (a picture, a song or a clip) tells the assistant how it went when you next open its chat or session in the window. If Haruspex quits first, it ends as failed. What it costs on OpenRouter adds to the total in Settings → Video generation. A clip is upscaled with the window closed too, by a video upscaler in Settings → Video generation → Upscalers.
- `check_3d` still runs with the window closed, in a Chromium-family browser you have installed (Chrome, Chromium, Brave or Edge), while Settings → Code → Helpers → 3D is on. Without one it waits for the window.
- A job, or a turn from another device, runs `check_3d` in the window while it is open, and the 3D models job checks each model there too. With the window closed they need one of those browsers; without one, a 3D models run fails until you open the window.
- haruspex-server has no window: `check_3d` and the 3D models job use one of those browsers on the server, or else the Chromium that **Browser (Playwright)** downloads (Settings → MCP servers → Add from the catalog).
- With the window closed, a picture, song or clip replaces a file that exists only when the model was told to overwrite it.
- Running in the tray doesn't keep your computer awake. A job that is running holds off sleep until it finishes (Settings → General → Keep the computer awake picks which jobs do), but a scheduled job won't fire while the computer sleeps.
- Both switches belong to this computer. Other computers you connect to keep their own.
