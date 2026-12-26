//! A question an MCP server asks partway through a call (an elicitation), as
//! questions for the user, and their answers as the reply the server reads.
//!
//! A server sends a message and a flat form: text, numbers, yes or no, and
//! choices. Each field is asked as an ordinary question, so whoever answers
//! the turn's questions can answer these: the window, a browser, another
//! computer, a spoken conversation. A form with several fields ends with the
//! answers read back, to send or to start again.
//!
//! [`next`] is told every answer so far and says what comes next. It keeps
//! nothing itself, so core's loop (`super::answer_requests`) and the window's
//! (`src/lib/agent/tools/mcp.ts`, through `mcp_question_next`) are the same
//! few lines around it.

use chrono::{Local, NaiveDate, NaiveDateTime, SecondsFormat, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use super::McpInputRequest;
use crate::tools::delegates::{QuestionOptionDetail, UserQuestionRequest};

/// Leaves out a field the server can do without.
pub const SKIP: &str = "Leave it blank";
/// Answers none of it: the server is told the user declined.
pub const DECLINE: &str = "Don't answer";
const YES: &str = "Yes";
const NO: &str = "No";
const SEND: &str = "Send it";
const AGAIN: &str = "Start again";

/// Answers one form may take, wrong ones included. A person never gets near
/// it; something answering by rote stops here.
const MAX_ANSWERS: usize = 200;

/// What to do next about a server's question.
#[derive(Clone, Debug, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum McpQuestionStep {
    /// Ask this, and add its answer to the others.
    Ask {
        /// As core sends any question to a window (`coreQuestionRequest`).
        #[ts(type = "Record<string, unknown>")]
        question: Box<UserQuestionRequest>,
    },
    /// The server's reply: `{ action, content? }`.
    Done {
        #[ts(type = "unknown")]
        response: Value,
    },
}

struct Choice {
    value: String,
    label: String,
}

enum Format {
    Email,
    Uri,
    Date,
    DateTime,
}

enum Kind {
    Text {
        min: u64,
        max: Option<u64>,
        format: Option<Format>,
    },
    Number {
        whole: bool,
        min: Option<f64>,
        max: Option<f64>,
    },
    YesNo,
    One(Vec<Choice>),
    Several {
        choices: Vec<Choice>,
        min: u64,
        max: Option<u64>,
    },
}

struct Field {
    name: String,
    title: String,
    description: Option<String>,
    kind: Kind,
    required: bool,
    /// The answers the server suggests, as the options that give them.
    suggested: Vec<String>,
}

fn text_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

/// "project_name" as "Project name", for a field the server gave no title.
fn readable(name: &str) -> String {
    let words = name.replace(['_', '-'], " ");
    let mut chars = words.trim().chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => name.to_string(),
    }
}

/// `enum` (with the older `enumNames`), or a list of `{ const, title }`.
fn choices_in(schema: &Value) -> Option<Vec<Choice>> {
    let strings = |key: &str| -> Option<Vec<String>> {
        let list = schema.get(key)?.as_array()?;
        Some(
            list.iter()
                .filter_map(|v| v.as_str().map(String::from))
                .collect(),
        )
    };
    let titled = schema
        .get("oneOf")
        .or_else(|| schema.get("anyOf"))
        .and_then(Value::as_array);
    let mut choices: Vec<Choice> = match titled {
        Some(list) => list
            .iter()
            .filter_map(|c| {
                let value = c.get("const")?.as_str()?.to_string();
                let label = text_of(c, "title").unwrap_or(&value).to_string();
                Some(Choice { value, label })
            })
            .collect(),
        None => {
            let values = strings("enum")?;
            let names = strings("enumNames").filter(|n| n.len() == values.len());
            let labels = names.unwrap_or_else(|| values.clone());
            values
                .into_iter()
                .zip(labels)
                .map(|(value, label)| Choice { value, label })
                .collect()
        }
    };
    // The answer is a label, so two choices can't share one.
    let labels: Vec<String> = choices.iter().map(|c| c.label.clone()).collect();
    for c in &mut choices {
        if labels.iter().filter(|l| **l == c.label).count() > 1 {
            c.label = format!("{} ({})", c.label, c.value);
        }
    }
    (!choices.is_empty()).then_some(choices)
}

