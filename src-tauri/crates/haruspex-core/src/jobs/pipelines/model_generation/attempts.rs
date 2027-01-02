//! Every judged attempt at one entry's stage, kept on disk, with the best one
//! put forward, and the verdict type of `src/lib/models3d/verdict.ts`.
//!
//! A model's later attempt is not always better than its first: it can trade
//! one problem for three. So each time the files are judged (after a batch
//! that ran `check_3d`, and when a turn ends) the stage's own file, its GLB,
//! its sheets and its problems are copied to `attempts/<stage>-NN/`. The
//! entry's main files are the best attempt so far: a done one over one that
//! is not, then one that built over one that did not, then the fewest
//! problems, and on a tie the earlier. When the stage ends, the best
//! attempt's source is put back if a later one replaced it, so the source
//! and the GLB beside it always match.
//!
//! The judge itself (`judgeModel`) builds the model with Three.js, checks the
//! GLB and holds it against the spec entry. That needs a browser, so core
//! takes it from the host as a [`ModelJudge`].

use std::path::PathBuf;
use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::hash_util::sha256_bytes;
use crate::jobs::pipelines::CANCELLED;

use super::io::{read_model_bytes, write_model_bytes, write_sheet_png};
use super::spec::{slugify, with_slash, ModelEntry, ModelFiles};
pub use crate::model_judge::{JudgeError, ModelJudge, ModelSource, ModelStage, ModelVerdict};

/// One judged attempt: its number and what kept it from done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attempt {
    pub n: u32,
    pub done: bool,
    pub problems: Vec<String>,
    pub warnings: Vec<String>,
    /// Whether it is now the entry's best, so its files are the main ones.
    pub kept: bool,
    pub verdict: ModelVerdict,
}

/// What ranks an attempt: done, whether it built, and its problems.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rank {
    pub done: bool,
    pub built: bool,
    pub problems: Vec<String>,
}

/// Whether `a` should replace `b` as the best: done, then built, then fewer
/// problems. A tie keeps `b`, the earlier.
pub fn better(a: &Rank, b: Option<&Rank>) -> bool {
    let Some(b) = b else {
        return true;
    };
    if a.done != b.done {
        return a.done;
    }
    if a.built != b.built {
        return a.built;
    }
    a.problems.len() < b.problems.len()
}

/// A judge's answer as a verdict: one that fails is a problem for this
/// attempt, and a cancelled one is an `Err`.
pub fn verdict_or_problem(
    judged: Result<ModelVerdict, JudgeError>,
    cancel: &CancellationToken,
) -> Result<ModelVerdict, String> {
    match judged {
        Ok(v) => Ok(v),
        Err(_) if cancel.is_cancelled() => Err(CANCELLED.into()),
        Err(JudgeError::Cancelled) => Err(CANCELLED.into()),
        Err(JudgeError::Failed(msg)) => Ok(ModelVerdict {
            problems: vec![format!("The check could not run: {msg}")],
            ..ModelVerdict::default()
        }),
    }
}

/// The folder one attempt is copied to, under the entry's own.
pub fn attempt_dir(entry_dir: &str, stage: ModelStage, n: u32) -> String {
    format!("{}attempts/{}-{n:02}/", with_slash(entry_dir), stage.name())
}

/// The best attempt when a stage ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BestAttempt {
    pub n: u32,
    pub done: bool,
    pub problems: Vec<String>,
}

struct Best {
    n: u32,
    rank: Rank,
    source: Vec<u8>,
    hash: String,
}

/// What [`Attempts`] works with.
pub struct AttemptsInput {
    pub workdir: PathBuf,
    pub entry: ModelEntry,
    pub stage: ModelStage,
    /// Attempts already numbered for this stage. A rebuild after review goes
    /// on from there.
    pub start: u32,
    pub cancel: CancellationToken,
    pub judge: Arc<dyn ModelJudge>,
}

/// One entry's attempts at one stage.
pub struct Attempts {
    /// Attempts numbered so far, `start` included.
    pub count: u32,
    best: Option<Best>,
    last: Option<(String, Attempt)>,
    files: ModelFiles,
    input: AttemptsInput,
}

