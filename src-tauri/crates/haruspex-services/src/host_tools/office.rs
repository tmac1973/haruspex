//! Documents, spreadsheets and slide decks with no window open.
//!
//! The office writers (`fs_write_document`, `fs_write_spreadsheet`,
//! `fs_write_slides`) build their files in TypeScript: pdfmake for a PDF,
//! the window's Word and OpenDocument builders, PptxGenJS for a deck. While a
//! window is attached it answers them. With none (the app in the tray, a job,
//! a turn from another device) the same code runs in the bundled Node:
//! `scripts/build-office-builder.mjs` bundles `src/lib/office/nodeEntry.ts`
//! to `static/helpers/office-builder.mjs`, which ships inside the app.
//!
//! The builder and Rust talk in JSON lines. Rust sends the request; the
//! builder may ask for a picture's bytes (`fs_read_bytes`, checked against
//! the working folder here, as the window's command does) or for a GIF as a
//! PNG (`gif_to_png`: Node has no canvas); then it sends what it built. Rust
//! writes the file with the window's own writers, so the same checks apply.
//!
//! A model that can see is shown what it wrote, as in the window: a PDF's
//! pages, or a deck's slides as LibreOffice draws them, as numbered sheets
//! drawn by PDFium ([`crate::fs_tools::pdf_pages`]).
//!
//! A chat followed from a browser is asked before a file is replaced
//! ([`file_conflict`]); with nobody to ask, the write replaces it. What the
//! window does that this doesn't: refuse a second write of a path in one turn.

use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use haruspex_core::inference::CancellationToken;
use haruspex_core::tools::{
    created_files, file_conflict, ToolDefinition, ToolExecContext, ToolMeta, ToolOutput,
};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::fs_tools::path::{resolve_in_workdir, workdir_path};

/// The tools this runs with no window.
pub const TOOLS: &[&str] = &[
    "fs_write_document",
    "fs_write_spreadsheet",
    "fs_write_slides",
];

/// The builder's name among the app's helper scripts.
pub const SCRIPT: &str = "office-builder.mjs";

/// How long one build may take: a long deck of photos is the slow case.
const BUILD_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// The largest picture the builder may ask for. The builders hold each to
/// 10 MB themselves; this keeps a wrong path from reading a huge file.
const MAX_READ_BYTES: u64 = 64 * 1_048_576;

/// What the builder sends back (`OfficeBuilt` in `src/lib/office/build.ts`).
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Built {
    Refused {
        error: String,
    },
    File {
        path: String,
        ext: String,
        #[serde(default)]
        bytes: Option<String>,
        #[serde(default)]
        pages: Option<u32>,
        /// For .xlsx and .ods: `XlsxSheet`s.
        #[serde(default)]
        sheets: Option<Value>,
        /// For .odp: `Slide`s, and their orientation.
        #[serde(default)]
        slides: Option<Value>,
        #[serde(default)]
        orientation: Option<crate::fs_tools::slides::SlideOrientation>,
        #[serde(default)]
        notes: Vec<String>,
    },
}

/// One message from the builder.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
enum FromBuilder {
    Call { id: u64, cmd: String, args: Value },
    Done(Box<Built>),
}

/// What the office writers run on: the app's cache folder and the builder
/// script. The app builds one from its handle; a server builds its own.
#[derive(Clone)]
pub struct OfficeHost {
    /// The cache folder a deck's PDF is drawn in, or why there is none.
    pub cache_dir: Result<PathBuf, String>,
    /// The builder, put where Node can run it; `None` when it isn't there.
    pub script: std::sync::Arc<dyn Fn() -> Option<PathBuf> + Send + Sync>,
}

/// The office writers for turns with no window.
#[derive(Clone)]
pub struct HeadlessOffice {
    host: OfficeHost,
    /// Writes of each path in each turn, as `(turn, path)`: how many
    /// rewrites a preview still offers.
    writes: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<(String, String), u32>>>,
}

impl HeadlessOffice {
    pub fn new(host: OfficeHost) -> Self {
        Self {
            host,
            writes: Default::default(),
        }
    }

