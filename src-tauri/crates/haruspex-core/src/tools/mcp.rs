//! Running an MCP server's tool in a core turn, as the window runs one
//! (`src/lib/agent/tools/mcp.ts`): ask only when the user would be asked
//! there, name the server, hand pictures to the model and the step rather
//! than as text, save a named Playwright screenshot, put the server's own
//! questions to the user, and keep the result to a size the context can take.
//!
//! The host (the app) keeps the connections and answers through
//! [`McpToolBridge`]; nothing here knows about `rmcp` or Tauri.

use std::path::Path;

use async_trait::async_trait;
use base64::Engine;
use serde_json::{json, Map, Value};

use crate::settings::{get_section_value, SettingsSection};
use crate::tools::delegates::{ApprovalDecision, ApprovalRequest, ModelImage, ToolOutput};
use crate::tools::deploy::{DeployCaller, DeployHost, DeployRule};
use crate::tools::native::interaction::closed_by_user;
use crate::tools::registry::{ToolDefinition, ToolExecContext};

/// Prefix of every tool a connected MCP server contributes (`mcp__<server>__<tool>`).
pub const MCP_TOOL_PREFIX: &str = "mcp__";

/// Question rounds a call may take before the server is called broken
/// (`MAX_MRTR_ROUNDS` in the window).
const MAX_INPUT_ROUNDS: usize = 10;

/// The most of a result the model is sent, as the window caps it:
/// `OVERSIZED_MESSAGE_MAX_TOKENS` at 3.5 bytes a token.
const RESULT_MAX_BYTES: usize = 56_000;

/// Pictures one call may hand the model (`MAX_PENDING_IMAGES`).
const MAX_IMAGES: usize = 6;

const NAVIGATE_TOOL: &str = "browser_navigate";
const SCREENSHOT_TOOL: &str = "browser_take_screenshot";

/// What the server's catalog entry says of a tool, over what the user allowed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum McpToolPolicy {
    /// Nothing: it asks as any tool does.
    #[default]
    Usual,
    /// Asked about every time, unless the server's own rule lets it run, and
    /// never run with nobody to ask (`alwaysAskTools`).
    AlwaysAsk,
    /// Runs without a question on the app the project deploys to, and is
    /// asked about every time elsewhere (`projectTools`).
    Project,
}

/// One tool of a connected server, as core needs it to run the tool.
#[derive(Clone, Debug, PartialEq)]
pub struct McpToolInfo {
    pub server_id: String,
    /// The server's name in Settings → MCP servers.
    pub server_label: String,
    /// The tool's own name, without the prefix.
    pub tool_name: String,
    pub title: Option<String>,
    pub description: Option<String>,
    /// The server marks it `readOnlyHint`. Nothing else skips the prompt: a
    /// server that says nothing about a tool has not said it is safe.
    pub read_only: bool,
    pub input_schema: Value,
    pub policy: McpToolPolicy,
}

/// A question a server asks partway through a call.
#[derive(Clone, Debug, PartialEq)]
pub struct McpInputRequest {
    /// Echoed back as the answer's key.
    pub key: String,
    pub payload: Value,
    /// The fields of its form in the server's order: `payload` sorts them.
    pub field_order: Vec<String>,
}

/// How one `tools/call` round trip ended.
#[derive(Clone, Debug, PartialEq)]
pub enum McpRound {
    Complete {
        content: Value,
        structured: Option<Value>,
        /// The server's own `isError`: the tool ran and failed on its terms.
        is_error: bool,
    },
    /// The server needs answers before it can finish; call again with them
    /// and this state.
    InputRequired {
        requests: Vec<McpInputRequest>,
        request_state: Option<String>,
    },
}

