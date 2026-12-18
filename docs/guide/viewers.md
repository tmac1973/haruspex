---
title: Viewers for models, images, sounds and video
description: Looking at .glb models, images, sounds and videos — opening or dropping a file, the folder tree and its arrow keys, orbiting a model, playing a sound or a video, and what the viewers don't do.
---

# Viewers for models, images, sounds and video

A `.glb` model, an image (`.png`, `.jpg`, `.webp`, `.gif`, `.bmp`, `.svg`) a sound (`.wav`, `.mp3`, `.ogg`, `.opus`, `.flac`, `.m4a`, `.aac`) or a video (`.mp4`, `.mov`, `.mkv`, `.webm`, `.m4v`) opens in a viewer inside an editor window, one window per folder. The viewers only show files; they never change them. Any other file opens as text.

## Open a file or a folder

- From the Code tab: click **Open** at the top of the sessions list, then **File…** to pick any file, or **Folder…** to pick a folder. Any folder works, not only a session's.
- From a Code session: click a file name or a file link in the transcript, or ask the agent to open it. A link with a line, like `stats.js:3`, opens at that line. Only files inside the session's folder open this way.
- From your file manager: drop files on an editor window. Each opens in a tab; one from another folder opens in that folder's window, as with **File…**. A folder, a PDF or another file that isn't text gets a message instead.

**Folder…** opens on the folder's first model, else its first image, else its first sound, else its first video, else its first text file. A file picked with **File…** opens in its own folder's window, so the list beside it holds that folder and the folders inside it. To compare files spread over several folders, use **Folder…** on the folder above them.

## Step through a folder

When the window's folder holds more than one file of a kind, a tree of them sits beside the tab, text files included. Folders inside it count too, up to eight deep; hidden folders and `node_modules` are skipped. Text files also skip what `.gitignore` lists; models, images and sounds don't, since generated files are often ignored. Files that aren't text, such as `.bin` or `.zip`, are left out.

- Click a file, press ↑ / ↓ or ← / →, or use **‹** and **›**, to show the previous or next one in the same tab. The list wraps round. A text tab with unsaved changes stays, and the next file opens in a tab of its own.
- In a text tab the arrow keys move the cursor while it's in the text. Click a file in the tree, and they step through the folder again.
- Click a folder to fold it away; stepping into it opens it again.
- The tree shows one kind at a time. When the folder has more than one kind, **3D**, **Images**, **Audio**, **Video** and **Text** switch between them.
- **Attempts** adds the earlier tries the 3D models job keeps in `attempts/` folders. It only shows when there are some. See the `3d-models` page.
- **↻** looks again for files added since the list was made.
- Drag the tree's right edge to make it wider or narrower. The width is kept for every window.

## Look at a model

- Drag to orbit, scroll to zoom, right-drag to pan. **Reset view** puts the camera back.
- The camera keeps its angle from one model to the next, scaled to each model's size, so they're seen the same way.
- The grid is the floor, at the model's lowest point.
- **Animation** picks which clip loops; **Rest pose** stops it. It only shows when the model has clips.
- The bar gives its meshes, triangles and size in units, and how it moves: **skinned** with its bone count when a skeleton bends the mesh, or **rigid** with its animated nodes when the clips turn whole parts on pivots. A model with no skin and no clips shows neither.

## Look at an image

- It's fitted to the window, never enlarged. **1:1** shows it at its real size; when it's larger, drag it around or use the scroll bars. **Fit** goes back.
- A checkerboard shows through transparent parts.
- The bar gives its size in pixels and on disk.
- Images here and in answers can't be dragged into another app (on Linux an app that stalls the drop froze Haruspex). Attach the file instead; a picture in an answer opens with **Save as…**.

## Listen to a sound

- The waveform shows the whole sound; click it to play from that point.
- The player under it plays, pauses, seeks and sets the volume.
- Stepping to the next sound while one plays starts the next one too, so a folder of sound effects plays one after another as you press →.
- **Loop** plays it over and over, and stays on for the next sound.
- The bar gives its length, channels and size on disk.
- Formats come from your system's media codecs. On Linux, `.m4a` and `.aac` may need GStreamer's `gst-libav`; without a codec the viewer says it can't play the file.

## Watch a video

- It plays from disk as it goes, so a recording of several gigabytes opens at once and seeks straight to its end.
- The player plays, pauses, seeks and sets the volume. Use the button in its top-left corner for full screen; the player's own full-screen button shows black on Linux.
- The bar gives its length, size in pixels, frame rate, codecs and size on disk, when ffmpeg is there (Settings → Video editing).
- Formats come from your system's media codecs. On Linux, `.mp4` and `.mov` need GStreamer's `gst-libav`; `.webm` plays without it. Without a codec the viewer says it can't play the file.
- Only this window's folder is played from, and only while the tab is open.
- **Transcript** shows the clip's words beside it, to follow and mark for cuts; see the `transcript-viewer` page.

**Reload** reads the file again, after something rewrote it. The viewers don't reload by themselves.

## What they don't do

- Open `.gltf`, `.fbx`, `.obj` or other model formats. Only `.glb`.
- Edit, trim, convert or export a file.
- Open a file from your file manager by double-clicking it, or from the command line.
- List more than 2,000 models, images, sounds and videos, or 2,000 text files, in one folder.
