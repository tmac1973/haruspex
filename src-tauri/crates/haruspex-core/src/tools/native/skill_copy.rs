//! `copy_skill_files`: a skill's own files put into the project as they are.
//!
//! A skill may ship code to start from. Read and written out again by the
//! model it costs the whole file twice and picks up mistakes, and a `cp` in
//! `run_command` is asked about every time, since a user's skills are in
//! Haruspex's data folder. Writing is the model's as in `fs_write_text`:
//! inside the turn's folder, in the Code turn's write guard.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::tools::delegates::ToolOutput;
use crate::tools::file_conflict;
use crate::tools::native::draw_texture::io;
use crate::tools::native::fs::{resolve_path, shown};
use crate::tools::native::fs_extra::tidy_refusal;
use crate::tools::native::skills::{find_skill_dir, other_files, MAX_LISTED_FILES};
use crate::tools::registry::{NativeTool, ToolDefinition, ToolExecContext, ToolMeta};

pub const COPY_SKILL_FILES_TOOL: &str = "copy_skill_files";

/// The most files one call copies.
const MAX_FILES: usize = 50;
/// The most one call copies, in bytes.
const MAX_BYTES: u64 = 64 * 1024 * 1024;

/// The skill's files a call names: a list, or one alone.
fn named_files(args: &Value) -> Vec<String> {
    let clean = |v: &Value| {
        v.as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
    };
    match args.get("files") {
        Some(Value::Array(files)) => files.iter().filter_map(clean).collect(),
        Some(one) => clean(one).into_iter().collect(),
        None => Vec::new(),
    }
}

/// The name a skill's file has once its folders are cut off.
fn own_name(file: &str) -> &str {
    file.rsplit(['/', '\\']).next().unwrap_or(file).trim()
}

/// Where a call puts the skill's file `file`: in the folder `to`, under its
/// own name.
fn copied_to(file: &str, args: &Value) -> String {
    let name = own_name(file);
    let to = args.get("to").and_then(Value::as_str).unwrap_or("").trim();
    match to.trim_end_matches(['/', '\\']) {
        "" if to.is_empty() => name.to_string(),
        "." => name.to_string(),
        folder => format!("{folder}/{name}"),
    }
}

/// The files a call writes, as it names them, for the turn's write guard.
pub fn files_of(args: &Value) -> Vec<String> {
    named_files(args)
        .iter()
        .map(|file| copied_to(file, args))
        .collect()
}

/// The skill's files, for an error that says what to name instead.
fn what_it_has(dir: &Path) -> String {
    let files = other_files(dir);
    match files.len() {
        0 => "The skill has no files but its SKILL.md.".into(),
        n if n > MAX_LISTED_FILES => {
            let some = files[..MAX_LISTED_FILES].join(", ");
            format!("The skill has: {some} and {} more.", n - MAX_LISTED_FILES)
        }
        _ => format!("The skill has: {}", files.join(", ")),
    }
}

/// The skill's file `file` and its size. Held to the skill's folder also in
/// a turn that may leave its own, or the call would copy any file there is.
async fn find_in_skill(dir: &Path, file: &str) -> Result<(PathBuf, u64), String> {
    if matches!(own_name(file), "" | "." | "..") {
        return Err(format!("'{file}' names no file. {}", what_it_has(dir)));
    }
    let inside =
        crate::path_util::with_folder_unconfined(false, async { resolve_path(file, Some(dir)) });
    let source = inside.await.map_err(|_| {
        format!("'{file}' is not in the skill's folder. Name its files as load_skill lists them.")
    })?;
    match tokio::fs::metadata(&source).await {
        Ok(meta) if meta.is_file() => Ok((source, meta.len())),
        _ => Err(format!(
            "the skill has no file '{file}'. {}",
            what_it_has(dir)
        )),
    }
}