impl Attempts {
    pub fn new(input: AttemptsInput) -> Self {
        Self {
            count: input.start,
            best: None,
            last: None,
            files: input.entry.files(),
            input,
        }
    }

    /// The file this stage writes: the build module, or the animation module.
    pub fn source_path(&self) -> &str {
        match self.input.stage {
            ModelStage::Create => &self.files.build,
            ModelStage::Animate => &self.files.anim,
        }
    }

    /// The best attempt's number, or `None` before any was judged.
    pub fn kept(&self) -> Option<u32> {
        self.best.as_ref().map(|b| b.n)
    }

    /// Judge the files as they stand. A source unchanged since the last
    /// attempt gives that attempt back, uncounted; no source gives `None`. A
    /// judge that fails is a problem for this attempt. A cancel, or a file
    /// that cannot be written, is an `Err`.
    pub async fn judge(&mut self) -> Result<Option<Attempt>, String> {
        let workdir = self.input.workdir.clone();
        let Ok(source) = read_model_bytes(&workdir, self.source_path()).await else {
            return Ok(None);
        };
        let hash = sha256_bytes(&source);
        if let Some((last_hash, attempt)) = &self.last {
            if *last_hash == hash {
                return Ok(Some(attempt.clone()));
            }
        }

        let judged = self
            .input
            .judge
            .judge(
                &self.input.entry,
                &self.files,
                self.input.stage,
                &ModelSource::Module,
            )
            .await;
        let verdict = verdict_or_problem(judged, &self.input.cancel)?;
        self.count += 1;
        let n = self.count;
        self.save(n, &source, &verdict).await?;
        let rank = Rank {
            done: verdict.done,
            built: verdict.glb.is_some(),
            problems: verdict.problems.clone(),
        };
        let kept = better(&rank, self.best.as_ref().map(|b| &b.rank));
        if kept {
            self.best = Some(Best {
                n,
                rank,
                source,
                hash: hash.clone(),
            });
            self.put_forward(&verdict).await?;
        }
        let attempt = Attempt {
            n,
            done: verdict.done,
            problems: verdict.problems.clone(),
            warnings: verdict.warnings.clone(),
            kept,
            verdict,
        };
        self.last = Some((hash, attempt.clone()));
        Ok(Some(attempt))
    }

    /// The stage is over: put the best attempt's source back if a later one
    /// replaced it, so it matches the GLB. The best attempt, or `None` when
    /// none was judged.
    pub async fn finish(&self) -> Result<Option<BestAttempt>, String> {
        let Some(best) = &self.best else {
            return Ok(None);
        };
        if self.last.as_ref().map(|(h, _)| h) != Some(&best.hash) {
            write_model_bytes(&self.input.workdir, self.source_path(), &best.source).await?;
        }
        Ok(Some(BestAttempt {
            n: best.n,
            done: best.rank.done,
            problems: best.rank.problems.clone(),
        }))
    }

    /// Copy one attempt to its own folder: its source, GLB, sheets and
    /// problems.
    async fn save(&self, n: u32, source: &[u8], v: &ModelVerdict) -> Result<(), String> {
        let workdir = &self.input.workdir;
        let id = &self.input.entry.id;
        let dir = attempt_dir(&self.input.entry.dir, self.input.stage, n);
        let source_path = self.source_path();
        let name = source_path
            .rsplit_once('/')
            .map_or(source_path, |(_, name)| name);
        write_model_bytes(workdir, &format!("{dir}{name}"), source).await?;
        if let Some(glb) = &v.glb {
            write_model_bytes(workdir, &format!("{dir}{id}.glb"), glb).await?;
        }
        if self.input.stage == ModelStage::Create {
            if let Some(png) = &v.sheet_png {
                write_sheet_png(workdir, &format!("{dir}sheet.png"), png).await?;
            }
        }
        for (clip, png) in &v.clip_sheets {
            write_sheet_png(workdir, &format!("{dir}clip-{}.png", slugify(clip)), png).await?;
        }
        write_model_bytes(
            workdir,
            &format!("{dir}problems.txt"),
            problems_text(v).as_bytes(),
        )
        .await
    }

