//! `todo_write`: a Code agent's list of the steps of its work, while the
//! session's To-do list helper is on.
//!
//! The tool keeps nothing. The list is the arguments of the newest call in the
//! session's thread, so saving, Rewind and forks need nothing of their own, and
//! whoever wants the list reads it from there: the window
//! (`src/lib/code/todos.ts`, which holds to the same rules as [`parse`]), and
//! the context fit, which keeps an open one when it drops old messages
//! (`agent::context_budget`).

use async_trait::async_trait;
use serde_json::{json, Map, Value};

use crate::tools::registry::{NativeTool, ToolExecContext, ToolMeta, CODE_HELPER_FAMILY};
use crate::tools::{ToolDefinition, ToolOutput};

pub const TODO_WRITE: &str = "todo_write";

/// The most items a list may have.
const MAX_ITEMS: usize = 50;

/// Its line in the Code prompt.
pub const TODO_WRITE_PROMPT: &str = "- todo_write — keep a list of the steps of your work, which the user watches. Use it for work of three or more steps; skip it for a question or a small change. Write the list as soon as you know the steps. Keep one item in_progress. When a step is done, mark it completed and the next one in_progress, in the same response as your next tool call rather than in a response of its own. Each call replaces the list, so send every item. Mark an item completed only when it is. Bring the list up to date before you give your final answer.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TodoStatus {
    Pending,
    InProgress,
    Completed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TodoItem {
    pub content: String,
    pub status: TodoStatus,
}

/// A status as the schema has it, or as models that learned another tool's
/// words write it.
fn status_of(word: &str) -> Option<TodoStatus> {
    match word.trim().to_lowercase().replace(['-', ' '], "_").as_str() {
        "pending" | "todo" => Some(TodoStatus::Pending),
        "in_progress" | "running" => Some(TodoStatus::InProgress),
        "completed" | "done" => Some(TodoStatus::Completed),
        _ => None,
    }
}

/// The list a call's arguments give, or what is wrong with them. A model may
/// send the list as a JSON string, and an item as its bare text.
pub fn parse(args: &Map<String, Value>) -> Result<Vec<TodoItem>, String> {
    let decoded: Value;
    let todos = match args.get("todos") {
        Some(Value::String(text)) => {
            decoded = serde_json::from_str(text).unwrap_or(Value::Null);
            &decoded
        }
        Some(todos) => todos,
        None => &Value::Null,
    };
    let Some(todos) = todos.as_array() else {
        return Err(
            "'todos' must be the whole list: [{\"content\": \"…\", \"status\": \"pending\"}, …]"
                .into(),
        );
    };
    if todos.len() > MAX_ITEMS {
        return Err(format!(
            "The list has {} items; the most is {MAX_ITEMS}. Join small steps.",
            todos.len()
        ));
    }
    todos
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let n = i + 1;
            let content = item
                .as_str()
                .or_else(|| item.get("content").and_then(Value::as_str))
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .ok_or_else(|| format!("Item {n} has no 'content'."))?;
            let status = match item.get("status") {
                None | Some(Value::Null) => TodoStatus::Pending,
                Some(word) => word.as_str().and_then(status_of).ok_or_else(|| {
                    format!(
                        "Item {n}'s status is {word}; use pending, in_progress or completed, and leave out an item you dropped."
                    )
                })?,
            };
            Ok(TodoItem {
                content: content.to_string(),
                status,
            })
        })
        .collect()
}

/// Whether a call's arguments, as the model wrote them, are a list: one with
/// work left (`Some(true)`), one without (`Some(false)`), or none that
/// [`parse`] takes (`None`).
pub fn is_open(arguments: &str) -> Option<bool> {
    let args: Map<String, Value> = serde_json::from_str(arguments).ok()?;
    let todos = parse(&args).ok()?;
    Some(todos.iter().any(|t| t.status != TodoStatus::Completed))
}

/// How far along the list is, for the call's step: "2 of 5 done".
pub fn progress(args: &Map<String, Value>) -> Option<String> {
    let todos = parse(args).ok()?;
    if todos.is_empty() {
        return Some("cleared".into());
    }
    let done = todos
        .iter()
        .filter(|t| t.status == TodoStatus::Completed)
        .count();
    Some(format!("{done} of {} done", todos.len()))
}

pub struct TodoWriteTool;