/// Host-supplied bridge to the MCP servers the app keeps connected, so core
/// turns can use their tools without coupling `haruspex-core` to `rmcp`.
#[async_trait]
pub trait McpToolBridge: Send + Sync {
    /// Every connected server's tools, as the model is offered them.
    fn list_tools_sync(&self) -> Vec<ToolDefinition>;
    /// The tool behind `prefixed_name`, while its server is connected.
    fn tool_info(&self, prefixed_name: &str) -> Option<McpToolInfo>;
    /// The catalog entry's tested `defaultTools` for `server_id`: the tools
    /// that are on until the user decides (`mcp::access`). None for a server
    /// added by hand.
    fn default_tools(&self, _server_id: &str) -> Vec<String> {
        Vec::new()
    }
    /// Whether core runs `prefixed_name` itself, also in a turn whose window
    /// hosts its MCP tools: its server has rules ([`McpToolPolicy`]), which
    /// are kept here only.
    fn runs_in_core(&self, _prefixed_name: &str) -> bool {
        false
    }
    /// Whether `server_id` is connected: its tools are known only while it is.
    fn server_connected(&self, server_id: &str) -> bool {
        let prefix = format!("mcp__{server_id}__");
        self.list_tools_sync()
            .iter()
            .any(|t| t.function.name.starts_with(&prefix))
    }

    /// One round trip of a call. `can_ask`: somebody is there to answer a
    /// question, which the server is told.
    async fn call_round(
        &self,
        server_id: &str,
        tool_name: &str,
        args: Value,
        input_responses: Option<Map<String, Value>>,
        request_state: Option<String>,
        can_ask: bool,
    ) -> Result<McpRound, String>;
    /// The folder a local server runs in, where it saves a file given a
    /// relative name. `None` for a remote server.
    async fn server_folder(&self, _server_id: &str) -> Option<std::path::PathBuf> {
        None
    }
}

/// A tool's description as the model is offered it: the server's name on
/// the end of every one, since the tool's own name carries only its id.
pub fn offered_description(description: Option<&str>, tool_name: &str, label: &str) -> String {
    format!("{} (via {label})", description.unwrap_or(tool_name))
}

/// The tools of a server the user has told never to ask about, by
/// `(server id, tool name)`: `integrations.mcp.alwaysAllow`, which the
/// window writes when the user picks Always allow.
fn always_allowed(ctx: &ToolExecContext, info: &McpToolInfo) -> bool {
    let Some(db) = ctx.db.as_deref() else {
        return false;
    };
    let section = get_section_value(db, SettingsSection::Integrations)
        .ok()
        .flatten();
    section
        .as_ref()
        .and_then(|v| v.pointer("/integrations/mcp/alwaysAllow"))
        .and_then(Value::as_array)
        .is_some_and(|pairs| {
            pairs.iter().any(|p| {
                p.get("serverId").and_then(Value::as_str) == Some(&info.server_id)
                    && p.get("toolName").and_then(Value::as_str) == Some(&info.tool_name)
            })
        })
}

fn schema_has(info: &McpToolInfo, property: &str) -> bool {
    info.input_schema
        .pointer(&format!("/properties/{property}"))
        .is_some()
}

/// `localhost` or a name under it, in any case, or a loopback address (an
/// IPv6 one with or without its URL brackets, in any spelling). The same test
/// as services' `net_util::is_loopback_host`, which core cannot reach
/// (`isLoopbackHost` in the window).
fn is_loopback_host(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") || host.to_lowercase().ends_with(".localhost") {
        return true;
    }
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback())
}

/// Playwright opening an http(s) page on this computer, which runs without
/// asking: a Code session testing what it builds does it every few steps, and
/// a prompt that often is clicked without reading (`_playwrightNavigate.ts`).
pub fn is_local_navigation(info: &McpToolInfo, args: &Value) -> bool {
    if info.tool_name != NAVIGATE_TOOL || !schema_has(info, "url") {
        return false;
    }
    let Some(url) = args
        .get("url")
        .and_then(Value::as_str)
        .and_then(|u| url::Url::parse(u).ok())
    else {
        return false;
    };
    matches!(url.scheme(), "http" | "https") && url.host_str().is_some_and(is_loopback_host)
}