    /// Make this attempt's GLB and sheets the entry's main ones.
    async fn put_forward(&self, v: &ModelVerdict) -> Result<(), String> {
        let workdir = &self.input.workdir;
        if let Some(glb) = &v.glb {
            write_model_bytes(workdir, &self.files.glb, glb).await?;
        }
        if self.input.stage == ModelStage::Create {
            if let Some(png) = &v.sheet_png {
                write_sheet_png(workdir, &self.files.sheet, png).await?;
            }
        }
        for (clip, png) in &v.clip_sheets {
            write_sheet_png(workdir, &self.files.clip_sheet(clip), png).await?;
        }
        Ok(())
    }
}

/// An attempt's `problems.txt`.
pub fn problems_text(v: &ModelVerdict) -> String {
    let mut lines = vec![if v.done { "Done." } else { "Not done." }.to_string()];
    lines.extend(v.problems.iter().map(|p| format!("- {p}")));
    if !v.warnings.is_empty() {
        lines.push(String::new());
        lines.push("Warnings:".into());
        lines.extend(v.warnings.iter().map(|w| format!("- {w}")));
    }
    format!("{}\n", lines.join("\n"))
}

/// Test doubles: a judge that gives verdicts from a script.
#[cfg(test)]
pub(crate) mod fakes {
    use std::collections::VecDeque;
    use std::sync::Mutex;

    use async_trait::async_trait;

    use super::*;

    pub const PNG: &str = "data:image/png;base64,iVBORw0KGgo=";

    pub fn pass() -> ModelVerdict {
        ModelVerdict {
            done: true,
            text: "ok".into(),
            sheet_png: Some(PNG.into()),
            glb: Some(vec![1, 2, 3]),
            ..ModelVerdict::default()
        }
    }

    pub fn fail(problems: &[&str], built: bool) -> ModelVerdict {
        ModelVerdict {
            done: false,
            problems: problems.iter().map(|p| p.to_string()).collect(),
            sheet_png: built.then(|| PNG.into()),
            glb: built.then(|| vec![9]),
            ..pass()
        }
    }

    /// Gives the queued verdicts in order, then the last one again.
    #[derive(Default)]
    pub struct ScriptedJudge {
        pub queue: Mutex<VecDeque<Result<ModelVerdict, JudgeError>>>,
        pub calls: Mutex<Vec<ModelStage>>,
    }

    impl ScriptedJudge {
        pub fn new(verdicts: Vec<Result<ModelVerdict, JudgeError>>) -> Arc<Self> {
            Arc::new(Self {
                queue: Mutex::new(verdicts.into()),
                calls: Mutex::new(Vec::new()),
            })
        }

        pub fn calls(&self) -> usize {
            self.calls.lock().unwrap().len()
        }
    }

