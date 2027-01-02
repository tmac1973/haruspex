# 3D models job from pictures — plan

Written 2027-01-02, against `main` at 3d27d66d4. Tracks the last open item of
[#2248](https://github.com/tmac1973/haruspex/issues/2248).

## Problem

The 3D models job builds every model as code: rigid parts under named pivots.
That suits crates, buildings and low-poly toys. A character comes out as a
jointed doll.

The Code tab can now do better for characters. It draws a picture, turns it
into a textured model with TRELLIS.2, rigs it with SkinTokens, and checks how
it bends (`image-to-3d` skill). That route worked from one sentence to a moving
character in Godot 4.8. But it makes one model at a time, in a session the user
drives. A planned game with five characters needs the job to do it.

## Goals

- A job setting, **Make models from**: _Code_ (default), _Pictures, for
  characters_, or _Pictures, where possible_.
- Each entry in `models.json` can say which way it is made. Old files have no
  such field and keep working as they do now.
- A picture-made character gets a skeleton, and its clips move the bones.
- The same files at the end: `<id>.glb` with its clips, a sheet per clip, and a
  line in `REPORT-models.md`. The coding run loads both kinds the same way.
- Held items are entries of their own, and the coding run is told which hand
  they belong in.
- Guided planning can choose the setting for the job it creates.
- It works with no window, in `haruspex-server`, as the job does today.

## Non-goals

- Animals, and anything else that isn't human-like, when it has clips. Its
  bones are only `bone_0`, `bone_1` and so on, and nobody has tested animating
  them here. Those entries stay code-made.
- Facial animation and fingers.
- A picture the user supplies per entry. The Code tab does that; the job could
  take a `picture` path later without a change of format.
- Blender or downloaded models.
- New checks in the 3D checker. Its released core (0.4.0) already sets size, runs
  the bend test, lists bones and adds clips to a `.glb`. It does need one fix and
  one helper, found in phase 0 (phase 1).

## Decisions

1. **The runner does the steps, not an agent.** The job decides in code what is
   done, and this route is a fixed list of steps with a server call each. An
   agent following the skill would take more tokens and could skip a check. The
   model is asked only for what needs judgement: the picture's prompt, and
   whether the picture and the model look right.
2. **One rule decides the route, in the validator.** With clips, an entry is
   picture-made only when it says it is human-like. Without clips, anything may
   be. The spec stage proposes and the code corrects.
3. **Failure never stops the run.** A server that is down when the run starts
   is an error before any work, naming the Settings page. One that fails during
   the run marks that model as needs work and goes on, as today.
4. **No silent change of route.** A picture entry that fails is not rebuilt as
   code: it would be a doll among sculpted characters, and nobody asked for it.
   The report says what happened.
5. **Only the kept attempt keeps its GLB.** These are about 7 MB each, against
   a few hundred kB for code-made ones. Other attempts keep their picture,
   sheet, seed and problems, which is enough to make them again.
6. **Bone names follow the project.** Godot names when `project.godot` exists in
   the working folder, Mixamo names otherwise.

## How a picture entry goes

| Step                        | Who                         | Done when                                           |
| --------------------------- | --------------------------- | --------------------------------------------------- |
| Write the picture's prompt  | creation model              | a prompt comes back through a forced tool           |
| Draw it, 1024 px square     | image model                 | a PNG comes back                                    |
| Look at the picture         | creation model, if it sees  | T-pose, whole figure, empty hands, plain background |
| Make the model              | TRELLIS.2                   | a GLB comes back                                    |
| Set height, floor and names | code                        | the checker passes it                               |
| Look at the sheet           | creation model, if it sees  | nothing missing, doubled or melted                  |
| Rig it (only with clips)    | SkinTokens                  | the skeleton is human-like                          |
| Bend test                   | code                        | no pose is over the limit (below)                   |
| Write the clips             | animation model             | every clip passes, as today                         |
| Look at the clips           | animation model, if it sees | each does what the spec says                        |

One **turn** in "Turns per model" is one pass from picture to bend test. A
rejected picture is redrawn inside the same pass, at most twice, because it
costs seconds. A bad model or rig first gets another seed, then a new picture.

A creation model that can't see skips both looks. The code checks still run,
and the report says that nobody looked.

**Bend limit.** The bend test only reports. The job needs a line between "a few
edges where clothes cross" and "the arm is joined to the chest". In their worst
pose, a thin elf and a small gnome had 0 edges over, a T-pose ogre in a long
apron had 18, and two ogres with lowered arms had 36 and 47. The limit is 25.

**Time.** About 2 to 3 minutes per character for the 3D steps on the test server (81 s
for the model at 1024, under a minute for the rig), plus the turns. Each server
runs one job at a time, so entries go one after another, as now.

## Format

`models.json` stays version 1. Two optional fields per entry:

```json
{
	"id": "ogre",
	"made_from": "picture",
	"body": "humanoid",
	"height_m": 2.3,
	"parts": [],
	"clips": [{ "name": "Walk", "seconds": 1.2, "loop": true, "action": "a heavy walk" }]
}
```

```json
{
	"id": "ogre_hammer",
	"made_from": "picture",
	"height_m": 1.4,
	"held_by": { "id": "ogre", "hand": "right" }
}
```

- `made_from`: `code` or `picture`. Missing means `code`.
- `body`: `humanoid`, or missing. Needed for a picture entry with clips.
- `held_by`: the entry that holds it, and the hand. Valid for both routes.
- `parts` must be empty for a picture entry: there are no pivots.
- A picture entry with clips always gets an `Idle`; the validator adds one. The
  checker holds a one-shot to Idle's first pose, and with no Idle to the T-pose,
  which no attack or wave can start from.

Files in `assets/generated/model/<id>/` for a picture entry: `picture.png`,
`<id>.rigged.glb` (no clips), `<id>.anim.js`,
`<id>.glb` (the one the game loads), `sheet.png`, `bend.png`, `clip-*.png` and
`attempts/`.

## Phases

Each phase is one pull request. Nothing users can see changes before phase 8
turns the setting on, except what the phase says.

### Phase 0 — Can an agent animate these rigs well enough? (done, see `phase-00-results.md`)

Yes, with a helper that plants the feet and bends the knees to fit. Without one,
no character got a passing Walk.

### Phase 1 — The checker: one fix and one helper (done, see `phase-01-results.md`)

- Fix: a walk's travel is judged by the middle one of all parts. These rigs have
  30 finger bones, so that is a finger on a swinging arm, and every walk fails
  as "carries the body". Judge it by the hips. Written and tested on the local
  branch `fix/walk-with-fingers`.
- Helper: `kit.human(object)`. A pose is a change from standing with the arms
  hanging, whatever pose the model was made in. It says where the hips, feet and
  hands go and how the other bones turn; knees and elbows bend to fit. A hand
  that can't reach its point is an error that says how far to move the hips. A
  one-shot names the pose it comes from, and starts and ends on it exactly.
- It takes Godot and Mixamo bone names.
- A core release, then in Haruspex: the update, the 3D helper's guide page, and the
  skill's `clips.md` and example on `kit.human`, so the Code tab gets it as well.

### Phase 2 — The job can reach the 3D servers (done)

- Core: `job_model3d.rs` with `JobModel3dHost` (`ready`, `generate`, `rig`),
  beside `job_images.rs`. Bytes in, bytes out, with the seed, the triangles, the
  bones and whether the skeleton is human-like. Each call reports its phase.
- `ready` takes the kind, so a job with no clips doesn't need a rigging model.
- Services: `AppJobModel3d` over `host_tools/media/model_3d.rs`, whose `make_on`
  now does only the server's work; the tool writes its own file.
- `ctx.job_model3d()` in a pipeline, in the app and in `haruspex-server`. The
  models are set for the whole installation, so it isn't made per user.
- Cancel stops the server's job. An error is a sentence for the report.

### Phase 3 — The judge accepts a made model (done)

- `judgeModel` (`src/lib/models3d/verdict.ts`) takes an optional `source`, a GLB
  in the working folder. Without one it runs the build module, as before.
- Create stage: the GLB is sized, stood on the floor and named. One that fits
  already, such as the rig of a model set before, keeps its nodes. A rigged one
  then goes through the bend test.
- Animate stage: the animation module's clips are added to the GLB, which keeps
  its size. So phase 7 passes the GLB the judge gave back, not the server's.
- The verdict gains `bend` (skeleton, bone names, stretched edges per pose,
  warnings) and `bendPng`. They only report: the limit is phase 6's.
- `model_judge.rs` has `ModelSource` (`Module`, `Glb(path)`) and `ModelBend`. Both
  hosts pass the source. Every caller still says `Module`.
- Tests: the existing verdict tests unchanged, new ones on a small rigged figure,
  and a live one that judged phase 1's elf with its five clips in 23 s.

### Phase 4 — Spec and setting (done)

- `made_from`, `body` and `held_by` in the spec: read, checked, written and
  submitted, in Rust and in the window's copy. All three are left out when they
  say nothing, so a spec of code-made models is the same file as before.
- Config `models_from` (`code`, `characters`, `all`), default `code`. It steers
  only the spec the job writes itself. A spec someone wrote decides for itself.
- One rule in `model_generation/route.rs`. `characters`: every human-like entry is
  made from a picture, whatever was submitted. `all`: those too, and
  everything else that doesn't move, except what was submitted as `code`. It also clears
  the parts and adds the `Idle`. For a spec someone wrote, the `Idle` is added for
  the run and the file stays as it is.
- The job's tool knows no ids, so its `held_by` names the holder by title and the
  runner puts the id in. The planning tool names the id.
- The spec prompt and both tools mention none of this while the setting is `code`.
  Guided planning still passes `code` (phase 9).
- Not in the editor yet; the window carries the setting untouched.

### Phase 5 — Create from a picture (done)

- `model_generation/picture.rs`: write the prompt, draw, look, make, clean, look.
  `build_entry` chooses the route per entry; the code route is unchanged.
- The prompt's pose, framing and light are code's, and the spec's style line goes
  at the end. The model only describes the subject, and without an answer the
  spec's description is used.
- Forced tools `submit_picture_prompt` and `submit_look`, on the creation model.
- A look that fails is no opinion, and a warning says nobody looked.
- A picture turned down three times is still used. The model is then marked as
  needing work, which is more use than no model.
- A server that fails doesn't count against the picture: the next pass keeps it.
- An attempt's folder has its picture, sheet, problems and `made.json` (prompt,
  seeds, servers). No GLB: the best one is the entry's own file.