    /// Count a write of `path` in the turn; the rewrites it has had, this one
    /// included. Only the newest turns are kept.
    fn count_write(&self, turn: &str, path: &str) -> u32 {
        use crate::sync_util::LockExt;
        let mut writes = self.writes.lock_or_recover();
        if writes.len() > 256 {
            writes.retain(|(t, _), _| t == turn);
        }
        let n = writes
            .entry((turn.to_string(), path.to_string()))
            .or_insert(0);
        *n += 1;
        *n - 1
    }

    /// After a PDF or deck is written: when the model can see, hand it the
    /// pages as sheets and say so (`attachPdfPreview`, `attachPreview`).
    /// Otherwise, or when drawing fails, the answer is left as it was.
    async fn preview(
        &self,
        mut out: ToolOutput,
        written: Written,
        ctx: &ToolExecContext,
    ) -> ToolOutput {
        use crate::fs_tools::pdf_pages::{DOCUMENT_SHEETS, SLIDE_SHEETS};
        let rewrites = self.count_write(&ctx.turn_id, &written.path);
        if ctx.descriptor.as_ref().is_some_and(|d| !d.vision) {
            return out;
        }
        let deck = matches!(written.ext.as_str(), "pptx" | "odp");
        let pdf = match (deck, written.pdf) {
            (false, Some(pdf)) => pdf,
            (true, _) => {
                let wd = written.workdir.to_string_lossy().into_owned();
                match deck_pdf(&self.host, &wd, &written.path).await {
                    Ok(pdf) => pdf,
                    Err(e) => {
                        log::debug!("No slide preview: {e}");
                        return out;
                    }
                }
            }
            _ => return out,
        };
        let layout = if deck { SLIDE_SHEETS } else { DOCUMENT_SHEETS };
        let drawn = tokio::task::spawn_blocking(move || {
            let pdfium = crate::fs_tools::pdf_read::pdfium().ok_or("PDFium isn't available")?;
            crate::fs_tools::pdf_pages::render_sheets(pdfium, &pdf, layout)
        })
        .await;
        let (sheets, shown, total) = match drawn {
            Ok(Ok(drawn)) => drawn,
            Ok(Err(e)) => {
                log::warn!("Preview failed: {e}");
                return out;
            }
            Err(e) => {
                log::warn!("Preview failed: {e}");
                return out;
            }
        };
        let text = if deck {
            deck_preview_text(shown, total, &written.path, rewrites < MAX_DECK_REWRITES)
        } else {
            pdf_preview_text(shown, total, &written.path, rewrites < MAX_DRAFT_REWRITES)
        };
        out.content.push_str(&text);
        out.model_images = sheets
            .iter()
            .enumerate()
            .map(|(i, data_url)| haruspex_core::tools::ModelImage {
                label: format!("{}#sheet{}", written.path, i + 1),
                data_url: data_url.clone(),
            })
            .collect();
        out.images = sheets;
        out
    }

    /// Node and the builder, when both are here.
    fn runtime(&self) -> Option<(PathBuf, PathBuf)> {
        let node = crate::runtimes::node_path().ok()?;
        let script = (self.host.script)()?;
        Some((node, script))
    }

    /// Their schemas, the ones core offers for the window, while Node and the
    /// builder are here to run them.
    pub fn definitions(&self) -> Vec<(ToolDefinition, ToolMeta)> {
        if self.runtime().is_none() {
            return Vec::new();
        }
        TOOLS
            .iter()
            .filter_map(|name| haruspex_core::tools::default_external_schema(name))
            .collect()
    }