/// The refusal for Playwright opening a `file:` address, which its browser
/// blocks with a message that leaves the model no next step.
pub fn file_navigation_refusal(info: &McpToolInfo, args: &Value) -> Option<String> {
    let url = args.get("url").and_then(Value::as_str)?;
    if info.tool_name != NAVIGATE_TOOL || !url.trim_start().to_lowercase().starts_with("file:") {
        return None;
    }
    Some(
        "browser_navigate cannot open file: addresses; the browser blocks them. To look at a \
         page from the project, open it with show_preview and navigate to the http://localhost \
         address it returns. Behaviour that differs only when a page is opened from disk can't \
         be checked in this browser."
            .into(),
    )
}

/// A named Playwright screenshot: the call to send without the name (given
/// one, Playwright writes the file into its own folder and leaves the picture
/// out of the result), and the name to save it at (`_playwrightShot.ts`).
pub fn screenshot_name(info: &McpToolInfo, args: &Value) -> Option<(Value, String)> {
    if info.tool_name != SCREENSHOT_TOOL || !schema_has(info, "filename") {
        return None;
    }
    let filename = args.get("filename")?.as_str()?.trim().to_string();
    if filename.is_empty() {
        return None;
    }
    let mut rest = args.clone();
    rest.as_object_mut()?.remove("filename");
    Some((rest, filename))
}

/// The file a call writes into the turn's folder, for the turn's write guard:
/// a named Playwright screenshot. `None` for any other call.
pub fn screenshot_target(prefixed_name: &str, args: &Value) -> Option<String> {
    let tool = prefixed_name
        .strip_prefix(MCP_TOOL_PREFIX)?
        .split_once("__")?
        .1;
    let filename = args.get("filename")?.as_str()?.trim();
    (tool == SCREENSHOT_TOOL && !filename.is_empty()).then(|| filename.to_string())
}

/// The call to send for a Playwright tool that saves a file by name, with
/// the name pointed into the server's own folder (`saved.rs`), and the save
/// to finish afterwards. `None` when the call saves nothing, or the server has
/// no folder here.
async fn stage_save(
    bridge: &dyn McpToolBridge,
    info: &McpToolInfo,
    args: &Value,
) -> Option<(Value, saved::Staged)> {
    let filename = saved::saved_file_name(info, args)?;
    let folder = bridge.server_folder(&info.server_id).await?;
    let staged = saved::stage(&folder, &filename).ok()?;
    let mut sent = args.clone();
    sent.as_object_mut()?
        .insert("filename".into(), Value::String(staged.clone()));
    Some((
        sent,
        saved::Staged {
            folder,
            staged,
            filename,
        },
    ))
}

/// Move a staged save to the name the model asked for in the turn's
/// folder; the line to add to the result.
fn finish_save(save: &saved::Staged, ctx: &ToolExecContext) -> String {
    let filename = &save.filename;
    let bytes = saved::staged_path(&save.folder, &save.staged)
        .and_then(|p| std::fs::read(p).map_err(|_| "the server saved no file.".to_string()));
    match bytes {
        Ok(bytes) => save_into_workdir(filename, &bytes, ctx),
        Err(why) => format!("Not saved as {filename}: {why}"),
    }
}

/// The result text with each file Playwright named itself in its own folder
/// copied into the turn's folder and linked there (`saved::bring_outputs`).
async fn bring_outputs(
    bridge: &dyn McpToolBridge,
    info: &McpToolInfo,
    text: &str,
    ctx: &ToolExecContext,
) -> String {
    if ctx.read_only || !text.contains(saved::SERVER_OUTPUT_DIR) {
        return text.to_string();
    }
    let (Some(workdir), Some(folder)) = (
        ctx.workdir.as_deref(),
        bridge.server_folder(&info.server_id).await,
    ) else {
        return text.to_string();
    };
    saved::bring_outputs(text, &folder, workdir)
}