fn kind_of(schema: &Value) -> Option<Kind> {
    let count = |key: &str| schema.get(key).and_then(Value::as_u64);
    let limit = |key: &str| schema.get(key).and_then(Value::as_f64);
    match schema.get("type")?.as_str()? {
        "string" => Some(match choices_in(schema) {
            Some(choices) => Kind::One(choices),
            None => Kind::Text {
                min: count("minLength").unwrap_or(0),
                max: count("maxLength"),
                format: match text_of(schema, "format") {
                    Some("email") => Some(Format::Email),
                    Some("uri") => Some(Format::Uri),
                    Some("date") => Some(Format::Date),
                    Some("date-time") => Some(Format::DateTime),
                    _ => None,
                },
            },
        }),
        kind @ ("number" | "integer") => Some(Kind::Number {
            whole: kind == "integer",
            min: limit("minimum"),
            max: limit("maximum"),
        }),
        "boolean" => Some(Kind::YesNo),
        "array" => Some(Kind::Several {
            choices: choices_in(schema.get("items")?)?,
            min: count("minItems").unwrap_or(0),
            max: count("maxItems"),
        }),
        _ => None,
    }
}

/// The options that a field's `default` picks, or its text.
fn suggested(kind: &Kind, default: Option<&Value>) -> Vec<String> {
    let Some(default) = default.filter(|d| !d.is_null()) else {
        return Vec::new();
    };
    let label_of = |choices: &[Choice], value: &Value| {
        choices
            .iter()
            .find(|c| Some(c.value.as_str()) == value.as_str())
            .map(|c| c.label.clone())
    };
    match kind {
        Kind::Text { .. } => default
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .into_iter()
            .collect(),
        Kind::Number { .. } => default
            .as_f64()
            .map(|n| n.to_string())
            .into_iter()
            .collect(),
        Kind::YesNo => default
            .as_bool()
            .map(|yes| if yes { YES } else { NO }.to_string())
            .into_iter()
            .collect(),
        Kind::One(choices) => label_of(choices, default).into_iter().collect(),
        Kind::Several { choices, .. } => default
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| label_of(choices, v))
            .collect(),
    }
}

/// The form's fields, in the server's order.
fn fields_of(request: &McpInputRequest) -> Result<Vec<Field>, String> {
    let params = request.payload.get("params").unwrap_or(&Value::Null);
    let schema = params.get("requestedSchema").unwrap_or(&Value::Null);
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return Ok(Vec::new());
    };
    let required: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut names: Vec<&String> = request
        .field_order
        .iter()
        .filter(|n| properties.contains_key(*n))
        .collect();
    let rest: Vec<&String> = properties.keys().filter(|k| !names.contains(k)).collect();
    names.extend(rest);
    names
        .into_iter()
        .map(|name| {
            let schema = &properties[name];
            let kind = kind_of(schema).ok_or_else(|| {
                format!("asked for \"{name}\" in a form Haruspex can't show. {GO_ON}")
            })?;
            Ok(Field {
                name: name.clone(),
                title: text_of(schema, "title").map_or_else(|| readable(name), String::from),
                description: text_of(schema, "description").map(String::from),
                suggested: suggested(&kind, schema.get("default")),
                kind,
                required: required.contains(&name.as_str()),
            })
        })
        .collect()
}

const GO_ON: &str = "Continue without this tool.";

/// "3 to 20 characters", "at least 2 choices"; a lower limit of `none` or
/// less is no limit.
fn between(min: u64, max: Option<u64>, none: u64, what: &str) -> Option<String> {
    let min = Some(min).filter(|m| *m > none);
    match (min, max) {
        (Some(a), Some(b)) if a == b => Some(format!("exactly {a} {what}")),
        (Some(a), Some(b)) => Some(format!("{a} to {b} {what}")),
        (Some(a), None) => Some(format!("at least {a} {what}")),
        (None, Some(b)) => Some(format!("at most {b} {what}")),
        (None, None) => None,
    }
}

impl Kind {
    /// What an answer has to be, when the options don't show it.
    fn rule(&self) -> Option<String> {
        match self {
            Self::Text { min, max, format } => {
                let format = format.as_ref().map(|f| match f {
                    Format::Email => "an email address",
                    Format::Uri => "a full web address",
                    Format::Date => "a date, like 2026-12-26",
                    Format::DateTime => "a date and time, like 2026-12-26 14:30",
                });
                let length = between(*min, *max, 1, "characters");
                match (format, length) {
                    (Some(f), Some(l)) => Some(format!("It has to be {f}, {l}.")),
                    (Some(f), None) => Some(format!("It has to be {f}.")),
                    (None, Some(l)) => Some(format!("It has to be {l}.")),
                    (None, None) => None,
                }
            }
            Self::Number { whole, min, max } => {
                let what = if *whole { "a whole number" } else { "a number" };
                Some(match (min, max) {
                    (Some(a), Some(b)) => format!("It has to be {what} from {a} to {b}."),
                    (Some(a), None) => format!("It has to be {what}, {a} or more."),
                    (None, Some(b)) => format!("It has to be {what}, {b} or less."),
                    (None, None) => format!("It has to be {what}."),
                })
            }
            Self::Several { min, max, .. } => {
                between(*min, *max, 0, "choices").map(|l| format!("Pick {l}."))
            }
            Self::YesNo | Self::One(_) => None,
        }
    }

