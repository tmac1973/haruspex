//! What a page does to a job's files with no turn, over `/api/v1/rpc/{cmd}`:
//! saving a proposed job's spec, and Review assets on an asset generation
//! job.
//!
//! The commands have the window's names and answers and do less. The folder
//! is one core checked, a path is relative to it and names nothing hidden
//! (`.git`, `.env`), only a `.json` file is written, only a picture is read
//! as bytes, and a file is only ever moved into the `.history` folder beside
//! it. Each needs Drive scope: a device that may only look has the files of
//! saved Code sessions, not those of any folder it names.

use std::path::Path;

use haruspex_core::http_api::{FolderArg, HostRpcAccess};
use haruspex_core::rpc_args::{parse, to_json};
use serde::Deserialize;
use serde_json::Value;

use crate::fs_tools::{bytes, path, text};

pub const COMMANDS: &[(&str, HostRpcAccess)] = &[
    ("fs_path_exists", HostRpcAccess::Drive),
    ("fs_read_text_full", HostRpcAccess::Drive),
    ("fs_picture_base64", HostRpcAccess::Drive),
    ("fs_write_text", HostRpcAccess::Drive),
    ("fs_move_in_workdir", HostRpcAccess::Drive),
];

/// Where a replaced asset goes, beside it (`review.ts`'s `historyPath`).
const HISTORY: &str = ".history";

/// What `cmd` needs of the caller; `None` when it isn't one of these.
pub fn access(cmd: &str) -> Option<HostRpcAccess> {
    COMMANDS.iter().find(|(c, _)| *c == cmd).map(|(_, a)| *a)
}