- Both servers are asked before any work, and only for a run that needs them.
- An entry with clips gets no clips yet, and the report says so
  (`animate::leave_unanimated`, until phase 7).

### Phase 6 — Rig and bend (done)

- Every picture entry with clips gets a skeleton, in the same pass as its model
  and after the look at it. Also one that needs work, so the best attempt always
  has a skeleton to animate.
- The skeleton must be human-like, and no pose of the bend test may stretch more
  than 25 edges. One that fails gets one more seed, and the better of the two
  counts. Then the next pass makes a new model, as for any other problem.
- When only the rigging server fails, the next pass goes on from the finished
  model.
- Godot bone names when the working folder has a `project.godot`, else Mixamo.
- The rigging model is checked with the others, once the spec shows it is needed.
- The picture's prompt dresses the whole body. The first baker had an apron and
  nothing behind it.
- The window drew models white: its policy refused the `blob:` addresses Three.js
  reads textures from. It allows them now, which also gives the `.glb` viewer and
  `check_3d` their textures.
- Files: `<id>.rigged.glb` for phase 7 and `<id>.glb` for the game, the same until
  the clips go in, and `bend.png`. There is no third copy without a skeleton.
  `made.json` has the rig's seed, bones and stretched edges.

### Phase 7 — Clips on bones