/// Whether `target` holds just `bytes`.
async fn holds(target: &Path, bytes: &[u8]) -> bool {
    let len = tokio::fs::metadata(target).await.map(|m| m.len()).ok();
    len == Some(bytes.len() as u64)
        && tokio::fs::read(target)
            .await
            .is_ok_and(|held| held == bytes)
}

/// One file of a call, checked and read.
struct Copy {
    path: String,
    target: PathBuf,
    bytes: Vec<u8>,
    /// The project has it already, just as it is in the skill.
    there: bool,
    note: Option<String>,
}

/// Read what the call copies and check where it goes. Nothing is written,
/// and nobody is asked.
async fn prepare(dir: &Path, args: &Value, ctx: &ToolExecContext) -> Result<Vec<Copy>, String> {
    let files = named_files(args);
    if files.is_empty() {
        return Err(format!(
            "name at least one file in 'files'. {}",
            what_it_has(dir)
        ));
    }
    if files.len() > MAX_FILES {
        return Err(format!("one call copies at most {MAX_FILES} files."));
    }
    let mut sources = Vec::with_capacity(files.len());
    for file in &files {
        sources.push(find_in_skill(dir, file).await?);
    }
    if sources.iter().map(|(_, len)| len).sum::<u64>() > MAX_BYTES {
        return Err("these files are over 64 MB together.".into());
    }
    let overwrite = args.get("overwrite").and_then(Value::as_bool) == Some(true);
    let mut copies: Vec<Copy> = Vec::with_capacity(files.len());
    for (file, (source, _)) in files.iter().zip(&sources) {
        let bytes = tokio::fs::read(source)
            .await
            .map_err(|e| format!("could not read '{file}': {e}"))?;
        let path = copied_to(file, args);
        let target = resolve_path(&path, ctx.workdir.as_deref()).map_err(bare)?;
        // Names that differ only in case are one file on many disks.
        let key = |p: &Path| p.to_string_lossy().to_lowercase();
        if let Some(twin) = copies.iter().find(|c| key(&c.target) == key(&target)) {
            if twin.bytes != bytes {
                return Err(format!(
                    "two of these files would both be {path}. Copy them in two calls, to two \
                     folders."
                ));
            }
            continue;
        }
        if target.is_dir() {
            return Err(format!(
                "{path} is a folder in the project. Name another folder in 'to'."
            ));
        }
        let there = holds(&target, &bytes).await;
        if target.exists() && !there && !overwrite {
            return Err(format!(
                "{path} already exists and differs from the skill's file. Keep it, name another \
                 folder in 'to', or pass overwrite: true to replace it."
            ));
        }
        copies.push(Copy {
            path,
            target,
            bytes,
            there,
            note: None,
        });
    }
    Ok(copies)
}

fn bare(e: String) -> String {
    e.strip_prefix("Error: ").map(String::from).unwrap_or(e)
}

async fn copy(args: &Value, ctx: &ToolExecContext) -> Result<String, String> {
    if let Some(why) = tidy_refusal(COPY_SKILL_FILES_TOOL, ctx) {
        return Err(why);
    }
    let skill = args
        .get("skill")
        .and_then(Value::as_str)
        .ok_or("missing required argument 'skill'")?;
    let dir = find_skill_dir(ctx, skill).ok_or_else(|| format!("skill '{skill}' not found"))?;
    let workdir = ctx.workdir.as_deref();
    let mut copies = prepare(&dir, args, ctx).await?;
    // A chat's user is asked about each file in the way, before any is written.
    for c in copies.iter_mut().filter(|c| !c.there) {
        let to = file_conflict::settle(ctx, &c.path, c.target.clone(), |name| {
            resolve_path(name, workdir)
        })
        .await?;
        (c.path, c.target, c.note) = (to.path, to.target, to.note);
    }
    let mut lines = Vec::new();
    for c in &copies {
        let at = shown(&c.target, workdir);
        if c.there {
            lines.push(format!("- {at} (already there, unchanged)"));
            continue;
        }
        if let Err(e) = io::write(ctx, &c.target, &c.bytes).await {
            return Err(match lines.is_empty() {
                true => e,
                false => format!("{e}\nThese were done before it:\n{}", lines.join("\n")),
            });
        }
        // A copy is a start to work from: it may be written whole again.
        file_conflict::wrote(ctx, &c.target);
        file_conflict::edited(ctx, &c.target);
        lines.push(format!("- {at} ({} bytes)", c.bytes.len()));
        lines.extend(c.note.clone());
    }
    Ok(format!("Copied from the skill:\n{}", lines.join("\n")))
}