/// The folder each of them works in, which core checks.
pub fn folder_arg(cmd: &str) -> Option<FolderArg> {
    access(cmd).map(|_| FolderArg::At("workdir"))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileArgs {
    rel_path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WriteArgs {
    rel_path: String,
    content: String,
    #[serde(default)]
    overwrite: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MoveArgs {
    from_rel: String,
    to_rel: String,
}

/// The parts of `raw`, a path in the folder. An absolute one is refused even
/// where the file tools take it: the scratch folder they reach is everyone's.
fn parts(raw: &str) -> Result<Vec<&str>, String> {
    let all: Vec<&str> = raw.split(['/', '\\']).collect();
    let ok = all.iter().all(|p| !p.trim().is_empty() && !p.contains(':'));
    if !ok || all.contains(&"..") {
        return Err(format!("{raw} isn't a path in the job's folder."));
    }
    Ok(all.into_iter().filter(|p| *p != ".").collect())
}

/// Refuse `raw` when it leaves the folder or names something hidden.
fn check(raw: &str) -> Result<(), String> {
    if parts(raw)?.iter().any(|p| p.trim().starts_with('.')) {
        return Err(format!("{raw} is hidden, so a browser can't use it."));
    }
    Ok(())
}

fn check_write(raw: &str) -> Result<(), String> {
    check(raw)?;
    let json = Path::new(raw)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("json"));
    if !json {
        return Err(format!("A browser writes only .json files, not {raw}."));
    }
    Ok(())
}

/// A move that sets a file aside: `from` into [`HISTORY`] beside it.
fn check_move(from: &str, to: &str) -> Result<(), String> {
    check(from)?;
    let mut dir = parts(from)?;
    dir.pop();
    dir.push(HISTORY);
    let to_parts = parts(to)?;
    match to_parts.split_last() {
        Some((name, parents)) if parents == dir && !name.trim().starts_with('.') => Ok(()),
        _ => Err(format!(
            "A browser moves a file only into the {HISTORY} folder beside it."
        )),
    }
}

/// Run `cmd` in `folder`, which core checked for the caller.
pub async fn call(cmd: &str, args: Value, folder: String) -> Result<Value, String> {
    match cmd {
        "fs_path_exists" => {
            let a: FileArgs = parse(args)?;
            check(&a.rel_path)?;
            to_json(path::fs_path_exists(folder, a.rel_path).await?)
        }
        "fs_read_text_full" => {
            let a: FileArgs = parse(args)?;
            check(&a.rel_path)?;
            to_json(text::fs_read_text_full(folder, a.rel_path).await?)
        }
        "fs_picture_base64" => {
            let a: FileArgs = parse(args)?;
            check(&a.rel_path)?;
            to_json(bytes::fs_picture_base64(folder, a.rel_path).await?)
        }
        "fs_write_text" => {
            let a: WriteArgs = parse(args)?;
            check_write(&a.rel_path)?;
            text::fs_write_text(folder, a.rel_path, a.content, a.overwrite).await?;
            Ok(Value::Null)
        }
        "fs_move_in_workdir" => {
            let a: MoveArgs = parse(args)?;
            check_move(&a.from_rel, &a.to_rel)?;
            bytes::fs_move_in_workdir(folder, a.from_rel, a.to_rel).await?;
            Ok(Value::Null)
        }
        _ => Err(format!("Unknown RPC command: {cmd}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::temp_dir;
    use serde_json::json;

    async fn run(dir: &Path, cmd: &str, args: Value) -> Result<Value, String> {
        call(cmd, args, dir.to_string_lossy().into_owned()).await
    }

    #[tokio::test]
    async fn a_spec_is_written_once_and_read_back() {
        let d = temp_dir("page-spec");
        let spec = "assets/specs.json";
        let exists = || run(&d, "fs_path_exists", json!({ "relPath": spec }));
        assert_eq!(exists().await.unwrap(), json!(false));
        let write = |content: &'static str| {
            let args = json!({ "relPath": spec, "content": content, "overwrite": false });
            run(&d, "fs_write_text", args)
        };
        write("{}").await.unwrap();
        assert_eq!(exists().await.unwrap(), json!(true));
        assert!(write("[]").await.is_err());
        let read = run(&d, "fs_read_text_full", json!({ "relPath": spec })).await;
        assert_eq!(read.unwrap(), json!("{}"));
    }

    #[tokio::test]
    async fn a_reviewed_picture_is_shown_and_set_aside() {
        let d = temp_dir("page-review");
        std::fs::create_dir_all(d.join("assets")).unwrap();
        std::fs::write(d.join("assets/a.png"), b"png").unwrap();
        std::fs::write(d.join("notes.txt"), b"text").unwrap();
        let picture = |p: &str| run(&d, "fs_picture_base64", json!({ "relPath": p }));
        assert_eq!(picture("assets/a.png").await.unwrap(), json!("cG5n"));
        assert!(picture("notes.txt").await.is_err());
        let to = json!({ "fromRel": "assets/a.png", "toRel": "assets/.history/a-1.png" });
        run(&d, "fs_move_in_workdir", to).await.unwrap();
        assert!(d.join("assets/.history/a-1.png").is_file());
    }

    #[tokio::test]
    async fn a_page_keeps_to_the_folder_and_what_it_shows() {
        let d = temp_dir("page-refused");
        std::fs::create_dir_all(d.join(".git")).unwrap();
        std::fs::write(d.join(".env"), b"KEY=1").unwrap();
        std::fs::write(d.join("a.png"), b"png").unwrap();
        let abs = d.join("a.png").to_string_lossy().into_owned();
        for p in [
            "../x.json",
            "a/../../x.json",
            ".env",
            "./.env",
            &abs,
            "",
            "C:\\x.json",
        ] {
            for cmd in ["fs_path_exists", "fs_read_text_full", "fs_picture_base64"] {
                assert!(
                    run(&d, cmd, json!({ "relPath": p })).await.is_err(),
                    "{cmd} {p}"
                );
            }
        }
        for p in [".git/x.json", "run.sh", "json", "../x.json"] {
            let args = json!({ "relPath": p, "content": "x", "overwrite": true });
            assert!(run(&d, "fs_write_text", args).await.is_err(), "{p}");
        }
        for to in [
            "b.png",
            ".git/hooks",
            "x/.history/a.png",
            ".history/../b.png",
        ] {
            let args = json!({ "fromRel": "a.png", "toRel": to });
            assert!(run(&d, "fs_move_in_workdir", args).await.is_err(), "{to}");
        }
        assert!(d.join("a.png").is_file());
    }
}