    fn problem(&self) -> String {
        self.rule().unwrap_or_else(|| {
            match self {
                Self::Text { .. } => "It can't be empty.",
                _ => "Pick from the choices.",
            }
            .to_string()
        })
    }

    /// The value an answer gives, or `None` when it gives none that fits.
    fn read(&self, answer: &str) -> Option<Value> {
        match self {
            Self::Text { min, max, format } => {
                let length = answer.chars().count() as u64;
                if answer.is_empty() || length < *min || max.is_some_and(|m| length > m) {
                    return None;
                }
                match format {
                    None => Some(answer.to_string()),
                    Some(f) => f.read(answer),
                }
                .map(Value::String)
            }
            Self::Number { whole, min, max } => {
                let n: f64 = answer.parse().ok().filter(|n: &f64| n.is_finite())?;
                if min.is_some_and(|m| n < m) || max.is_some_and(|m| n > m) {
                    return None;
                }
                match answer.parse::<i64>() {
                    Ok(i) => Some(json!(i)),
                    Err(_) if *whole => None,
                    Err(_) => Some(json!(n)),
                }
            }
            Self::YesNo => yes_or_no(answer).map(Value::Bool),
            Self::One(choices) => {
                let lower = answer.to_lowercase();
                let exact = choices.iter().find(|c| c.label == answer);
                let close = || {
                    choices
                        .iter()
                        .find(|c| c.label.to_lowercase() == lower || c.value == answer)
                };
                exact.or_else(close).map(|c| json!(c.value))
            }
            Self::Several { choices, min, max } => {
                let picked = picked(answer, choices)?;
                let count = picked.len() as u64;
                (count >= *min && max.is_none_or(|m| count <= m)).then(|| json!(picked))
            }
        }
    }
}

impl Format {
    /// The answer as the format writes it. A time without a zone is this
    /// computer's.
    fn read(&self, answer: &str) -> Option<String> {
        let fits = match self {
            Self::Email => answer.split_once('@').is_some_and(|(user, host)| {
                !user.is_empty()
                    && !host.is_empty()
                    && !host.contains('@')
                    && !answer.contains(char::is_whitespace)
            }),
            Self::Uri => url::Url::parse(answer).is_ok(),
            Self::Date => NaiveDate::parse_from_str(answer, "%Y-%m-%d").is_ok(),
            Self::DateTime => {
                if chrono::DateTime::parse_from_rfc3339(answer).is_ok() {
                    return Some(answer.to_string());
                }
                let local = ["%Y-%m-%d %H:%M", "%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M"]
                    .iter()
                    .find_map(|f| NaiveDateTime::parse_from_str(answer, f).ok())?;
                let at = Local.from_local_datetime(&local).earliest()?;
                return Some(at.to_rfc3339_opts(SecondsFormat::Secs, true));
            }
        };
        fits.then(|| answer.to_string())
    }
}

fn yes_or_no(answer: &str) -> Option<bool> {
    match answer.to_lowercase().as_str() {
        "yes" | "yeah" | "yep" | "y" | "true" => Some(true),
        "no" | "nope" | "nah" | "n" | "false" => Some(false),
        _ => None,
    }
}

/// The values of the labels in `answer`, which are joined with ", "
/// (`coreAnswerText`). A label may hold a comma, so the longest that fits is
/// taken. `None` when anything else is in there: a note can't be sent.
fn picked(answer: &str, choices: &[Choice]) -> Option<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = answer;
    loop {
        let (choice, after) = choices
            .iter()
            .filter_map(|c| Some((c, rest.strip_prefix(c.label.as_str())?)))
            .filter(|(_, after)| after.is_empty() || after.starts_with(", "))
            .max_by_key(|(c, _)| c.label.len())?;
        if !out.contains(&choice.value) {
            out.push(choice.value.clone());
        }
        match after.strip_prefix(", ") {
            Some(more) => rest = more,
            None => return Some(out),
        }
    }
}

