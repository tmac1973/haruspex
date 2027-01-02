# Phase 0 results: can an agent animate these rigs?

Run on 2027-01-02. **Yes, with a helper that plants the feet. No without it.**

## Set-up

Three characters, each from a Ming T-pose picture, TRELLIS.2 at 1024 and
SkinTokens with Godot names: the burly ogre from earlier, a tall thin elf and a
small gnome with very short legs. The two new ones needed one try each; rigging
took 18 s each.

The agent was hy4.1-flash, in a small loop outside the app with the job's tools
and rules: 40 steps a turn, three turns, 15 minutes at most. It wrote every clip
itself. One run per character and method, so the times are a guide only.

## Result

|                 | Bones turned one by one        | With `kit.human`                         |
| --------------- | ------------------------------ | ---------------------------------------- |
| Clips asked for | Idle, Walk, Attack             | Idle, Walk in character, Attack, Pick up |
| Elf             | not done, 916 s, 79,038 tokens | done in turn 1, 175 s, 8,449 tokens      |
| Gnome           | not done, 924 s, 33,980 tokens | done in turn 1, 374 s, 12,555 tokens     |
| Ogre            | not done, 924 s, 46,162 tokens | done in turn 1, 412 s, 18,420 tokens     |

The left column ran with a checker fault (below). Its last clips were judged
again without the fault, and no Walk or Attack passed: feet slid and sank.

The prompts differed too. The right one had a better example and clearer rules
on raising an arm, so not all of the gain is the helper's.

By eye, all three walks and attacks look right, and the walks differ as asked:
the elf sneaks, the ogre stomps.

## Found on the way

1. **The checker refused every walk with swinging arms on these rigs.** It took a
   finger for the body. Fixed on the local branch `fix/walk-with-fingers`, with a
   test.
2. **A character needs an Idle.** With none, a one-shot is held to the T-pose.
3. **A pass is not enough.** The ogre's Pick up reached backwards and passed. The
   elf's hand pointed to the side. The helper must place hands, and a model must
   look at each sheet.
4. **Bend test.** Worst pose: elf 0 edges, gnome 0, ogre 18 (its apron crosses the
   legs).

## Not tested

Run, jumps, two-handed moves, Mixamo names, other agent models, and these clips
in Godot.

The files are in `~/Projects/3d_assets/test-results/picture-models-phase-0/`.
