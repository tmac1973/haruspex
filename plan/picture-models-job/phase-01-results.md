# Phase 1 results: the walk fix and `kit.human`

Written 2027-01-02. Released as core 0.5.0 (tmac1973/3d_model_checker_mcp#15).
tmac1973/haruspex#2261 brings it to Haruspex, with the skill's `clips.md` and
example on `kit.human` and the 3D helper's guide page.

## With an agent

The same three characters, agent and limits as phase 0, through the built
checker. Five clips each: Idle, Walk in character, Run, Attack, Pick up. The elf
was rigged with Mixamo names this time. All three finished in their first turn.

|       | Phase 0 prototype, 4 clips | `kit.human`, 5 clips |
| ----- | -------------------------- | -------------------- |
| Elf   | 175 s, 8,449 tokens        | 145 s, 11,607 tokens |
| Gnome | 374 s, 12,555 tokens       | 96 s, 6,014 tokens   |
| Ogre  | 412 s, 18,420 tokens       | 52 s, 2,616 tokens   |

One run each. Two earlier rounds were stopped half-way, and each changed the
helper: the reach error now says how far to move the hips, a one-shot names the
pose it comes from, and `hand` gives the length to the fingertips. That length
was cut by 12% after the last round, and only the example was run again.

## By eye

All walks and runs are right, and so are the ogre's and gnome's attacks. No arm
points backwards any more. Four of the 15 clips pass the checks and are still weak:

- Elf, Attack: the arm goes up only briefly, so it is not a clear overhand swing.
- Elf, Pick up: the hand goes down between the knees, not in front.
- Ogre and gnome, Pick up: the hand stops short of the floor.

So the look at each sheet in phase 7 stays needed.