impl Field {
    /// Whether the user may leave it out, and what is sent then: nothing, or
    /// an empty list for one that has to be there and may be empty.
    fn blank(&self) -> Option<Option<Value>> {
        match &self.kind {
            _ if !self.required => Some(None),
            Kind::Several { min: 0, .. } => Some(Some(json!([]))),
            _ => None,
        }
    }

    fn options(&self) -> Vec<String> {
        let mut options = match &self.kind {
            Kind::Text { .. } | Kind::Number { .. } => self.suggested.clone(),
            Kind::YesNo => vec![YES.to_string(), NO.to_string()],
            Kind::One(choices) | Kind::Several { choices, .. } => {
                choices.iter().map(|c| c.label.clone()).collect()
            }
        };
        if self.blank().is_some() {
            options.push(SKIP.to_string());
        }
        options
    }
}

/// The server's message: its first line for the heading, and the rest.
fn message_of(request: &McpInputRequest, server: &str) -> (String, Option<String>) {
    let message = request
        .payload
        .pointer("/params/message")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|m| !m.is_empty());
    let Some(message) = message else {
        return (format!("{server} needs more information."), None);
    };
    match message.split_once('\n') {
        Some((first, rest)) => (first.trim().to_string(), Some(rest.trim().to_string())),
        None => (message.to_string(), None),
    }
}

/// Whether `message` has the words of `title` in it: "Rename it?" doesn't
/// have "Name".
fn names(message: &str, title: &str) -> bool {
    let words = |text: &str| -> String {
        let lower = text.to_lowercase();
        let words: Vec<&str> = lower
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| !w.is_empty())
            .collect();
        format!(" {} ", words.join(" "))
    };
    words(message).contains(&words(title))
}

/// `text` closed, so that more can follow it.
fn sentence(text: &str) -> String {
    let open = text
        .chars()
        .last()
        .is_some_and(|c| c.is_alphanumeric() || matches!(c, ')' | '"' | '\''));
    format!("{text}{}", if open { "." } else { "" })
}

/// `text` on one line of markdown that shows it as it is: as code when it
/// holds anything markdown would take for its own.
fn as_written(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if !line.contains(['\\', '`', '*', '_', '[', '<', '&', '~', '|', '$']) {
        return line;
    }
    let mut fence = "`".to_string();
    while line.contains(&fence) {
        fence.push('`');
    }
    let pad = if line.starts_with('`') || line.ends_with('`') {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{line}{pad}{fence}")
}

struct Asker<'a> {
    server: &'a str,
    message: String,
    /// What follows the message's first line.
    more: Option<String>,
}

impl Asker<'_> {
    fn ask(&self, question: UserQuestionRequest) -> McpQuestionStep {
        McpQuestionStep::Ask {
            question: Box::new(UserQuestionRequest {
                asked_by: Some(self.server.to_string()),
                ..question
            }),
        }
    }

    /// A message with no form: a plain yes or no.
    fn confirm(&self, problem: Option<&str>) -> McpQuestionStep {
        self.ask(UserQuestionRequest {
            question: match problem {
                Some(p) => format!("{p} {}", self.message),
                None => self.message.clone(),
            },
            options: vec![YES.into(), NO.into()],
            body: self.more.clone(),
            ..Default::default()
        })
    }

    fn field(
        &self,
        field: &Field,
        at: usize,
        alone: bool,
        problem: Option<&str>,
    ) -> McpQuestionStep {
        // "Which project?" needs no "Project:" after it.
        let says_it = alone && names(&self.message, &field.title);
        let question = match (problem, says_it) {
            (Some(p), true) => format!("{p} {}", self.message),
            (Some(p), false) => format!("{p} {}:", field.title),
            (None, true) => self.message.clone(),
            (None, false) if at == 0 => format!("{} {}:", sentence(&self.message), field.title),
            (None, false) => format!("{}:", field.title),
        };
        let more = self.more.clone().filter(|_| at == 0);
        let rule = field.kind.rule().filter(|_| problem.is_none());
        let body: Vec<String> = [more, field.description.clone(), rule]
            .into_iter()
            .flatten()
            .collect();
        self.ask(UserQuestionRequest {
            question,
            options: field.options(),
            multi_select: matches!(field.kind, Kind::Several { .. }),
            option_details: field
                .suggested
                .iter()
                .map(|label| QuestionOptionDetail {
                    label: label.clone(),
                    description: None,
                    recommended: true,
                })
                .collect(),
            body: (!body.is_empty()).then(|| body.join("\n\n")),
            decline: Some(DECLINE.into()),
            ..Default::default()
        })
    }

    /// Several answers, read back before they are sent.
    fn review(&self, given: &[(String, String)], problem: Option<&str>) -> McpQuestionStep {
        let question = format!("Send this to {}?", self.server);
        let lines: Vec<String> = given
            .iter()
            .map(|(title, answer)| format!("- **{}**: {}", as_written(title), as_written(answer)))
            .collect();
        self.ask(UserQuestionRequest {
            question: match problem {
                Some(p) => format!("{p} {question}"),
                None => question,
            },
            options: vec![SEND.into(), AGAIN.into()],
            body: Some(lines.join("\n")),
            decline: Some(DECLINE.into()),
            ..Default::default()
        })
    }
}