- A second animation prompt, from the one phase 0 used: `kit.human`, its poses and
  one example. Not the bone-by-bone way, which failed.
- A last look at each motion sheet against the clip's `action`, through
  `submit_look`. The checks can't see an arm that points the wrong way.
- `check_3d` is called with `path` = `<id>.rigged.glb` and `anim`.
- `BuildGuard` protects the rigged GLB as it protects `<id>.js` today.

### Phase 8 — What the user sees

- Editor: **Make models from**, with the reason in one line when no 3D or image
  model is on, and a link to Settings. **Allow textures** and **Noise colour**
  apply to code-made models only, and say so in their tooltips.
- Review shows the picture beside the sheet. A note goes into the next picture's
  prompt.
- Report: route, seeds, servers, triangles, file size, bones, bend sheet.
- Coding hand-off: which models have a skeleton, their bone names, and which
  item goes in which hand.
- Guide (`3d-models`, `3d-generation`), and a showcase card.

### Phase 9 — Guided planning, and a live run

- **Also generate 3D models** gets the same choice, passed to the job and to the
  models stage's prompt.
- A live run: a small Godot game with two characters, one held weapon and two
  props, planned, made and coded unattended. Results go in `live-run.md`.

## Risks

- **A clip can pass and still look wrong.** Phase 0 had one. The look in phase 7
  and the report's sheets are the guard.
- **Two styles in one game.** Sculpted characters beside flat-coloured code
  props can look odd. _Pictures, where possible_ avoids most of it, and the
  spec's style line goes into every picture. The live run has to be looked at
  for this, not only checked.
- **Repository size.** Ten characters are about 70 MB. The report shows the
  total, and decision 5 keeps the attempts small.
- **Servers off.** The run checks both before it starts, so an unattended chain
  fails at once with a reason. The coding run then starts with the models
  listed as not built, as today.
- **A model that can't see** judges nothing by eye. The existing warning beside
  the Creation model covers it; its text changes to say what is skipped.

## Success criteria

- A job with _Pictures, for characters_ and only a description makes two
  characters and two props, each `<id>.glb` passing the checker.
- Each character has a human-like skeleton, every clip the spec names, and a
  bend test under the limit.
- The same job with _Code_ gives the same prompts and files as before. A test
  holds this.
- The coding run loads the characters, plays their clips by name, and puts the
  weapon in the right hand.

## Order and size

Phases 1, 2, 3 and 4 don't depend on each other. Then 5, 6, 7, 8 and 9 in order;
7 needs 1. Phases 3, 5 and 7 are the large ones.