/// An `image` block's picture as a data URL, or `None` for anything else.
fn image_data_url(block: &Value) -> Option<String> {
    if block.get("type")?.as_str()? != "image" {
        return None;
    }
    let data = block.get("data")?.as_str().filter(|d| !d.is_empty())?;
    let mime = block.get("mimeType")?.as_str()?;
    let valid = mime.strip_prefix("image/").is_some_and(|sub| {
        !sub.is_empty()
            && sub
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "._+-".contains(c))
    });
    valid.then(|| format!("data:{mime};base64,{data}"))
}

/// A finished call as the model reads it: text passed through, each picture
/// handed over (or named, past the limit), anything else named rather than
/// dumped, structured content on the end (`formatContent`).
fn render(
    tool_name: &str,
    content: &Value,
    structured: Option<&Value>,
    is_error: bool,
) -> ToolOutput {
    let mut parts = Vec::new();
    let mut out = ToolOutput::ok(String::new());
    for block in content.as_array().into_iter().flatten() {
        let kind = block.get("type").and_then(Value::as_str);
        if let (Some("text"), Some(text)) = (kind, block.get("text").and_then(Value::as_str)) {
            parts.push(text.to_string());
        } else if let Some(url) = image_data_url(block) {
            if out.model_images.len() >= MAX_IMAGES {
                parts.push("[image omitted: too many images from one call]".into());
                continue;
            }
            parts.push(crate::tools::IMAGE_ATTACHED_NOTE.into());
            if out.images.is_empty() {
                out.images.push(url.clone());
            }
            out.model_images.push(ModelImage {
                label: format!("{tool_name} image"),
                data_url: url,
            });
        } else if let Some(kind) = kind {
            parts.push(format!("[{kind} content omitted]"));
        }
    }
    if let Some(s) = structured.filter(|s| !s.is_null()) {
        parts.push(s.to_string());
    }
    let body = parts.join("\n").trim().to_string();
    out.is_error = is_error;
    out.content = match (body.is_empty(), is_error) {
        (true, true) => format!("Error: {tool_name} failed."),
        (true, false) => format!("{tool_name} returned nothing."),
        // The server's own error text is kept whole: every word may be why.
        (false, true) => format!("Error: {body}"),
        (false, false) => {
            crate::text_util::truncate_with_note(&body, RESULT_MAX_BYTES).unwrap_or(body)
        }
    };
    out
}

/// Save the first picture of `content` at `filename` in the turn's folder;
/// the line to add to the result.
fn save_screenshot(filename: &str, content: &Value, ctx: &ToolExecContext) -> String {
    let not_saved = |why: &str| format!("Not saved as {filename}: {why}");
    let Some(data) = content.as_array().into_iter().flatten().find_map(|b| {
        (b.get("type").and_then(Value::as_str) == Some("image"))
            .then(|| b.get("data").and_then(Value::as_str))
            .flatten()
    }) else {
        return not_saved("the result had no picture.");
    };
    match base64::engine::general_purpose::STANDARD.decode(data) {
        Ok(bytes) => save_into_workdir(filename, &bytes, ctx),
        Err(_) => not_saved("the picture could not be read."),
    }
}

/// Write `bytes` at `filename` in the turn's folder; the line to add to the
/// result.
fn save_into_workdir(filename: &str, bytes: &[u8], ctx: &ToolExecContext) -> String {
    let not_saved = |why: &str| format!("Not saved as {filename}: {why}");
    if ctx.read_only {
        return not_saved("this session is read-only.");
    }
    let Some(workdir) = ctx.workdir.as_deref() else {
        return not_saved("this conversation has no working folder.");
    };
    match write_into(workdir, filename, bytes) {
        Ok(()) => format!("Saved as {filename} in the working folder."),
        Err(e) => not_saved(&e),
    }
}

fn write_into(workdir: &Path, filename: &str, bytes: &[u8]) -> Result<(), String> {
    let path = crate::path_util::resolve_within(workdir, filename)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    crate::file_util::write_atomic(&path, bytes)
}