fn accepted(content: Map<String, Value>) -> McpQuestionStep {
    McpQuestionStep::Done {
        response: json!({ "action": "accept", "content": content }),
    }
}

fn declined() -> McpQuestionStep {
    McpQuestionStep::Done {
        response: json!({ "action": "decline" }),
    }
}

/// What the server wants that isn't an answer to a form: something for
/// another model or the user's folders, or a visit to a page of its own.
fn not_a_form(request: &McpInputRequest) -> Option<String> {
    let method = text_of(&request.payload, "method").unwrap_or("elicitation/create");
    if method != "elicitation/create" {
        return Some(format!(
            "asked for {method}, which Haruspex doesn't offer servers. {GO_ON}"
        ));
    }
    let params = request.payload.get("params").unwrap_or(&Value::Null);
    let url = text_of(params, "mode") == Some("url") || params.get("url").is_some();
    url.then(|| {
        format!("wants the user to open a web page, which Haruspex can't do for a server. {GO_ON}")
    })
}

/// What comes next about `request`, a question of `server`'s, given every
/// answer so far, each as `InteractionDelegate::ask_user` returns it. An error
/// says what the tool did that can't be answered: "asked for …".
pub fn next(
    request: &McpInputRequest,
    server: &str,
    answers: &[String],
) -> Result<McpQuestionStep, String> {
    if let Some(why) = not_a_form(request) {
        return Err(why);
    }
    if answers.len() >= MAX_ANSWERS {
        return Err(format!("got no answer it could use. {GO_ON}"));
    }
    let fields = fields_of(request)?;
    let (message, more) = message_of(request, server);
    let asker = Asker {
        server,
        message,
        more,
    };
    let mut answers = answers.iter().map(|a| a.trim());

    if fields.is_empty() {
        let mut problem = None;
        loop {
            let Some(answer) = answers.next() else {
                return Ok(asker.confirm(problem));
            };
            match yes_or_no(answer) {
                Some(true) => return Ok(accepted(Map::new())),
                Some(false) => return Ok(declined()),
                None => problem = Some("Pick from the choices."),
            }
        }
    }

    let alone = fields.len() == 1;
    'form: loop {
        let mut content = Map::new();
        let mut given = Vec::new();
        for (at, field) in fields.iter().enumerate() {
            let mut problem = None;
            loop {
                let Some(answer) = answers.next() else {
                    return Ok(asker.field(field, at, alone, problem.as_deref()));
                };
                if answer == DECLINE {
                    return Ok(declined());
                }
                let value = match field.blank().filter(|_| answer == SKIP) {
                    Some(blank) => blank,
                    None => match field.kind.read(answer) {
                        Some(value) => Some(value),
                        None => {
                            problem = Some(field.kind.problem());
                            continue;
                        }
                    },
                };
                let shown = if answer == SKIP { "blank" } else { answer };
                given.push((field.title.clone(), shown.to_string()));
                if let Some(value) = value {
                    content.insert(field.name.clone(), value);
                }
                break;
            }
        }
        // One answer was read by the user as they gave it.
        if alone {
            return Ok(accepted(content));
        }
        let mut problem = None;
        loop {
            match answers.next() {
                None => return Ok(asker.review(&given, problem)),
                Some(SEND) => return Ok(accepted(content)),
                Some(AGAIN) => continue 'form,
                Some(DECLINE) => return Ok(declined()),
                Some(_) => problem = Some("Pick from the choices."),
            }
        }
    }
}

#[cfg(test)]
mod tests;