    /// Build and write `name`'s file here, or `None` to leave it to the
    /// window: whenever one is attached, which also asks before replacing a
    /// file and shows a preview.
    pub async fn execute(
        &self,
        name: &str,
        args: &Value,
        ctx: &ToolExecContext,
    ) -> Option<ToolOutput> {
        if !TOOLS.contains(&name) {
            return None;
        }
        if ctx.external.as_ref().is_some_and(|ext| ext.supports(name)) {
            return None;
        }
        let Some((node, script)) = self.runtime() else {
            return Some(ToolOutput::err(format!(
                "Error: '{name}' runs in the Haruspex window, which is not open."
            )));
        };
        let Some(workdir) = ctx.workdir.clone() else {
            return Some(ToolOutput::err(
                "Error: this tool requires an active workspace directory",
            ));
        };
        let request = json!({
            "tool": name,
            "args": args,
            "workdir": workdir.to_string_lossy(),
        });
        let built = run_builder(&node, &script, &request, &workdir, &ctx.cancel).await;
        Some(match built {
            Ok(built) => match write(name, built, &workdir, ctx).await {
                (out, Some(written)) => self.preview(out, written, ctx).await,
                (out, None) => out,
            },
            Err(e) => error_output(&format!("{name} failed: {e}")),
        })
    }
}

/// A refusal as the window words one: `{"error": …}`.
fn error_output(message: &str) -> ToolOutput {
    ToolOutput::err(json!({ "error": message }).to_string())
}

/// Run the builder on `request` and answer its calls until it has built.
/// A deck's PDF, drawn in the host's cache folder.
async fn deck_pdf(host: &OfficeHost, workdir: &str, rel_path: &str) -> Result<Vec<u8>, String> {
    let cache = host.cache_dir.as_deref().map_err(Clone::clone)?;
    crate::fs_tools::preview::deck_pdf_in(cache, workdir, rel_path).await
}

async fn run_builder(
    node: &Path,
    script: &Path,
    request: &Value,
    workdir: &Path,
    cancel: &CancellationToken,
) -> Result<Built, String> {
    let mut cmd = std::process::Command::new(node);
    cmd.arg(script)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    crate::process_util::apply_no_window(&mut cmd);
    let mut cmd = tokio::process::Command::from(cmd);
    cmd.kill_on_drop(true);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("couldn't start the bundled Node: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("no stdin")?;
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let mut stderr = child.stderr.take().ok_or("no stderr")?;
    let mut lines = BufReader::new(stdout).lines();
    send(&mut stdin, &json!({ "request": request })).await?;

    let talk = async {
        while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<FromBuilder>(&line) {
                Ok(FromBuilder::Call { id, cmd, args }) => {
                    let reply = match answer(&cmd, &args, workdir).await {
                        Ok(value) => json!({ "id": id, "ok": true, "value": value }),
                        Err(error) => json!({ "id": id, "ok": false, "error": error }),
                    };
                    send(&mut stdin, &json!({ "reply": reply })).await?;
                }
                Ok(FromBuilder::Done(built)) => return Ok(*built),
                Err(e) => return Err(format!("the builder sent something unreadable ({e})")),
            }
        }
        let mut err = String::new();
        let _ = tokio::io::AsyncReadExt::read_to_string(&mut stderr, &mut err).await;
        let last = err
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("");
        Err(format!("the builder stopped without an answer. {last}")
            .trim()
            .to_string())
    };
    let outcome = tokio::select! {
        out = talk => out,
        _ = cancel.cancelled() => Err("Cancelled".into()),
        _ = tokio::time::sleep(BUILD_TIMEOUT) => Err("it took too long".into()),
    };
    let _ = child.start_kill();
    outcome
}

