---
title: Water, fog and cloth in 3D scenes
description: The graphics-techniques skill — tested ocean, volumetric fog and cloth code for three.js, plain WebGL2 and Godot 4, what each needs, and what it doesn't cover.
---

# Water, fog and cloth in 3D scenes

Some effects in a 3D scene are hard to write from memory: the code runs, and looks wrong in ways that are hard to find. The `graphics-techniques` skill ships working code for three of them, written from the published papers. The agent copies it into your project and changes it to fit, rather than writing it again.

## What it covers

| Ask for | What you get |
|---|---|
| A sea, a lake, waves, something floating | An ocean whose waves follow the wind speed, with foam, and a height you can float things on |
| Fog, mist, dusty air, light beams through windows or trees | Fog that the sun and lamps light, with shadows cutting beams in it |
| A flag, a curtain, a cape, washing on a line | Cloth that hangs, blows in the wind and falls over round things and the floor |

Each comes for three.js, for plain WebGL2 with no library, and for Godot 4, with a complete small scene that runs as it is. In Godot, the fog is the engine's own volumetric fog, with settings that work.

## Use it

In the Code tab, ask for the scene in your own words: "a stormy sea at sunset seen from a cliff, in three.js, with a small boat on the waves". The model loads the skill when the request matches, if Settings → Skills → When the model uses skills lets it. To be sure it's used, run it yourself: `/graphics-techniques a stormy sea at sunset…`.

In an empty project, the agent first copies the complete scene, runs it, and then turns it into yours. In a project that already draws something, it adds the technique to your own code. At the end it says which two or three settings change the look most, so you can ask for more wind, thicker fog or a heavier cloth.

It works in the Shell with Full access too. A read-only session can read the skill, and copies nothing.

## What it needs

- **three.js or WebGL2**: a browser with WebGL2 and a graphics card that can draw into float textures, which almost every computer has. The page has to come from a web server; the Code tab's preview does that (see the `web-preview` page).
- **Godot**: version 4 with the Forward+ renderer. The ocean and the cloth also run in Mobile, but the fog doesn't. None of them runs in Compatibility or with `--headless`.

The ocean and the fog each take about a millisecond a frame on a desktop graphics card. The cloth runs on the processor in a browser, so keep it under about 5,000 points in the whole scene.

## What it doesn't do

- No other techniques: for grass, clouds, fire, rivers or breaking surf, the agent writes its own code, as it would without the skill.
- No other engines, such as Unity, Unreal or WebGPU.
- No wake behind a boat, no splashes, and no cloth that tears.
- No promise that the whole scene looks right. It gets the water, fog or cloth right; look at the camera, the light and the objects yourself, and ask for changes.

The skill is in your skills folder like any other. To edit, switch off or restore it, see the `skills` page.
