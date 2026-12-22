---
title: Tiling textures
description: Ground, floor and wall tiles drawn by code — what they can be made of, variants, the 3×3 check, and transition sets where two textures meet, top-down or side-view.
---

# Tiling textures

A tiling texture is a square tile a game repeats across a map: grass, a dirt path, a wooden floor, a brick wall. Haruspex draws these by code, not with the image model, so they always tile, take about a second, and need nothing set up in Settings → Image generation.

## Make a texture

In the Code tab, or the Shell assistant with Full access, ask for something like "a 32 px oak plank floor in tiles/". The assistant starts from a preset or writes a recipe: a base colour with noise, then layers over it. Code draws it into a PNG at the size you ask for, 8 to 256 pixels in steps of 4.

The presets are asphalt, autumn leaves, cobbles, cracked earth, dark planks, dirt, flagstones, floor tiles, forest floor, grass, gravel, grey brick, herringbone brick, hex paving, lava crust, meadow, metal plates, mossy cobbles, mud, oak planks, parquet, red brick, rock face, sand, snow, subway tiles and water. Any of them can be changed: "red brick, but sootier".

It can draw noise, cracks, stains, moss, bricks, wooden planks, cobbles, hex and herringbone paving, floor tiles, raised plates, grass, pebbles, fallen leaves, petals and twigs, sand ripples, water ripples and painted lines. Bricks, stones, planks and patches can look raised, lit from the top left, and cracks can look cut in. A layer can be faint, darken or lighten what is under it, bend out of line, or keep to one part of the tile, such as moss only between the stones or gold on a third of the tiles.

For a pattern none of those cover, such as woven wicker or dragon scales, the assistant writes a short formula. It is made only of parts that repeat, so it tiles too.

It draws flat surfaces only: no objects, signs or doors. Ask for those as sprites, which need an image model; see the `images` page.

## Change a texture you have

Ask for the change, such as "make the moss in tiles/floor.png darker". Each texture's PNG holds the recipe it was drawn from, so the assistant changes that part and the rest stays as it was. A change to the shape of a layer, such as larger stones, can also move the layers above it.

This works on textures Haruspex drew. One drawn by an earlier version of Haruspex, or saved again by an image editor that drops the PNG's text, has no recipe and is drawn anew.

## Switch it off for a session

In the Code tab, untick **Textures** in the session's **Extras** menu, and the agent has no texture tool from the next message. Settings → Code → Helpers → Textures is the switch other sessions follow. The Shell assistant and jobs don't use it.

## Check sprites show up on it

Name the sprites that will stand on it, as in "a stone floor for sprites/goblin.png and sprites/rat.png". The assistant is told whether they would be hard to see on the tile, with how much lighter or darker to make it, and is shown them standing on it. A texture drawn in the sprites' own colours is ground they vanish into, so it doesn't use their palette.

## Check it repeats well

The assistant is shown the tile laid 3×3, as a map lays it. A line or a spot at the same place in every copy shows up there, and the assistant redraws without it. The tile is also measured, and the assistant is told where a lighter or darker spot would show. That is advice: it doesn't refuse the tile, and it isn't done for bricks, boards and other patterns meant to repeat. Road markings and kerbs belong on their own tiles: in a fill tile they would repeat every tile.

## Get variants

Ask for variants, such as "with 4 variants", to get the same material with its details moved: `grass.png`, `grass_1.png` and so on. Let the map pick one per cell at random: any two join cleanly, and the repeat is much harder to see than with one tile. What crosses a tile's edge, such as a stone or a crack, is the same in every variant, so big shapes in small tiles still show some of it.

## Make edge tiles where two textures meet

Ask for a transition set, such as "the edge tiles between tiles/grass.png and tiles/dirt.png". You get two files:

- a sheet of 16 tiles, 4 across, covering every way the two materials can meet at a tile's corners;
- a JSON file beside it naming each tile's four corners.

Engines that match terrain by corners can use them: Godot's "Match Corners" terrain mode, or a corner Wang set in Tiled. The plain tiles in the set match the two textures exactly, so they mix with them on a map.

For a side-view platformer, ask for platform ground, such as "dirt platforms with grass on top". The set is the ground against transparent air, with the grass only on faces that point up.

It doesn't make 47-tile ("blob") sets or isometric tiles. Each set has one sheet, without variants.

## In an asset generation job

The **Asset generation** job draws its textures the same way when **Draw textures in code** is on. Its textures are drawn to stand apart from its sprites, lighter than dark sprites and darker than light ones, so the sprites show up on them. Each tile is measured against the style anchor's sprites, and the reviewer looks at it laid 3×3 with three of them on it, and is told of a spot that repeats. A texture the sprites would be hard to see on, or one the reviewer rejects, is redrawn up to twice.

Where two of the job's ground textures meet on the map, it also draws a transition set, or a platform set for a side-view game. The reviewer looks at each set laid out as a small map; one it rejects gets one new edge, then is kept and marked. In **Review assets** a set shows as its sheet, and **Make again** with a note draws it again. See the `job-types` page.