/// Put the server's questions to the user, one at a time: the answers, or
/// why the call can't go on. Closing one stops the turn, as its dialog says.
async fn answer_requests(
    requests: &[McpInputRequest],
    info: &McpToolInfo,
    ctx: &ToolExecContext,
) -> Result<Map<String, Value>, String> {
    if requests.is_empty() {
        return Err(format!(
            "{} asked for input without saying what it needed.",
            info.tool_name
        ));
    }
    let nobody = || {
        format!(
            "{} needs to ask a question, but nobody is available to answer it here. \
             Continue without this tool.",
            info.tool_name
        )
    };
    if !ctx.interaction.can_answer(&ctx.session_id) {
        return Err(nobody());
    }
    let mut replies = Map::new();
    for request in requests {
        let mut answers = Vec::new();
        let reply = loop {
            let step = elicit::next(request, &info.server_label, &answers)
                .map_err(|why| format!("{} {why}", info.tool_name))?;
            let mut question = match step {
                elicit::McpQuestionStep::Done { response } => break response,
                elicit::McpQuestionStep::Ask { question } => *question,
            };
            question.session_id = ctx.session_id.clone();
            match ctx.interaction.ask_user(question, ctx.cancel.clone()).await {
                Ok(answer) => answers.push(answer),
                Err(e) if closed_by_user(&e) => {
                    ctx.cancel.cancel();
                    return Err(format!("{}'s question was closed.", info.tool_name));
                }
                Err(_) => return Err(nobody()),
            }
        };
        replies.insert(request.key.clone(), reply);
    }
    Ok(replies)
}

/// Whether the user lets this call run: without asking when the window
/// wouldn't ask either.
///
/// The arguments to send, since a rule may settle what exactly is approved,
/// and whether the user was asked.
async fn approved(
    info: &McpToolInfo,
    args: Value,
    ctx: &ToolExecContext,
    deploy: Option<&dyn DeployHost>,
) -> Result<(Value, bool), String> {
    let (args, why, always_ask) = if info.policy == McpToolPolicy::Usual {
        if info.read_only || always_allowed(ctx, info) || is_local_navigation(info, &args) {
            return Ok((args, false));
        }
        (args, None, false)
    } else {
        // Before the server is asked anything for a question nobody hears.
        let nobody = !ctx.interaction.can_answer(&ctx.session_id);
        let refusal = || {
            Err(format!(
                "{} needs the user's yes each time, and nobody is here to give it. Say in your \
                 answer what is left for them to do.",
                info.tool_name
            ))
        };
        if nobody && info.policy == McpToolPolicy::AlwaysAsk {
            return refusal();
        }
        let rule = match deploy {
            Some(deploy) => deploy.rule(info, &args, &DeployCaller::of(ctx)).await?,
            None => DeployRule::Ask {
                why: None,
                args: args.clone(),
            },
        };
        match rule {
            DeployRule::Run => return Ok((args, false)),
            DeployRule::Ask { .. } if nobody => return refusal(),
            DeployRule::Ask { why, args } => (args, why, true),
        }
    };
    let decision =
        ctx.interaction
            .request_approval(
                ApprovalRequest {
                    session_id: ctx.session_id.clone(),
                    kind: "mcp".into(),
                    title: format!("{} · {}", info.tool_name, info.server_label),
                    detail: info.description.clone().unwrap_or_else(|| {
                        format!("Run {} on {}", info.tool_name, info.server_label)
                    }),
                    payload: json!({
                        "serverId": info.server_id,
                        "serverLabel": info.server_label,
                        "toolName": info.tool_name,
                        "args": args,
                        "alwaysAsk": always_ask,
                        "why": why,
                    }),
                },
                ctx.cancel.clone(),
            )
            .await;
    let declined = || {
        format!(
            "The user declined to run {} on {}. Do not retry it; continue without it or ask \
             them what to do instead.",
            info.tool_name, info.server_label
        )
    };
    match decision {
        Ok(ApprovalDecision::Approved | ApprovalDecision::ApprovedForChat) => Ok((args, true)),
        Ok(ApprovalDecision::Denied { .. }) => Err(declined()),
        Ok(ApprovalDecision::TimedOut) => Err(format!(
            "Nobody answered whether {} may run. Continue without it.",
            info.tool_name
        )),
        Err(e) => Err(e),
    }
}