#[async_trait]
impl NativeTool for TodoWriteTool {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition::function(
            TODO_WRITE,
            "Write the to-do list of this session's work, which the user watches. Replaces the whole list, so send every item.",
            json!({
                "type": "object",
                "properties": {
                    "todos": {
                        "type": "array",
                        "description": "Every step, in order.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "content": {
                                    "type": "string",
                                    "description": "The step, in a few words."
                                },
                                "status": {
                                    "type": "string",
                                    "enum": ["pending", "in_progress", "completed"]
                                }
                            },
                            "required": ["content", "status"]
                        }
                    }
                },
                "required": ["todos"]
            }),
        )
    }

    fn meta(&self) -> ToolMeta {
        ToolMeta {
            name: TODO_WRITE.into(),
            family: CODE_HELPER_FAMILY.into(),
            deferred_on_lean: false,
            covering_skill: None,
            // It touches nothing, so reads it is sent with still run together.
            parallel_safe: true,
        }
    }

    async fn execute(&self, args: Value, _ctx: &ToolExecContext) -> ToolOutput {
        let args = args.as_object().cloned().unwrap_or_default();
        match parse(&args) {
            Err(e) => ToolOutput::err(format!("Error: {e} The list was not changed.")),
            Ok(_) => ToolOutput::ok(format!(
                "To-do list: {}.",
                progress(&args).unwrap_or_default()
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(todos: Value) -> Map<String, Value> {
        json!({ "todos": todos }).as_object().unwrap().clone()
    }

    /// The window's `parseTodos` is held to the same table
    /// (`src/lib/code/todos.test.ts`).
    #[test]
    fn a_list_is_read_as_models_write_it() {
        use TodoStatus::*;
        let table = [
            (json!([]), Some(vec![])),
            (
                json!([{ "content": " Read ", "status": "completed" }, { "content": "Write", "status": "in_progress" }]),
                Some(vec![("Read", Completed), ("Write", InProgress)]),
            ),
            // Another tool's words, no status, and bare text.
            (
                json!([{ "content": "a", "status": "Done" }, { "content": "b", "status": "in-progress" }, { "content": "c" }, "d"]),
                Some(vec![
                    ("a", Completed),
                    ("b", InProgress),
                    ("c", Pending),
                    ("d", Pending),
                ]),
            ),
            // The list as a string.
            (
                json!(r#"[{"content":"a","status":"pending"}]"#),
                Some(vec![("a", Pending)]),
            ),
            (json!("a, b"), None),
            (json!(null), None),
            (json!({ "content": "a" }), None),
            (json!([{ "status": "pending" }]), None),
            (json!([{ "content": "  ", "status": "pending" }]), None),
            (json!([{ "content": "a", "status": "cancelled" }]), None),
            (json!([{ "content": "a", "status": 1 }]), None),
        ];
        for (todos, want) in table {
            let got = parse(&args(todos.clone())).ok().map(|list| {
                list.into_iter()
                    .map(|t| (t.content, t.status))
                    .collect::<Vec<_>>()
            });
            let want = want.map(|list| {
                list.into_iter()
                    .map(|(c, s)| (c.to_string(), s))
                    .collect::<Vec<_>>()
            });
            assert_eq!(got, want, "{todos}");
        }
        let many = |n: usize| args(json!(vec!["step"; n]));
        assert!(parse(&many(MAX_ITEMS)).is_ok());
        assert!(parse(&many(MAX_ITEMS + 1)).is_err());
        assert!(parse(&Map::new()).is_err());
    }

    #[test]
    fn a_list_is_open_until_every_item_is_done() {
        let open = |todos: Value| is_open(&json!({ "todos": todos }).to_string());
        assert_eq!(
            open(json!([{ "content": "a", "status": "completed" }, "b"])),
            Some(true)
        );
        assert_eq!(
            open(json!([{ "content": "a", "status": "completed" }])),
            Some(false)
        );
        assert_eq!(open(json!([])), Some(false));
        assert_eq!(open(json!(3)), None);
        assert_eq!(is_open("{\"todos\": ["), None);
    }

    #[test]
    fn a_step_says_how_far_along_the_list_is() {
        let list = json!([{ "content": "a", "status": "completed" }, "b", "c"]);
        assert_eq!(progress(&args(list)).as_deref(), Some("1 of 3 done"));
        assert_eq!(progress(&args(json!([]))).as_deref(), Some("cleared"));
        assert_eq!(progress(&Map::new()), None);
    }
}