    #[async_trait]
    impl ModelJudge for ScriptedJudge {
        async fn judge(
            &self,
            _entry: &ModelEntry,
            _files: &ModelFiles,
            stage: ModelStage,
            _: &ModelSource,
        ) -> Result<ModelVerdict, JudgeError> {
            self.calls.lock().unwrap().push(stage);
            let mut q = self.queue.lock().unwrap();
            if q.len() > 1 {
                q.pop_front().unwrap()
            } else {
                q.front().cloned().unwrap_or_else(|| Ok(pass()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::fakes::*;
    use super::*;
    use crate::jobs::pipelines::model_generation::spec::fixtures::entry;

    fn rank(done: bool, built: bool, problems: usize) -> Rank {
        Rank {
            done,
            built,
            problems: (0..problems).map(|i| format!("p{i}")).collect(),
        }
    }

    #[test]
    fn takes_any_attempt_over_none() {
        assert!(better(&rank(false, false, 5), None));
    }

    #[test]
    fn ranks_done_then_built_then_fewer_problems() {
        assert!(better(&rank(true, true, 0), Some(&rank(false, true, 1))));
        assert!(better(&rank(false, true, 3), Some(&rank(false, false, 1))));
        assert!(!better(&rank(false, false, 1), Some(&rank(false, true, 3))));
        assert!(better(&rank(false, true, 1), Some(&rank(false, true, 2))));
    }

    #[test]
    fn keeps_the_earlier_attempt_on_a_tie() {
        assert!(!better(&rank(false, true, 2), Some(&rank(false, true, 2))));
        assert!(!better(&rank(true, true, 0), Some(&rank(true, true, 0))));
    }

    #[test]
    fn numbers_attempts_by_stage_with_or_without_a_trailing_slash() {
        assert_eq!(
            attempt_dir("assets/generated/model/knight/", ModelStage::Animate, 3),
            "assets/generated/model/knight/attempts/animate-03/"
        );
        assert_eq!(
            attempt_dir("models/knight", ModelStage::Create, 12),
            "models/knight/attempts/create-12/"
        );
    }

    #[test]
    fn writes_the_problems_file() {
        let v = ModelVerdict {
            warnings: vec!["w".into()],
            ..fail(&["a", "b"], true)
        };
        assert_eq!(problems_text(&v), "Not done.\n- a\n- b\n\nWarnings:\n- w\n");
        assert_eq!(problems_text(&pass()), "Done.\n");
    }

    const BUILD: &str = "assets/generated/model/knight/knight.js";
    const DIR: &str = "assets/generated/model/knight/";

    fn attempts(
        workdir: &Path,
        judge: Arc<ScriptedJudge>,
        stage: ModelStage,
        cancel: CancellationToken,
    ) -> Attempts {
        Attempts::new(AttemptsInput {
            workdir: workdir.to_path_buf(),
            entry: entry("knight"),
            stage,
            start: 0,
            cancel,
            judge,
        })
    }

    fn put(workdir: &Path, rel: &str, bytes: &[u8]) {
        let p = workdir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }

    fn get(workdir: &Path, rel: &str) -> Option<Vec<u8>> {
        std::fs::read(workdir.join(rel)).ok()
    }

    #[tokio::test]
    async fn judges_nothing_without_a_source() {
        let dir = tempfile::tempdir().unwrap();
        let judge = ScriptedJudge::new(vec![]);
        let mut a = attempts(
            dir.path(),
            judge.clone(),
            ModelStage::Create,
            CancellationToken::new(),
        );
        assert_eq!(a.judge().await.unwrap(), None);
        assert_eq!(judge.calls(), 0);
        assert_eq!(a.finish().await.unwrap(), None);
    }

    #[tokio::test]
    async fn keeps_the_best_attempt_and_puts_its_source_back() {
        let dir = tempfile::tempdir().unwrap();
        let w = dir.path();
        let judge = ScriptedJudge::new(vec![
            Ok(fail(
                &["Missing part \"Hip_L\": name the pivot exactly so."],
                true,
            )),
            Ok(fail(&["build() threw: x is not defined"], false)),
        ]);
        let mut a = attempts(w, judge, ModelStage::Create, CancellationToken::new());

        put(w, BUILD, &[1]);
        let first = a.judge().await.unwrap().unwrap();
        assert!(first.kept && first.n == 1);
        assert_eq!(get(w, &format!("{DIR}knight.glb")), Some(vec![9]));
        assert!(get(w, &format!("{DIR}sheet.png")).is_some());

        put(w, BUILD, &[2]);
        let second = a.judge().await.unwrap().unwrap();
        assert!(!second.kept && second.n == 2);

        let best = a.finish().await.unwrap().unwrap();
        assert_eq!(best.n, 1);
        assert!(!best.done);
        assert_eq!(a.kept(), Some(1));
        assert_eq!(get(w, BUILD), Some(vec![1]));
        assert_eq!(
            get(w, &format!("{DIR}attempts/create-02/knight.js")),
            Some(vec![2])
        );
        assert_eq!(
            get(w, &format!("{DIR}attempts/create-01/knight.glb")),
            Some(vec![9])
        );
        assert!(get(w, &format!("{DIR}attempts/create-01/sheet.png")).is_some());
        let notes = get(w, &format!("{DIR}attempts/create-02/problems.txt")).unwrap();
        assert_eq!(
            String::from_utf8(notes).unwrap(),
            "Not done.\n- build() threw: x is not defined\n"
        );
    }

    #[tokio::test]
    async fn gives_an_unchanged_source_back_uncounted() {
        let dir = tempfile::tempdir().unwrap();
        let w = dir.path();
        let judge = ScriptedJudge::new(vec![Ok(pass())]);
        let mut a = attempts(
            w,
            judge.clone(),
            ModelStage::Create,
            CancellationToken::new(),
        );
        put(w, BUILD, &[1]);
        let once = a.judge().await.unwrap().unwrap();
        let again = a.judge().await.unwrap().unwrap();
        assert_eq!(once, again);
        assert_eq!(judge.calls(), 1);
        assert_eq!(a.count, 1);
    }

    #[tokio::test]
    async fn a_failed_check_is_a_problem_and_a_cancel_stops() {
        let dir = tempfile::tempdir().unwrap();
        let w = dir.path();
        put(w, BUILD, &[1]);
        let judge = ScriptedJudge::new(vec![Err(JudgeError::Failed("no WebGL".into()))]);
        let mut a = attempts(w, judge, ModelStage::Create, CancellationToken::new());
        let failed = a.judge().await.unwrap().unwrap();
        assert_eq!(failed.problems, vec!["The check could not run: no WebGL"]);
        assert!(!failed.done && failed.kept);

        let cancel = CancellationToken::new();
        cancel.cancel();
        let judge = ScriptedJudge::new(vec![Err(JudgeError::Failed("closed".into()))]);
        let mut a = attempts(w, judge, ModelStage::Create, cancel);
        assert_eq!(a.judge().await.unwrap_err(), CANCELLED);

        let judge = ScriptedJudge::new(vec![Err(JudgeError::Cancelled)]);
        let mut a = attempts(w, judge, ModelStage::Create, CancellationToken::new());
        assert_eq!(a.judge().await.unwrap_err(), CANCELLED);
    }

    #[tokio::test]
    async fn an_animation_attempt_keeps_its_module_and_clip_sheets() {
        let dir = tempfile::tempdir().unwrap();
        let w = dir.path();
        let anim = format!("{DIR}knight.anim.js");
        let walk = ModelVerdict {
            clip_sheets: vec![("Walk".into(), PNG.into())],
            glb: Some(vec![7]),
            ..pass()
        };
        let judge = ScriptedJudge::new(vec![
            Ok(fail(&["Walk: the loop does not close."], false)),
            Ok(walk),
        ]);
        let mut a = attempts(
            w,
            judge.clone(),
            ModelStage::Animate,
            CancellationToken::new(),
        );
        assert_eq!(a.source_path(), anim);

        put(w, &anim, &[1]);
        a.judge().await.unwrap();
        put(w, &anim, &[2]);
        let second = a.judge().await.unwrap().unwrap();
        assert!(second.kept && second.done);
        assert_eq!(get(w, &format!("{DIR}knight.glb")), Some(vec![7]));
        assert!(get(w, &format!("{DIR}clip-walk.png")).is_some());
        assert!(get(w, &format!("{DIR}attempts/animate-02/clip-walk.png")).is_some());
        // The animate stage writes no still sheet.
        assert!(get(w, &format!("{DIR}sheet.png")).is_none());
        assert_eq!(*judge.calls.lock().unwrap(), vec![ModelStage::Animate; 2]);
        // The best is the last: nothing to put back.
        assert_eq!(a.finish().await.unwrap().unwrap().n, 2);
        assert_eq!(get(w, &anim), Some(vec![2]));
    }

    #[tokio::test]
    async fn a_rebuild_goes_on_counting() {
        let dir = tempfile::tempdir().unwrap();
        let w = dir.path();
        put(w, BUILD, &[1]);
        let mut a = Attempts::new(AttemptsInput {
            workdir: w.to_path_buf(),
            entry: entry("knight"),
            stage: ModelStage::Create,
            start: 4,
            cancel: CancellationToken::new(),
            judge: ScriptedJudge::new(vec![Ok(pass())]),
        });
        assert_eq!(a.judge().await.unwrap().unwrap().n, 5);
        assert!(get(w, &format!("{DIR}attempts/create-05/knight.js")).is_some());
    }
}