async fn send(stdin: &mut tokio::process::ChildStdin, message: &Value) -> Result<(), String> {
    let mut line = message.to_string();
    line.push('\n');
    stdin
        .write_all(line.as_bytes())
        .await
        .map_err(|e| format!("the builder stopped: {e}"))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadArgs {
    rel_path: String,
}

#[derive(Deserialize)]
struct GifArgs {
    bytes: String,
}

/// The builder's calls, base64 both ways.
async fn answer(cmd: &str, args: &Value, workdir: &Path) -> Result<String, String> {
    let b64 = base64::engine::general_purpose::STANDARD;
    match cmd {
        // As the window's `fs_read_bytes`: only inside the working folder.
        "fs_read_bytes" => {
            let a: ReadArgs = serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
            let workdir = workdir_path(&workdir.to_string_lossy())?;
            let resolved = resolve_in_workdir(&workdir, &a.rel_path)?;
            if !resolved.is_file() {
                return Err(crate::fs_tools::path::not_a_file(&resolved, &a.rel_path));
            }
            let size = std::fs::metadata(&resolved).map(|m| m.len()).unwrap_or(0);
            if size > MAX_READ_BYTES {
                return Err(format!("Image {} is too large ({size} bytes).", a.rel_path));
            }
            let bytes = tokio::fs::read(&resolved)
                .await
                .map_err(|e| format!("Failed to read {}: {}", a.rel_path, e))?;
            Ok(b64.encode(bytes))
        }
        "gif_to_png" => {
            let a: GifArgs = serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
            let gif = b64.decode(a.bytes).map_err(|e| e.to_string())?;
            Ok(b64.encode(gif_to_png(&gif)?))
        }
        _ => Err(format!("{cmd} isn't available without the window.")),
    }
}

/// A GIF's first frame as a PNG.
fn gif_to_png(gif: &[u8]) -> Result<Vec<u8>, String> {
    let fail = || "A GIF in the document could not be converted to PNG.".to_string();
    let image =
        image::load_from_memory_with_format(gif, image::ImageFormat::Gif).map_err(|_| fail())?;
    let mut out = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(|_| fail())?;
    Ok(out.into_inner())
}

/// " (3 pages)", as the window's `pagesNote` says a PDF's length.
fn pages_note(pages: Option<u32>) -> String {
    match pages {
        Some(1) => " (1 page)".into(),
        Some(n) if n > 1 => format!(" ({n} pages)"),
        _ => String::new(),
    }
}

/// Rewrites one document may have in a turn (`MAX_DRAFT_REWRITES`), and one
/// deck (`MAX_REWRITES`).
const MAX_DRAFT_REWRITES: u32 = 3;
const MAX_DECK_REWRITES: u32 = 2;

/// A file written, for its preview: a PDF's bytes, or a deck to draw.
struct Written {
    path: String,
    ext: String,
    workdir: PathBuf,
    pdf: Option<Vec<u8>>,
}

/// What the answer says alongside a PDF's sheets (`pdfPreviewText`).
fn pdf_preview_text(shown: usize, total: usize, path: &str, can_rewrite: bool) -> String {
    let which = if shown < total {
        format!("pages 1–{shown} of {total}")
    } else if total == 1 {
        "its page".into()
    } else {
        format!("all {total} pages")
    };
    let fix = if can_rewrite {
        format!("If something needs fixing, write the whole document again to \"{path}\", keeping its first line or most of its lines.")
    } else {
        "It has been rewritten as many times as it can be this turn, so tell the user what still needs fixing.".into()
    };
    format!(
        "\nThe sheets show {which} as printed, numbered. Check for a heading alone at the foot \
         of a page, a table too narrow to read, a picture missing or too small, and a page \
         left mostly empty. If the user asked for a length, check the page count. {fix} \
         If they look right, say so briefly."
    )
}

/// What the answer says alongside a deck's sheets (`previewText`).
fn deck_preview_text(shown: usize, total: usize, path: &str, can_rewrite: bool) -> String {
    let which = if shown < total {
        format!("slides 1–{shown} of {total}")
    } else {
        format!("all {total} slides")
    };
    let fix = if can_rewrite {
        format!("If one needs fixing, write the whole deck again to \"{path}\", keeping the slides that are fine.")
    } else {
        "It has been rewritten as many times as it can be this turn, so tell the user what still needs fixing.".into()
    };
    format!(
        "\nThe sheets show {which} as LibreOffice draws them, numbered. Check each for text \
         that runs off the slide or over a picture, a chart or table too small to read, and \
         colours that don't read. {fix} If they look right, say so briefly."
    )
}

/// Write what the builder built with the window's writers, settling first what
/// happens to a file that is there, and answer as the window does; with what was written, for
/// its preview.
async fn write(
    tool: &str,
    built: Built,
    workdir: &Path,
    ctx: &ToolExecContext,
) -> (ToolOutput, Option<Written>) {
    let (path, ext, bytes, pages, sheets, slides, orientation, notes) = match built {
        Built::Refused { error } => return (error_output(&error), None),
        Built::File {
            path,
            ext,
            bytes,
            pages,
            sheets,
            slides,
            orientation,
            notes,
        } => (path, ext, bytes, pages, sheets, slides, orientation, notes),
    };
    let target = match resolve_in_workdir(workdir, &path) {
        Ok(p) => p,
        Err(e) => return (error_output(&format!("{tool} failed: {e}")), None),
    };
    let settled =
        file_conflict::settle(ctx, &path, target, |name| resolve_in_workdir(workdir, name)).await;
    let file_conflict::Destination { path, target, note } = match settled {
        Ok(to) => to,
        Err(e) => return (error_output(&e), None),
    };
    let mut pdf = None;
    let wd = workdir.to_string_lossy().into_owned();
    let overwrite = Some(true);
    let writing = async {
        let parse = |v: Value| serde_json::from_value(v).map_err(|e| e.to_string());
        match (ext.as_str(), bytes, sheets, slides) {
            ("xlsx", _, Some(sheets), _) => {
                let sheets = parse(sheets)?;
                crate::fs_tools::xlsx::fs_write_xlsx(wd, path.clone(), sheets, overwrite).await
            }
            ("ods", _, Some(sheets), _) => {
                let sheets = parse(sheets)?;
                crate::fs_tools::xlsx::fs_write_ods(wd, path.clone(), sheets, overwrite).await
            }
            ("odp", _, _, Some(slides)) => {
                let slides = serde_json::from_value(slides).map_err(|e| e.to_string())?;
                crate::fs_tools::odp::fs_write_odp(wd, path.clone(), slides, orientation, overwrite)
                    .await
            }
            (ext, Some(bytes), _, _) => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(bytes)
                    .map_err(|e| e.to_string())?;
                if ext == "pdf" {
                    pdf = Some(bytes.clone());
                }
                if ext == "pptx" {
                    crate::fs_tools::pptx::write_deck(&wd, &path, &bytes, overwrite).await
                } else {
                    crate::fs_tools::document_write::write_document(
                        ext, &wd, &path, &bytes, overwrite,
                    )
                    .await
                }
            }
            _ => Err("the builder sent no file".to_string()),
        }
    };
    let scope = created_files::scope_for(ctx.profile, &ctx.session_id);
    let written =
        created_files::track_write(ctx.db.as_deref(), scope.as_deref(), &target, writing).await;
    match written {
        Ok(()) => {
            file_conflict::wrote(ctx, &target);
            let mut out = format!("Wrote: {path}{}", pages_note(pages));
            for note in notes.iter().chain(&note).filter(|n| !n.is_empty()) {
                out.push('\n');
                out.push_str(note);
            }
            let written = Written {
                path,
                ext,
                workdir: workdir.to_path_buf(),
                pdf,
            };
            (ToolOutput::ok(out), Some(written))
        }
        Err(e) => (error_output(&format!("{tool} failed: {e}")), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Node on this machine, for the tests that run a builder.
    fn node() -> Option<PathBuf> {
        let which = if cfg!(windows) { "where" } else { "which" };
        let out = std::process::Command::new(which)
            .arg("node")
            .output()
            .ok()?;
        let path = String::from_utf8(out.stdout).ok()?;
        let first = path.lines().next()?.trim();
        (!first.is_empty()).then(|| PathBuf::from(first))
    }

    /// A stand-in builder: asks for `pic.png`, then sends back its size.
    const FAKE: &str = r#"
import { createInterface } from 'node:readline';
const lines = createInterface({ input: process.stdin });
const out = (m) => process.stdout.write(JSON.stringify(m) + '\n');
lines.on('line', (line) => {
  const m = JSON.parse(line);
  if (m.request) out({ call: { id: 1, cmd: 'fs_read_bytes', args: { workdir: m.request.workdir, relPath: m.request.args.path } } });
  if (m.reply && m.reply.ok) {
    const n = Buffer.from(m.reply.value, 'base64').length;
    out({ done: { path: 'out.pdf', ext: 'pdf', pages: n, notes: ['read ' + n] } });
  }
  if (m.reply && !m.reply.ok) out({ done: { error: m.reply.error } });
});
"#;

    fn fake_builder(dir: &Path) -> PathBuf {
        let script = dir.join("fake.mjs");
        std::fs::write(&script, FAKE).unwrap();
        script
    }

    #[tokio::test]
    async fn the_builder_reads_pictures_through_rust_inside_the_folder() {
        let Some(node) = node() else { return };
        let tmp = tempfile::tempdir().unwrap();
        let script = fake_builder(tmp.path());
        let wd = tmp.path().join("work");
        std::fs::create_dir_all(&wd).unwrap();
        std::fs::write(wd.join("pic.png"), b"12345").unwrap();
        let cancel = CancellationToken::new();

        let req =
            json!({ "tool": "fs_write_document", "args": { "path": "pic.png" }, "workdir": wd });
        match run_builder(&node, &script, &req, &wd, &cancel)
            .await
            .unwrap()
        {
            Built::File { pages, notes, .. } => {
                assert_eq!(pages, Some(5));
                assert_eq!(notes, vec!["read 5".to_string()]);
            }
            other => panic!("{other:?}"),
        }

        let outside = json!({ "tool": "fs_write_document", "args": { "path": "../fake.mjs" }, "workdir": wd });
        match run_builder(&node, &script, &outside, &wd, &cancel)
            .await
            .unwrap()
        {
            Built::Refused { error } => assert!(error.contains("escapes"), "{error}"),
            other => panic!("{other:?}"),
        }
    }

    /// The real builder, when `npm run build:office-builder` has made it:
    /// every format end to end, written by the window's writers.
    #[tokio::test]
    async fn the_built_builder_makes_every_format() {
        let script = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../static/helpers")
            .join(SCRIPT);
        let (Some(node), true) = (node(), script.is_file()) else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let wd = tmp.path();
        let mut gif = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(4, 4)
            .write_to(&mut gif, image::ImageFormat::Gif)
            .unwrap();
        std::fs::write(wd.join("pic.gif"), gif.get_ref()).unwrap();
        let c = ctx(wd);
        let cases = [
            (
                "fs_write_document",
                json!({ "path": "r.pdf", "content": "# Hi\n\n![a](pic.gif)" }),
                "Wrote: r.pdf (1 page)",
            ),
            (
                "fs_write_document",
                json!({ "path": "r.docx", "content": "# Hi" }),
                "Wrote: r.docx",
            ),
            (
                "fs_write_document",
                json!({ "path": "r.odt", "content": "# Hi" }),
                "Wrote: r.odt",
            ),
            (
                "fs_write_spreadsheet",
                json!({ "path": "s.ods", "sheets": [{ "name": "A", "rows": [["n"], [1]] }] }),
                "Wrote: s.ods",
            ),
            (
                "fs_write_slides",
                json!({ "path": "d.pptx", "slides": [{ "title": "One", "bullets": ["a"] }] }),
                "Wrote: d.pptx",
            ),
            (
                "fs_write_slides",
                json!({ "path": "d.odp", "slides": [{ "title": "One", "bullets": ["a"] }] }),
                "Wrote: d.odp",
            ),
        ];
        for (tool, args, said) in cases {
            let req = json!({ "tool": tool, "args": args, "workdir": wd });
            let built = run_builder(&node, &script, &req, wd, &CancellationToken::new())
                .await
                .unwrap();
            let (out, _) = write(tool, built, wd, &c).await;
            assert_eq!(out.content, said);
            let path = args["path"].as_str().unwrap();
            assert!(
                std::fs::metadata(wd.join(path)).unwrap().len() > 100,
                "{path}"
            );
        }
        let req = json!({ "tool": "fs_write_document", "args": { "path": "r.md", "content": "x" }, "workdir": wd });
        let built = run_builder(&node, &script, &req, wd, &CancellationToken::new())
            .await
            .unwrap();
        let (out, _) = write("fs_write_document", built, wd, &c).await;
        assert!(out.is_error);
        assert!(
            out.content.contains("For .md or .txt use fs_write_text."),
            "{}",
            out.content
        );
    }

    #[tokio::test]
    async fn a_builder_that_dies_says_so() {
        let Some(node) = node() else { return };
        let tmp = tempfile::tempdir().unwrap();
        let script = tmp.path().join("dies.mjs");
        std::fs::write(&script, "console.error('boom'); process.exit(1);").unwrap();
        let err = run_builder(
            &node,
            &script,
            &json!({}),
            tmp.path(),
            &CancellationToken::new(),
        )
        .await
        .unwrap_err();
        assert!(
            err.contains("stopped without an answer") && err.contains("boom"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn only_the_two_calls_are_answered() {
        let tmp = tempfile::tempdir().unwrap();
        let err = answer("fs_write_text", &json!({}), tmp.path())
            .await
            .unwrap_err();
        assert_eq!(err, "fs_write_text isn't available without the window.");
    }

    #[test]
    fn a_gif_becomes_a_png() {
        let mut gif = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(3, 2)
            .write_to(&mut gif, image::ImageFormat::Gif)
            .unwrap();
        let png = gif_to_png(gif.get_ref()).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        assert!(gif_to_png(b"not a gif").is_err());
    }

    #[test]
    fn previews_are_said_as_the_window_says_them() {
        let one = pdf_preview_text(1, 1, "r.pdf", true);
        assert!(one.starts_with("\nThe sheets show its page as printed, numbered."));
        assert!(one.contains("write the whole document again to \"r.pdf\""));
        let some = pdf_preview_text(8, 12, "r.pdf", false);
        assert!(some.contains("pages 1–8 of 12"));
        assert!(some.contains("rewritten as many times as it can be this turn"));
        let deck = deck_preview_text(9, 9, "d.pptx", true);
        assert!(deck.contains("all 9 slides as LibreOffice draws them"));
        assert!(deck.contains("write the whole deck again to \"d.pptx\""));
    }

    #[test]
    fn pages_are_said_as_the_window_says_them() {
        assert_eq!(pages_note(None), "");
        assert_eq!(pages_note(Some(1)), " (1 page)");
        assert_eq!(pages_note(Some(3)), " (3 pages)");
    }

    fn ctx(dir: &Path) -> ToolExecContext {
        use haruspex_core::tools::{
            HeadlessInteractionDelegate, NoopScreenCaptureService, ToolModeProfile,
        };
        ToolExecContext {
            descriptor: None,
            user_images: Vec::new(),
            user_audio: Vec::new(),
            skills: None,
            session_id: "s".into(),
            turn_id: "t".into(),
            profile: ToolModeProfile::Chat,
            pty_session: None,
            deep_research: false,
            read_only: false,
            workdir: Some(dir.to_path_buf()),
            db: None,
            user_db: None,
            user_paths: None,
            bus: haruspex_core::events::EventBus::default(),
            redactor: haruspex_core::secrets::SecretRedactor::new(),
            screen: std::sync::Arc::new(NoopScreenCaptureService),
            interaction: std::sync::Arc::new(HeadlessInteractionDelegate),
            external: None,
            cancel: CancellationToken::new(),
        }
    }

    /// Someone in a browser who keeps both files, and counts the questions.
    #[derive(Default)]
    struct KeepsBoth(std::sync::atomic::AtomicUsize);

    #[async_trait::async_trait]
    impl haruspex_core::tools::InteractionDelegate for KeepsBoth {
        async fn ask_user(
            &self,
            _: haruspex_core::tools::UserQuestionRequest,
            _: CancellationToken,
        ) -> Result<String, String> {
            Err("not asked here".into())
        }

        async fn request_approval(
            &self,
            _: haruspex_core::tools::ApprovalRequest,
            _: CancellationToken,
        ) -> Result<haruspex_core::tools::ApprovalDecision, String> {
            Err("not asked here".into())
        }

        async fn resolve_file_conflict(
            &self,
            _: haruspex_core::tools::FileConflictRequest,
            _: CancellationToken,
        ) -> Result<haruspex_core::tools::FileConflictDecision, String> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(haruspex_core::tools::FileConflictDecision::KeepBoth)
        }
    }

    #[tokio::test]
    async fn a_chat_with_someone_there_is_asked_before_a_document_is_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let person = std::sync::Arc::new(KeepsBoth::default());
        let mut c = ctx(tmp.path());
        c.turn_id = "keeps-both".into();
        c.interaction = person.clone();
        std::fs::write(tmp.path().join("r.pdf"), b"old").unwrap();
        let built: Built = serde_json::from_value(json!({
            "path": "r.pdf",
            "ext": "pdf",
            "bytes": base64::engine::general_purpose::STANDARD.encode(b"%PDF-1.7\n"),
        }))
        .unwrap();
        let (out, written) = write("fs_write_document", built, tmp.path(), &c).await;
        assert!(out
            .content
            .starts_with("Wrote: r-2.pdf\nr.pdf already existed"));
        assert_eq!(written.unwrap().path, "r-2.pdf");
        assert_eq!(std::fs::read(tmp.path().join("r.pdf")).unwrap(), b"old");
        assert_eq!(person.0.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn built_files_are_written_by_the_windows_writers() {
        let tmp = tempfile::tempdir().unwrap();
        let c = ctx(tmp.path());
        std::fs::write(tmp.path().join("r.pdf"), b"old").unwrap();
        let pdf = base64::engine::general_purpose::STANDARD.encode(b"%PDF-1.7\n");
        let built: Built = serde_json::from_value(json!({
            "path": "r.pdf", "ext": "pdf", "bytes": pdf, "pages": 2, "notes": ["A note."]
        }))
        .unwrap();
        let (out, written) = write("fs_write_document", built, tmp.path(), &c).await;
        assert!(!out.is_error, "{}", out.content);
        let written = written.unwrap();
        assert_eq!(
            (written.path.as_str(), written.ext.as_str()),
            ("r.pdf", "pdf")
        );
        assert_eq!(written.pdf.as_deref(), Some(&b"%PDF-1.7\n"[..]));
        assert_eq!(out.content, "Wrote: r.pdf (2 pages)\nA note.");
        assert_eq!(
            std::fs::read(tmp.path().join("r.pdf")).unwrap(),
            b"%PDF-1.7\n"
        );

        let sheets: Built = serde_json::from_value(json!({
            "path": "s.xlsx", "ext": "xlsx", "sheets": [{ "name": "A", "rows": [["n"], ["1"]] }], "notes": []
        }))
        .unwrap();
        let (out, _) = write("fs_write_spreadsheet", sheets, tmp.path(), &c).await;
        assert_eq!(out.content, "Wrote: s.xlsx");
        assert!(tmp.path().join("s.xlsx").is_file());

        let not_pdf: Built = serde_json::from_value(json!({
            "path": "x.pdf", "ext": "pdf", "bytes": base64::engine::general_purpose::STANDARD.encode(b"hello"), "notes": []
        }))
        .unwrap();
        let (out, none) = write("fs_write_document", not_pdf, tmp.path(), &c).await;
        assert!(out.is_error && none.is_none());
        assert_eq!(
            out.content,
            json!({ "error": "fs_write_document failed: The document is not a PDF." }).to_string()
        );

        let refused: Built =
            serde_json::from_value(json!({ "error": "Sheet 1 has no rows." })).unwrap();
        let (out, _) = write("fs_write_spreadsheet", refused, tmp.path(), &c).await;
        assert_eq!(
            out.content,
            json!({ "error": "Sheet 1 has no rows." }).to_string()
        );
    }
}