pub struct CopySkillFilesTool;

#[async_trait]
impl NativeTool for CopySkillFilesTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            COPY_SKILL_FILES_TOOL,
            "Copy files of a skill into the project unchanged, such as its example code. Use it \
             instead of reading a file and writing it out again.",
            json!({
                "type": "object",
                "properties": {
                    "skill": { "type": "string", "description": "Skill name" },
                    "files": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Paths inside the skill's folder, as load_skill lists them."
                    },
                    "to": {
                        "type": "string",
                        "description": "The folder they go into, made if it is missing. Default: the working folder itself."
                    },
                    "overwrite": {
                        "type": "boolean",
                        "description": "Replace files that exist and differ."
                    }
                },
                "required": ["skill", "files"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: COPY_SKILL_FILES_TOOL.into(),
            family: "skills".into(),
            deferred_on_lean: true,
            covering_skill: None,
            parallel_safe: false,
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolExecContext) -> ToolOutput {
        match copy(&args, ctx).await {
            Ok(done) => ToolOutput::ok(done),
            Err(e) => ToolOutput::err(format!("Error: {e}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::delegates::FileConflictDecision;
    use crate::tools::file_conflict::tests::Person;
    use crate::tools::native::fs::tests::ctx_for;
    use crate::tools::registry::ToolModeProfile;

    /// A Code turn in a project, whose user has the skill `waves`.
    fn fixture() -> (tempfile::TempDir, PathBuf, ToolExecContext) {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let skill = root.join("data/skills/waves");
        std::fs::create_dir_all(skill.join("examples")).unwrap();
        std::fs::write(
            skill.join("SKILL.md"),
            "---\nname: waves\ndescription: d\n---\n",
        )
        .unwrap();
        std::fs::write(skill.join("examples/a.js"), "one").unwrap();
        std::fs::write(skill.join("examples/b.bin"), [0u8, 255, 1]).unwrap();
        std::fs::write(skill.join("a.js"), "another").unwrap();
        std::fs::write(root.join("data/secret.txt"), "secret").unwrap();
        let project = root.join("project");
        std::fs::create_dir(&project).unwrap();
        let mut ctx = ctx_for(&project);
        ctx.profile = ToolModeProfile::Code;
        ctx.user_paths = Some(crate::scope::UserPaths {
            root: root.join("data"),
        });
        (tmp, project, ctx)
    }

    async fn run(ctx: &ToolExecContext, args: Value) -> Result<String, String> {
        let out = CopySkillFilesTool.execute(args, ctx).await;
        if out.is_error {
            Err(out.content)
        } else {
            Ok(out.content)
        }
    }

    fn call(files: &[&str]) -> Value {
        json!({ "skill": "waves", "files": files })
    }

    #[test]
    fn a_call_names_the_files_it_writes() {
        let of = |args: Value| files_of(&args);
        assert_eq!(of(call(&["examples/a.js", "b.js"])), ["a.js", "b.js"]);
        for to in ["web", "web/", " web "] {
            let args = json!({ "skill": "waves", "files": "examples/a.js", "to": to });
            assert_eq!(of(args), ["web/a.js"], "{to:?}");
        }
        for to in ["", ".", "./"] {
            let args = json!({ "skill": "waves", "files": ["a.js"], "to": to });
            assert_eq!(of(args), ["a.js"], "{to:?}");
        }
        // Not the project: the file tools refuse it, as they do any other.
        let root = json!({ "skill": "waves", "files": ["a.js"], "to": "/" });
        assert_eq!(of(root), ["/a.js"]);
        assert!(of(json!({ "skill": "waves" })).is_empty());
    }

    #[tokio::test]
    async fn files_arrive_as_they_are() {
        let (_tmp, project, ctx) = fixture();
        let mut args = call(&["examples/a.js", "examples/b.bin"]);
        args["to"] = json!("src/fx");
        let said = run(&ctx, args.clone()).await.unwrap();
        assert!(said.contains("a.js (3 bytes)"), "{said}");
        assert_eq!(std::fs::read(project.join("src/fx/a.js")).unwrap(), b"one");
        assert_eq!(
            std::fs::read(project.join("src/fx/b.bin")).unwrap(),
            [0u8, 255, 1]
        );
        // The same again writes nothing, and is no mistake.
        let first = project.join("src/fx/a.js");
        let old = std::time::SystemTime::UNIX_EPOCH;
        let file = std::fs::File::options().write(true).open(&first).unwrap();
        file.set_modified(old).unwrap();
        let said = run(&ctx, args).await.unwrap();
        assert!(said.contains("a.js (already there, unchanged)"), "{said}");
        assert_eq!(first.metadata().unwrap().modified().unwrap(), old);
    }

    #[tokio::test]
    async fn a_file_that_was_there_stays_the_users_in_a_chat() {
        let (_tmp, project, mut ctx) = fixture();
        std::fs::write(project.join("a.js"), "one").unwrap();
        ctx.profile = ToolModeProfile::Chat;
        let person = Person::who(FileConflictDecision::KeepExisting);
        ctx.interaction = person.clone();
        run(&ctx, call(&["examples/a.js"])).await.unwrap();
        assert!(person.asked.lock().unwrap().is_empty());
        // Writing over it later in the turn still asks.
        let write = crate::tools::native::fs::FsWriteTextTool::default();
        let out = write
            .execute(json!({ "path": "a.js", "content": "new" }), &ctx)
            .await;
        assert!(out.is_error);
        assert_eq!(person.asked.lock().unwrap().as_slice(), ["a.js"]);
    }

    #[tokio::test]
    async fn a_call_that_cannot_work_asks_nothing_and_writes_nothing() {
        let (_tmp, project, mut ctx) = fixture();
        std::fs::write(project.join("a.js"), "mine").unwrap();
        std::fs::create_dir(project.join("b.bin")).unwrap();
        ctx.profile = ToolModeProfile::Chat;
        let person = Person::who(FileConflictDecision::Overwrite);
        ctx.interaction = person.clone();
        for (files, why) in [
            (&["a.js", "missing.js"], "no file 'missing.js'"),
            (&["a.js", "examples/a.js"], "would both be a.js"),
            (&["a.js", "examples/b.bin"], "b.bin is a folder"),
        ] {
            let mut args = call(files);
            args["overwrite"] = json!(true);
            let said = run(&ctx, args).await.unwrap_err();
            assert!(said.contains(why), "{said}");
        }
        assert!(person.asked.lock().unwrap().is_empty());
        assert_eq!(
            std::fs::read_to_string(project.join("a.js")).unwrap(),
            "mine"
        );
    }

    #[tokio::test]
    async fn names_that_differ_in_case_are_one_file() {
        let (tmp, project, ctx) = fixture();
        let skill = tmp.path().join("data/skills/waves");
        std::fs::write(skill.join("examples/Wave.js"), "1").unwrap();
        std::fs::write(skill.join("wave.js"), "2").unwrap();
        run(&ctx, call(&["examples/Wave.js", "wave.js"]))
            .await
            .unwrap_err();
        assert_eq!(std::fs::read_dir(&project).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn a_changed_file_is_replaced_only_when_told() {
        let (_tmp, project, ctx) = fixture();
        std::fs::write(project.join("a.js"), "mine").unwrap();
        let mut args = call(&["examples/b.bin", "examples/a.js"]);
        let why = run(&ctx, args.clone()).await.unwrap_err();
        assert!(why.contains("a.js already exists"), "{why}");
        assert!(!project.join("b.bin").exists(), "nothing was written");
        args["overwrite"] = json!(true);
        run(&ctx, args).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(project.join("a.js")).unwrap(),
            "one"
        );
    }

    #[tokio::test]
    async fn a_chat_still_asks_before_it_replaces() {
        let (_tmp, project, mut ctx) = fixture();
        std::fs::write(project.join("a.js"), "mine").unwrap();
        ctx.profile = ToolModeProfile::Chat;
        let person = Person::who(FileConflictDecision::KeepExisting);
        ctx.interaction = person.clone();
        let mut args = call(&["examples/a.js"]);
        args["overwrite"] = json!(true);
        run(&ctx, args).await.unwrap_err();
        assert_eq!(person.asked.lock().unwrap().as_slice(), ["a.js"]);
        assert_eq!(
            std::fs::read_to_string(project.join("a.js")).unwrap(),
            "mine"
        );
    }

    #[tokio::test]
    async fn nothing_outside_the_skill_is_copied_even_by_a_turn_let_out() {
        let (tmp, project, ctx) = fixture();
        let secret = tmp.path().join("data/secret.txt");
        for file in [
            "../../secret.txt",
            "examples/../../../secret.txt",
            secret.to_str().unwrap(),
        ] {
            for out in [false, true] {
                let why =
                    crate::path_util::with_folder_unconfined(out, run(&ctx, call(&[file]))).await;
                let why = why.unwrap_err();
                assert!(why.contains("not in the skill's folder"), "{file}: {why}");
            }
        }
        #[cfg(unix)]
        {
            let link = tmp.path().join("data/skills/waves/link.txt");
            std::os::unix::fs::symlink(&secret, link).unwrap();
            for out in [false, true] {
                crate::path_util::with_folder_unconfined(out, run(&ctx, call(&["link.txt"])))
                    .await
                    .unwrap_err();
            }
        }
        assert_eq!(std::fs::read_dir(&project).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn the_copy_stays_in_the_turns_folder() {
        let (tmp, _project, ctx) = fixture();
        let elsewhere = tmp.path().join("elsewhere");
        for to in ["..", "../elsewhere", elsewhere.to_str().unwrap()] {
            let mut args = call(&["a.js"]);
            args["to"] = json!(to);
            let why = run(&ctx, args).await.unwrap_err();
            assert!(why.contains("outside"), "{to}: {why}");
        }
    }

    #[tokio::test]
    async fn a_turn_that_may_not_write_copies_nothing() {
        let (_tmp, project, mut ctx) = fixture();
        ctx.read_only = true;
        let why = run(&ctx, call(&["a.js"])).await.unwrap_err();
        assert!(why.contains("read-only"), "{why}");
        ctx.read_only = false;
        ctx.profile = ToolModeProfile::Guest;
        run(&ctx, call(&["a.js"])).await.unwrap_err();
        assert!(!project.join("a.js").exists());
    }

    #[tokio::test]
    async fn a_wrong_call_says_what_the_skill_has() {
        let (_tmp, project, ctx) = fixture();
        for args in [call(&[]), call(&["ocean.js"]), call(&["examples"])] {
            let why = run(&ctx, args).await.unwrap_err();
            assert!(why.contains("a.js, examples/a.js, examples/b.bin"), "{why}");
        }
        // These resolve to a file, and leave it no name.
        for file in ["a.js/", "a.js/.", "examples/.."] {
            let mut args = call(&[file]);
            args["to"] = json!("src");
            let why = run(&ctx, args).await.unwrap_err();
            assert!(why.contains("names no file"), "{file}: {why}");
        }
        assert!(run(&ctx, json!({ "skill": "nope", "files": ["a.js"] }))
            .await
            .is_err());
        assert_eq!(std::fs::read_dir(&project).unwrap().count(), 0);
    }
}
