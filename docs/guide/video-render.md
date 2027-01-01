---
title: Rendering videos
description: Rendering a Shotcut or Kdenlive project to an MP4 for YouTube in the background, where renders go, the encoder setting, the checks on a finished render, and making a thumbnail.
---

# Rendering videos

The assistant renders the episode's Shotcut or Kdenlive project with melt, the program both editors render with, which ships with Haruspex. Setting up the video tools is on the `video-editing` page, and making the project on the `video-cut` page.

## Render a video

Ask "render ep012". The render runs in the background, so you can keep chatting. A card shows how far it has got and the time left, with **Cancel**. When it finishes, the assistant gets a message with the file, its length and size, and how loud it is, and tells you; the card plays the render in place, with **Open** and **Show in folder**. In a browser (Settings → Remote control, or the Haruspex server) the card plays the render too, streamed from the computer Haruspex runs on; **Open** and **Show in folder** aren't there, since they act on that computer. If the chat isn't open when it finishes, the assistant reports there straight away and a notice says which chat it was. Ask how the render is going, or to stop it, and the assistant checks or cancels it (it asks you first).

Renders go in the episode's `renders` folder, named after the project and the time, such as `renders/ep012-20261025-1410.mp4`. They are MP4 (H.264 and AAC) at the project's size and frame rate, at the bitrates YouTube recommends. One render runs at a time. Now and then melt hangs before its first frame; Haruspex notices after a minute and starts the render again, up to three starts. Quitting Haruspex stops a render, and nothing is saved; the next time Haruspex opens, the chat is told the render ended when the app closed.

Settings → Video editing → **Encoder** is x264 by default. A hardware encoder (VA-API, NVENC, Quick Sync, AMF or VideoToolbox) is listed only when a test encode with it works on this computer, tested with the ffmpeg chosen under **Use**; **Retest** tries again. Hardware encoding is faster; x264 gives the best picture for its size.

The check reports loudness against YouTube's -14 LUFS, a render whose length differs from the project, and a render with no sound or only silence (clips with no audio). It suggests `video_normalize` only while a clip's sound hasn't been evened out yet: running it again sets the same gains, and it can't raise silence.

## Make a thumbnail

Ask "make a thumbnail from 3:12 in the cut", "use the frame at 40 seconds of the phone clip", or "draw a thumbnail of a castle at sunset". A frame comes from a clip, a render or the cut; a drawing comes from the image backend in Settings → Image generation, and needs one set up. Either way the thumbnail is a 1280×720 JPEG under 2 MB, YouTube's size, saved as `<project>.thumbnail.jpg` in the episode folder and shown in the chat. Pictures of another shape are cropped to fill, or fitted inside black bars if you ask. Making a new one keeps the old one in `.haruspex/backups/`.

Haruspex doesn't put text on a thumbnail. An image model can draw a short title into the picture if the prompt asks for it.

## What it doesn't do

- It doesn't render anything but the project's main sequence, at the project's size and frame rate. Change those in the editor (Shotcut: Settings → Video Mode; Kdenlive: Project → Project Settings) or ask for another format before the first cut.
- It doesn't keep a render going after Haruspex quits, or run two at once.
- It doesn't fix what the check finds by itself; ask for the fix.
- It doesn't upload anything. Upload the render, thumbnail and chapters yourself in YouTube Studio.