/// The arguments to send, once the call is one this caller may make and the
/// user lets it run. Checked again after a question: the answer can take long
/// enough for a permission to be withdrawn.
async fn allowed(
    info: &McpToolInfo,
    args: Value,
    ctx: &ToolExecContext,
    deploy: Option<&dyn DeployHost>,
    caller: &DeployCaller,
) -> Result<Value, String> {
    if let Some(deploy) = deploy {
        deploy.check(info, &args, caller).await?;
    }
    let (args, asked) = approved(info, args, ctx, deploy).await?;
    if let (Some(deploy), true) = (deploy, asked) {
        deploy.check(info, &args, caller).await?;
    }
    Ok(args)
}

/// Run `prefixed_name` through `bridge`: approval, every question round, and
/// the result as the window renders it. Every failure is a result the model
/// can read and act on, never an error that ends the turn.
pub async fn execute(
    bridge: &dyn McpToolBridge,
    deploy: Option<&dyn DeployHost>,
    prefixed_name: &str,
    args: Value,
    ctx: &ToolExecContext,
) -> ToolOutput {
    let Some(info) = bridge.tool_info(prefixed_name) else {
        return ToolOutput::err(format!(
            "Error: {prefixed_name} is no longer available; its server has stopped."
        ));
    };
    if let Some(refusal) = file_navigation_refusal(&info, &args) {
        return ToolOutput::err(format!("Error: {refusal}"));
    }
    let caller = DeployCaller::of(ctx);
    let args = match allowed(&info, args, ctx, deploy, &caller).await {
        Ok(args) => args,
        Err(why) => return ToolOutput::err(format!("Error: {why}")),
    };
    let shot = screenshot_name(&info, &args);
    let save = stage_save(bridge, &info, &args).await;
    let sent = match (&shot, &save) {
        (Some((a, _)), _) | (None, Some((a, _))) => a.clone(),
        (None, None) => args.clone(),
    };
    let mut responses = None;
    let mut state = None;
    for _ in 0..MAX_INPUT_ROUNDS {
        let round = bridge
            .call_round(
                &info.server_id,
                &info.tool_name,
                sent.clone(),
                responses.take(),
                state.take(),
                ctx.interaction.can_answer(&ctx.session_id),
            )
            .await;
        match round {
            Err(e) => return ToolOutput::err(format!("Error: {} failed: {e}", info.tool_name)),
            Ok(McpRound::Complete {
                content,
                structured,
                is_error,
            }) => {
                if let (Some(deploy), false) = (deploy, is_error) {
                    deploy.finished(&info, &content, &caller);
                }
                let (content, structured) = match deploy {
                    Some(deploy) => deploy.answer(&info, (content, structured), &caller),
                    None => (content, structured),
                };
                let mut out = render(&info.tool_name, &content, structured.as_ref(), is_error);
                if let (Some((_, filename)), false) = (&shot, is_error) {
                    out.content
                        .push_str(&format!("\n{}", save_screenshot(filename, &content, ctx)));
                }
                if let Some((_, save)) = &save {
                    out.content = saved::relink(&out.content, &save.staged, &save.filename);
                    if !is_error {
                        out.content
                            .push_str(&format!("\n{}", finish_save(save, ctx)));
                    }
                }
                out.content = bring_outputs(bridge, &info, &out.content, ctx).await;
                return out;
            }
            Ok(McpRound::InputRequired {
                requests,
                request_state,
            }) => match answer_requests(&requests, &info, ctx).await {
                Ok(answers) => {
                    responses = Some(answers);
                    state = request_state;
                }
                Err(why) => return ToolOutput::err(format!("Error: {why}")),
            },
        }
    }
    ToolOutput::err(format!(
        "Error: {} asked for input {MAX_INPUT_ROUNDS} times without finishing. The server is \
         misbehaving; do not retry it.",
        info.tool_name
    ))
}

pub mod access;
pub mod elicit;
pub mod families;
pub mod saved;

#[cfg(test)]
mod tests;
