// OSC 133 marker parser + output ring for the Shell tab.
//
// The shell-integration scripts emit:
//   - ESC ] 133 ; A BEL         prompt start
//   - ESC ] 133 ; B BEL         prompt end (command-line start)
//   - ESC ] 133 ; C BEL         command output start
//   - ESC ] 133 ; D ; <code> BEL command end + exit code
//   - ESC ] 7 ; file://host/path BEL  cwd update
//
// We treat BEL (0x07) and ESC \ as String Terminator (ST).
//
// For each chunk of PTY output we (a) forward it to the frontend
// unchanged and (b) feed it to this parser. The parser keeps a bounded
// ring of recent output bytes (for retrieving command output later) and
// a ring of recently observed markers (their position within the output
// ring's absolute byte offset).

use std::collections::VecDeque;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;
use serde::Serialize;

pub const DEFAULT_OUTPUT_CAPACITY: usize = 1 << 20; // 1 MiB
pub const DEFAULT_MARKER_CAPACITY: usize = 256;
const MAX_OSC_PAYLOAD: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkerKind {
    PromptStart,  // A
    CommandStart, // B
    OutputStart,  // C
    OutputEnd,    // D
}

#[derive(Debug, Clone)]
pub struct Marker {
    pub kind: MarkerKind,
    /// Absolute offset of the ESC that started the OSC sequence.
    pub seq_start: u64,
    /// Absolute offset of the byte after ST.
    pub seq_end: u64,
    pub exit_code: Option<i32>,
    pub cwd: Option<String>,
    /// For `C` markers, the command line as bash/zsh reported it via
    /// the `cl=<base64>` attribute. Only set when the shell hook is
    /// new enough to emit it; otherwise capture falls back to slicing
    /// the bytes the terminal echoed between B and C.
    pub command_line: Option<String>,
}

#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CapturedRegion {
    pub command_line: String,
    pub output: String,
    pub exit_code: Option<i32>,
    pub cwd: Option<String>,
    /// True if either range fell off the end of the output ring.
    pub truncated: bool,
    /// True for an in-flight command: a `C` (output start) with no `D`
    /// (output end) yet — i.e. the command is still running. `exit_code`
    /// is None and `output` holds whatever has been emitted so far.
    pub pending: bool,
    /// Absolute stream offset of the first output byte in `output`.
    /// For a pending region resumed from a watermark this is the watermark,
    /// not the command's own start.
    #[ts(type = "number")]
    pub output_start: u64,
    /// Absolute stream offset just past the last output byte in `output`.
    /// The caller feeds this back as `pending_from` on the next capture to
    /// receive only what has arrived since — see `pending_command`.
    #[ts(type = "number")]
    pub output_end: u64,
}

enum ParserState {
    Normal,
    EscSeen { seq_start: u64 },
    OscPayload { seq_start: u64, buf: Vec<u8> },
    OscEsc { seq_start: u64, buf: Vec<u8> },
}

pub struct Integration {
    /// Ring of recent output bytes (everything that passed through the
    /// reader thread, OSC sequences included).
    output: VecDeque<u8>,
    output_capacity: usize,
    /// Absolute offset of the first byte currently in `output`.
    output_first_offset: u64,
    /// Total bytes ingested over the session's lifetime.
    total_offset: u64,
    /// Ring of markers, oldest first.
    markers: VecDeque<Marker>,
    marker_capacity: usize,
    /// Monotonic count of D (OutputEnd) markers seen over the session's whole
    /// lifetime — i.e. completed commands. Unlike `markers.len()` this never
    /// caps when the ring saturates, so callers can detect "a new command
    /// finished" by waiting for it to increase (used by the Run auto-submit).
    output_end_total: u64,
    /// Monotonic count of ALL markers seen over the session's whole lifetime.
    /// `markers.len()` caps at `marker_capacity`, so it stops moving in a long
    /// session; this doesn't. Callers waiting for "did the shell emit anything
    /// at all" — the nested-shell hook check in run_command — need a signal
    /// that still ticks once the ring is saturated.
    marker_total: u64,
    /// Most recent cwd announced via OSC 7.
    current_cwd: Option<String>,
    state: ParserState,
}

impl Integration {
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_OUTPUT_CAPACITY, DEFAULT_MARKER_CAPACITY)
    }

    pub fn with_capacity(output_capacity: usize, marker_capacity: usize) -> Self {
        Self {
            output: VecDeque::with_capacity(output_capacity),
            output_capacity,
            output_first_offset: 0,
            total_offset: 0,
            markers: VecDeque::with_capacity(marker_capacity),
            marker_capacity,
            output_end_total: 0,
            marker_total: 0,
            current_cwd: None,
            state: ParserState::Normal,
        }
    }

    pub fn current_cwd(&self) -> Option<&str> {
        self.current_cwd.as_deref()
    }

    pub fn ingest(&mut self, chunk: &[u8]) {
        for (i, &b) in chunk.iter().enumerate() {
            self.feed(b, self.total_offset + i as u64);
        }
        self.append_output(chunk);
        self.total_offset += chunk.len() as u64;
    }

    fn append_output(&mut self, chunk: &[u8]) {
        for &b in chunk {
            if self.output.len() == self.output_capacity {
                self.output.pop_front();
                self.output_first_offset += 1;
            }
            self.output.push_back(b);
        }
    }

    fn feed(&mut self, b: u8, abs_offset: u64) {
        match &mut self.state {
            ParserState::Normal => {
                if b == 0x1B {
                    self.state = ParserState::EscSeen {
                        seq_start: abs_offset,
                    };
                }
            }
            ParserState::EscSeen { seq_start } => {
                let seq_start = *seq_start;
                if b == b']' {
                    self.state = ParserState::OscPayload {
                        seq_start,
                        buf: Vec::with_capacity(32),
                    };
                } else {
                    self.state = ParserState::Normal;
                }
            }
            ParserState::OscPayload { seq_start, buf } => {
                let seq_start_v = *seq_start;
                if b == 0x07 {
                    let payload = std::mem::take(buf);
                    self.handle_osc(&payload, seq_start_v, abs_offset + 1);
                    self.state = ParserState::Normal;
                } else if b == 0x1B {
                    let payload = std::mem::take(buf);
                    self.state = ParserState::OscEsc {
                        seq_start: seq_start_v,
                        buf: payload,
                    };
                } else if buf.len() < MAX_OSC_PAYLOAD {
                    buf.push(b);
                } else {
                    // Overflow — abandon this sequence.
                    self.state = ParserState::Normal;
                }
            }
            ParserState::OscEsc { seq_start, buf } => {
                let seq_start_v = *seq_start;
                if b == b'\\' {
                    let payload = std::mem::take(buf);
                    self.handle_osc(&payload, seq_start_v, abs_offset + 1);
                    self.state = ParserState::Normal;
                } else {
                    // The ESC inside the OSC payload wasn't a real ST.
                    // Treat as abandoned to keep the parser simple.
                    self.state = ParserState::Normal;
                }
            }
        }
    }

    fn handle_osc(&mut self, payload: &[u8], seq_start: u64, seq_end: u64) {
        let Ok(s) = std::str::from_utf8(payload) else {
            return;
        };
        let mut iter = s.splitn(2, ';');
        let code = iter.next().unwrap_or("");
        let rest = iter.next().unwrap_or("");
        match code {
            "133" => self.handle_133(rest, seq_start, seq_end),
            "7" => self.handle_7(rest),
            _ => {}
        }
    }

    fn handle_133(&mut self, rest: &str, seq_start: u64, seq_end: u64) {
        let mut parts = rest.splitn(2, ';');
        let kind_str = parts.next().unwrap_or("");
        let data = parts.next().unwrap_or("");
        let kind = match kind_str {
            "A" => MarkerKind::PromptStart,
            "B" => MarkerKind::CommandStart,
            "C" => MarkerKind::OutputStart,
            "D" => MarkerKind::OutputEnd,
            _ => return,
        };
        let exit_code = if matches!(kind, MarkerKind::OutputEnd) {
            // D payload is just the exit code (no `;` further).
            data.parse::<i32>().ok()
        } else {
            None
        };
        let command_line = if matches!(kind, MarkerKind::OutputStart) {
            decode_cl_attribute(data)
        } else {
            None
        };
        self.push_marker(Marker {
            kind,
            seq_start,
            seq_end,
            exit_code,
            cwd: self.current_cwd.clone(),
            command_line,
        });
    }

    fn handle_7(&mut self, rest: &str) {
        // rest looks like "file://hostname/path/to/dir" (RFC 8089, percent-encoded)
        let Some(after_scheme) = rest.strip_prefix("file://") else {
            return;
        };
        if let Some(slash) = after_scheme.find('/') {
            let raw = &after_scheme[slash..];
            let decoded = urlencoding::decode(raw).unwrap_or(std::borrow::Cow::Borrowed(raw));
            self.current_cwd = Some(normalize_cwd(&decoded));
        }
    }

    fn push_marker(&mut self, marker: Marker) {
        self.marker_total = self.marker_total.saturating_add(1);
        if marker.kind == MarkerKind::OutputEnd {
            self.output_end_total = self.output_end_total.saturating_add(1);
        }
        if self.markers.len() == self.marker_capacity {
            self.markers.pop_front();
        }
        self.markers.push_back(marker);
    }

    /// Monotonic count of completed commands (D markers) over the session's
    /// lifetime. Never resets or caps — see the field comment.
    pub fn output_end_total(&self) -> u64 {
        self.output_end_total
    }

    /// Monotonic count of every marker seen over the session's lifetime.
    /// Never resets or caps — see the field comment.
    pub fn marker_total(&self) -> u64 {
        self.marker_total
    }

    /// Absolute offset of the end of the output seen so far: a watermark a
    /// caller can take before writing to the terminal and read back from.
    pub fn output_bytes_total(&self) -> u64 {
        self.output_first_offset + self.output.len() as u64
    }

    /// Everything the terminal printed from `from` on, as clean text — at most
    /// the last `max_bytes` of it, and from the start of the ring if `from`
    /// has already fallen off it. For output outside any command region, such
    /// as a shell's complaint about a line it refused to run.
    pub fn output_text_since(&self, from: u64, max_bytes: usize) -> String {
        let end = self.output_bytes_total();
        let start = from
            .max(self.output_first_offset)
            .max(end.saturating_sub(max_bytes as u64));
        bytes_to_clean_text(&self.slice_output(start, end).unwrap_or_default())
    }

    #[allow(dead_code)] // Used by tests + future debug overlay
    pub fn markers(&self) -> impl Iterator<Item = &Marker> {
        self.markers.iter()
    }

    /// How many fully completed B→C→D cycles we could currently capture
    /// if `capture_recent_commands(usize::MAX)` were called. This is the
    /// "number of completed commands the auto-attach has to work with" —
    /// distinct from the raw marker count, which also includes A+B
    /// pairs from prompt redraws that never followed a command.
    pub fn completed_command_count(&self) -> usize {
        // Walk D markers backwards, count one for each that has a
        // matching C and B before it in the ring.
        let markers: Vec<&Marker> = self.markers.iter().collect();
        let mut count = 0;
        let mut search_end = markers.len();
        while let Some(d_offset) = markers[..search_end]
            .iter()
            .rposition(|m| m.kind == MarkerKind::OutputEnd)
        {
            let Some(c_offset) = markers[..d_offset]
                .iter()
                .rposition(|m| m.kind == MarkerKind::OutputStart)
            else {
                break;
            };
            let Some(b_offset) = markers[..c_offset]
                .iter()
                .rposition(|m| m.kind == MarkerKind::CommandStart)
            else {
                break;
            };
            count += 1;
            search_end = b_offset;
        }
        count
    }

    /// Returns bytes in [start, end) sliced from the output ring, or
    /// None if the requested range fell off the front.
    fn slice_output(&self, start: u64, end: u64) -> Option<Vec<u8>> {
        if start < self.output_first_offset {
            return None;
        }
        if end < start {
            return None;
        }
        let from = (start - self.output_first_offset) as usize;
        let to = (end - self.output_first_offset) as usize;
        if to > self.output.len() {
            return None;
        }
        // VecDeque has two slices; concat the relevant portions.
        let (a, b) = self.output.as_slices();
        let mut out = Vec::with_capacity(to - from);
        if from < a.len() {
            let a_end = to.min(a.len());
            out.extend_from_slice(&a[from..a_end]);
            if to > a.len() {
                let b_to = to - a.len();
                out.extend_from_slice(&b[..b_to]);
            }
        } else {
            let from_in_b = from - a.len();
            let to_in_b = to - a.len();
            out.extend_from_slice(&b[from_in_b..to_in_b]);
        }
        Some(out)
    }

    /// Find the most recent completed command cycle in the marker ring.
    /// Production callers go through `capture_recent_commands`; this
    /// convenience remains for the marker-capture test suite.
    #[cfg(test)]
    pub fn capture_last_command(&self) -> Option<CapturedRegion> {
        self.capture_recent_commands(1).into_iter().next_back()
    }

    /// Walk the marker ring backwards collecting up to `limit` complete
    /// B → C → D cycles. Returns them in chronological order (oldest
    /// first) so the caller can render them as a transcript without
    /// reversing.
    /// Resolve a command's text from its `B` (CommandStart) and `C`
    /// (OutputStart) markers. Prefer the command line the shell hook reported
    /// via `cl=` on the `C` marker — it's the exact text bash/zsh executed and
    /// isn't subject to terminal-echo distortion (backspace, history
    /// navigation, inline autosuggestions). Fall back to slicing the byte
    /// stream between `B` and `C` for older hook versions or other
    /// integrations. Returns `(command_line, truncated)`.
    fn resolve_command_line(&self, b: &Marker, c: &Marker) -> (String, bool) {
        if let Some(cl) = c.command_line.as_ref() {
            (cl.clone(), false)
        } else {
            let cmd_bytes = self.slice_output(b.seq_end, c.seq_start);
            let truncated = cmd_bytes.is_none();
            (
                bytes_to_clean_text(cmd_bytes.as_deref().unwrap_or(&[])),
                truncated,
            )
        }
    }

    pub fn capture_recent_commands(&self, limit: usize) -> Vec<CapturedRegion> {
        if limit == 0 {
            return Vec::new();
        }
        let markers: Vec<&Marker> = self.markers.iter().collect();
        let mut regions: Vec<CapturedRegion> = Vec::new();
        let mut search_end = markers.len();
        while regions.len() < limit {
            let Some(d_offset) = markers[..search_end]
                .iter()
                .rposition(|m| m.kind == MarkerKind::OutputEnd)
            else {
                break;
            };
            let d = markers[d_offset];
            let Some(c_offset) = markers[..d_offset]
                .iter()
                .rposition(|m| m.kind == MarkerKind::OutputStart)
            else {
                break;
            };
            let c = markers[c_offset];
            let Some(b_offset) = markers[..c_offset]
                .iter()
                .rposition(|m| m.kind == MarkerKind::CommandStart)
            else {
                break;
            };
            let b = markers[b_offset];

            let out_bytes = self.slice_output(c.seq_end, d.seq_start);
            let (command_line, cmd_truncated) = self.resolve_command_line(b, c);
            let truncated = cmd_truncated || out_bytes.is_none();

            regions.push(CapturedRegion {
                command_line,
                output: bytes_to_clean_text(out_bytes.as_deref().unwrap_or(&[])),
                exit_code: d.exit_code,
                cwd: d
                    .cwd
                    .clone()
                    .or_else(|| c.cwd.clone())
                    .or_else(|| b.cwd.clone()),
                truncated,
                pending: false,
                output_start: c.seq_end,
                output_end: d.seq_start,
            });

            search_end = b_offset;
        }
        regions.reverse();
        regions
    }

    /// Like `capture_recent_commands`, but if a command is currently
    /// in flight (a `C` marker with no matching `D` yet — the user ran
    /// something that hasn't returned to the prompt), append it as a
    /// `pending` region holding the output emitted so far. This lets the
    /// auto-attach include the command the user just kicked off, instead
    /// of waiting for the next prompt to draw (which is what emits `D`).
    pub fn capture_recent_commands_with_pending(
        &self,
        limit: usize,
        pending_from: u64,
    ) -> Vec<CapturedRegion> {
        let mut regions = self.capture_recent_commands(limit);
        if let Some(pending) = self.pending_command(pending_from) {
            regions.push(pending);
        }
        regions
    }

    /// The `(B, C)` marker pair of the in-flight command, if one is running.
    /// Shared by `pending_command` and `pending_command_line`.
    fn pending_markers(&self) -> Option<(&Marker, &Marker)> {
        let markers: Vec<&Marker> = self.markers.iter().collect();
        let c_offset = markers
            .iter()
            .rposition(|m| m.kind == MarkerKind::OutputStart)?;
        // If any D follows this C, the command already completed — not pending.
        if markers[c_offset + 1..]
            .iter()
            .any(|m| m.kind == MarkerKind::OutputEnd)
        {
            return None;
        }
        let c = markers[c_offset];
        let b_offset = markers[..c_offset]
            .iter()
            .rposition(|m| m.kind == MarkerKind::CommandStart)?;
        Some((markers[b_offset], c))
    }

    /// Just the command line of the in-flight command — no output slicing.
    ///
    /// Used by the paste path to answer "is the user's own shell reading this,
    /// or is something else?" without serializing the in-flight command's
    /// output, which for a long `ssh` session is the whole remote session.
    pub fn pending_command_line(&self) -> Option<String> {
        let (b, c) = self.pending_markers()?;
        Some(self.resolve_command_line(b, c).0)
    }

    /// The in-flight command, if any: the most recent `C` that has no `D`
    /// after it (and a `B` before it). Output runs from the `C` to the
    /// current end of the stream; exit code is unknown. Returns None when
    /// the shell is sitting idle at a prompt (the trailing marker is a
    /// `B`, not a `C`).
    fn pending_command(&self, pending_from: u64) -> Option<CapturedRegion> {
        let (b, c) = self.pending_markers()?;

        // A long-lived foreground command (an `ssh` session, a REPL) is ONE
        // command whose output grows for as long as it runs. Re-sending all of
        // it every turn spends the whole capture budget on a transcript the
        // model already has — and because the budget trim is head+tail, what
        // gets dropped is the middle, i.e. the recent work being asked about.
        // `pending_from` is the caller's watermark: resume from there and send
        // only what has arrived since. Clamped to the command's own start, so
        // a watermark from a previous command (or a stale one) yields the whole
        // region rather than an empty slice.
        let start = pending_from.max(c.seq_end);
        let end = self.total_offset.max(start);
        let out_bytes = self.slice_output(start, end);
        let (command_line, cmd_truncated) = self.resolve_command_line(b, c);
        Some(CapturedRegion {
            command_line,
            output: bytes_to_clean_text(out_bytes.as_deref().unwrap_or(&[])),
            exit_code: None,
            cwd: c.cwd.clone().or_else(|| b.cwd.clone()),
            truncated: cmd_truncated || out_bytes.is_none(),
            pending: true,
            output_start: start,
            output_end: end,
        })
    }
}

impl Default for Integration {
    fn default() -> Self {
        Self::new()
    }
}

/// Lossy UTF-8 decode + terminal render. See `render_terminal`.
fn bytes_to_clean_text(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    render_terminal(&text)
}

/// Parse a `133;C` payload that may carry the command line as an attribute
/// (other attributes separated by `;` are ignored). Two encodings are
/// recognized:
///   - `cl=<base64>` — iTerm2-style, emitted by our own bash/zsh hooks.
///   - `cmdline_url=<pct>` — kitty's OSC 133 extension, percent-encoded. Fish
///     4.x emits this natively, so honoring it gives fish captures the exact
///     command line instead of falling back to the garbled terminal-echo byte
///     slice between the B and C markers (fish redraws the prompt with
///     per-character cursor moves we can't losslessly recover).
///
/// Returns the decoded UTF-8 command line, or None when neither attribute is
/// present or decoding fails.
/// Normalize an OSC 7 cwd. Unix paths pass through unchanged. The file:// form
/// of a Windows path arrives as "/C:/Users/tim" (leading slash + forward
/// slashes); turn it back into "C:\Users\tim" so it's a valid absolute Windows
/// path for the fs tools and run_command cwd. Detected generically — a Unix
/// path never looks like /<letter>:/… — so this is a no-op off Windows.
fn normalize_cwd(path: &str) -> String {
    let b = path.as_bytes();
    let is_windows_drive =
        b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':';
    if is_windows_drive {
        path[1..].replace('/', "\\")
    } else {
        path.to_string()
    }
}

fn decode_cl_attribute(data: &str) -> Option<String> {
    for attr in data.split(';') {
        if let Some(b64) = attr.strip_prefix("cl=") {
            let bytes = BASE64.decode(b64).ok()?;
            return Some(String::from_utf8_lossy(&bytes).into_owned());
        }
        if let Some(enc) = attr.strip_prefix("cmdline_url=") {
            return urlencoding::decode(enc).ok().map(|s| s.into_owned());
        }
    }
    None
}

/// Render captured PTY bytes the way a terminal would, then return the visible
/// text. Naively stripping escape codes (the old behavior) concatenated every
/// intermediate frame of a redraw: a `\r`-based progress bar (pacman, pip,
/// curl, npm) showed up once per update, and a line editor's repaints piled on
/// top of each other. Instead we replay the control sequences over a line
/// buffer and read back the final state.
///
/// Handled: printable text, `\n` (next line), `\r` (column 0), backspace, tab
/// (expanded to 8-column stops), and the CSI sequences progress UIs actually
/// use — cursor up/down/left/right (`A`/`B`/`D`/`C`), column-absolute
/// (`G`/`` ` ``), erase-in-line (`K`), and erase-down (`0J`). Color/style CSI,
/// OSC, and other escapes are dropped. Unlike a fixed-size grid emulator the
/// buffer never discards scrolled-past lines, so long command output is kept
/// whole. Absolute positioning (`H`/`f`) and full-screen clears (`1J`/`2J`)
/// are ignored — they belong to alternate-screen TUIs we don't meaningfully
/// capture anyway.
fn render_terminal(s: &str) -> String {
    let mut lines: Vec<Vec<char>> = vec![Vec::new()];
    let mut row = 0usize;
    let mut col = 0usize;
    let mut chars = s.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            '\x1B' => apply_escape(&mut chars, &mut lines, &mut row, &mut col),
            '\r' => col = 0,
            '\n' => {
                row += 1;
                if row == lines.len() {
                    lines.push(Vec::new());
                }
                col = 0;
            }
            '\x08' => col = col.saturating_sub(1),
            '\t' => col = (col / 8 + 1) * 8,
            c if c.is_control() => {} // drop BEL and other stray control bytes
            c => {
                let line = &mut lines[row];
                if col >= line.len() {
                    line.resize(col + 1, ' ');
                }
                line[col] = c;
                col += 1;
            }
        }
    }

    // Join, dropping trailing whitespace each line picked up from
    // width-padded progress frames.
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        let rendered: String = line.iter().collect();
        out.push_str(rendered.trim_end());
        if i + 1 < lines.len() {
            out.push('\n');
        }
    }
    out
}

/// Consume one escape sequence (the ESC is already read) and apply its effect
/// to the line buffer. CSI sequences dispatch to `apply_csi`; OSC sequences are
/// skipped to their terminator; two-char and lone escapes are no-ops.
fn apply_escape(
    chars: &mut std::iter::Peekable<std::str::Chars>,
    lines: &mut Vec<Vec<char>>,
    row: &mut usize,
    col: &mut usize,
) {
    match chars.next() {
        Some('[') => {
            // CSI: params/intermediates until a final byte (0x40..=0x7E).
            let mut params = String::new();
            let mut final_byte = '\0';
            for nc in chars.by_ref() {
                if nc.is_ascii_alphabetic() || nc == '~' || nc == '@' {
                    final_byte = nc;
                    break;
                }
                params.push(nc);
            }
            apply_csi(&params, final_byte, lines, row, col);
        }
        Some(']') => {
            // OSC: skip until BEL or ESC \ (String Terminator).
            while let Some(nc) = chars.next() {
                if nc == '\x07' {
                    break;
                }
                if nc == '\x1B' {
                    chars.next();
                    break;
                }
            }
        }
        _ => {} // two-char ESC (already consumed) or stream end
    }
}

fn apply_csi(
    params: &str,
    final_byte: char,
    lines: &mut Vec<Vec<char>>,
    row: &mut usize,
    col: &mut usize,
) {
    // First numeric parameter; default 0. `?`-prefixed private modes (e.g.
    // ?2004 bracketed paste) parse to 0 and fall through to the no-op arm.
    let n = params
        .trim_start_matches('?')
        .split(';')
        .next()
        .and_then(|p| p.parse::<usize>().ok())
        .unwrap_or(0);
    let step = n.max(1); // cursor moves default to 1
    match final_byte {
        'C' => *col += step,
        'D' => *col = col.saturating_sub(step),
        'G' | '`' => *col = step.saturating_sub(1),
        'A' => *row = row.saturating_sub(step),
        'B' => {
            *row += step;
            while *row >= lines.len() {
                lines.push(Vec::new());
            }
        }
        'K' => {
            let line = &mut lines[*row];
            match n {
                0 => line.truncate(*col), // cursor → end of line
                1 => {
                    // start → cursor (inclusive)
                    let end = (*col + 1).min(line.len());
                    for cell in line.iter_mut().take(end) {
                        *cell = ' ';
                    }
                }
                2 => line.clear(),
                _ => {}
            }
        }
        'J' if n == 0 => {
            // Erase from cursor to end of display: truncate the current line
            // at the cursor and drop everything below it.
            lines[*row].truncate(*col);
            lines.truncate(*row + 1);
        }
        _ => {} // colors (m), absolute positioning (H/f), 1J/2J, etc. — ignored
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_since_a_watermark_reads_a_rejected_line() {
        // Fish refusing bash syntax: no C/D, just its complaint and a new
        // prompt (A/B), with ST-terminated OSC 133 as fish 4 sends them.
        let mut integ = Integration::new();
        integ.ingest(b"\x1B]133;A;click_events=1\x1B\\$ \x1B]133;B\x1B\\");
        let mark = integ.output_bytes_total();
        let before_markers = integ.marker_total();
        integ.ingest(
            b"x=1\r\r\nfish: Unsupported use of '='. In fish, please use 'set x 1'.\r\n\
              \x1B]133;A;click_events=1\x1B\\$ \x1B]133;B\x1B\\",
        );
        assert_eq!(integ.output_end_total(), 0, "nothing ran");
        assert!(
            integ.marker_total() > before_markers,
            "the prompt was redrawn"
        );
        assert!(integ.pending_command_line().is_none());
        let text = integ.output_text_since(mark, 4096);
        assert!(text.contains("Unsupported use of '='"), "{text:?}");
        assert!(!text.contains('\x1B'), "{text:?}");
    }

    #[test]
    fn output_since_is_capped_to_the_tail() {
        let mut integ = Integration::new();
        integ.ingest(&[b'a'; 10_000]);
        integ.ingest(b"tail");
        let text = integ.output_text_since(0, 8);
        assert_eq!(text, "aaaatail");
    }

    fn marker_kinds(integ: &Integration) -> Vec<MarkerKind> {
        integ.markers().map(|m| m.kind).collect()
    }

    #[test]
    fn parses_133_a_b_c_d() {
        let mut integ = Integration::new();
        integ.ingest(b"\x1B]133;A\x07");
        integ.ingest(b"prompt$ \x1B]133;B\x07ls\n\x1B]133;C\x07");
        integ.ingest(b"file1 file2\n\x1B]133;D;0\x07");
        assert_eq!(
            marker_kinds(&integ),
            vec![
                MarkerKind::PromptStart,
                MarkerKind::CommandStart,
                MarkerKind::OutputStart,
                MarkerKind::OutputEnd,
            ]
        );
        let captured = integ.capture_last_command().expect("region");
        assert_eq!(captured.command_line, "ls\n");
        assert_eq!(captured.output, "file1 file2\n");
        assert_eq!(captured.exit_code, Some(0));
        assert!(!captured.truncated);
    }

    #[test]
    fn output_end_total_is_monotonic_past_marker_cap() {
        // Small ring so the cap is easy to exceed; output_end_total must keep
        // climbing even after markers.len() saturates (the Run auto-submit
        // relies on this to detect command completion on long-lived shells).
        let mut integ = Integration::with_capacity(DEFAULT_OUTPUT_CAPACITY, 8);
        for _ in 0..50 {
            integ.ingest(b"\x1B]133;B\x07cmd\n\x1B]133;C\x07out\n\x1B]133;D;0\x07");
        }
        assert_eq!(integ.output_end_total(), 50);
        // The marker ring itself is capped...
        assert!(integ.markers().count() <= 8);
    }

    #[test]
    fn marker_total_counts_prompt_redraws_that_never_complete() {
        // A shell drawing prompts without running anything emits A+B and no D.
        // output_end_total can't see that; marker_total must — it's how
        // run_command tells whether a hook it sourced into a nested shell took.
        let mut integ = Integration::with_capacity(DEFAULT_OUTPUT_CAPACITY, 8);
        for _ in 0..50 {
            integ.ingest(b"\x1B]133;A\x07$ \x1B]133;B\x07");
        }
        assert_eq!(integ.output_end_total(), 0);
        assert_eq!(integ.marker_total(), 100);
        assert!(integ.markers().count() <= 8);
    }

    #[test]
    fn handles_st_via_esc_backslash() {
        let mut integ = Integration::new();
        integ.ingest(b"\x1B]133;A\x1B\\");
        assert_eq!(marker_kinds(&integ), vec![MarkerKind::PromptStart]);
    }

    #[test]
    fn osc_7_updates_cwd() {
        let mut integ = Integration::new();
        integ.ingest(b"\x1B]7;file://myhost/home/me\x07");
        assert_eq!(integ.current_cwd(), Some("/home/me"));
        integ.ingest(b"\x1B]133;A\x07");
        let m = integ.markers().next().unwrap();
        assert_eq!(m.cwd.as_deref(), Some("/home/me"));
    }

    #[test]
    fn osc_7_normalizes_windows_path() {
        // PowerShell emits file://HOST/C:/Users/tim — the parser must hand back
        // a real Windows path, not "/C:/Users/tim".
        let mut integ = Integration::new();
        integ.ingest(b"\x1B]7;file://WINTEST/C:/Users/tim/test\x07");
        assert_eq!(integ.current_cwd(), Some("C:\\Users\\tim\\test"));
    }

    #[test]
    fn osc_7_percent_decodes_spaces_and_special_chars() {
        let mut integ = Integration::new();
        // Fish/bash/zsh emit RFC 8089 percent-encoded paths in OSC 7.
        integ.ingest(
            b"\x1B]7;file://myhost/netstuff/media/audio/100%20Hits%20From%20The%20Crooners\x07",
        );
        assert_eq!(
            integ.current_cwd(),
            Some("/netstuff/media/audio/100 Hits From The Crooners")
        );

        // Literal '+' must stay '+' (not become space), and UTF-8 / '&' must decode.
        integ.ingest(b"\x1B]7;file://myhost/tmp/c++%20%26%20music%20%E2%80%94%202026\x07");
        assert_eq!(integ.current_cwd(), Some("/tmp/c++ & music — 2026"));

        // Windows drive path with spaces.
        integ.ingest(b"\x1B]7;file://WINTEST/C:/Users/tim/My%20Music\x07");
        assert_eq!(integ.current_cwd(), Some("C:\\Users\\tim\\My Music"));
    }

    #[test]
    fn normalize_cwd_leaves_unix_paths() {
        assert_eq!(normalize_cwd("/home/me/proj"), "/home/me/proj");
        assert_eq!(normalize_cwd("/C:/Users/tim"), "C:\\Users\\tim");
    }

    #[test]
    fn captures_exit_code() {
        let mut integ = Integration::new();
        integ.ingest(b"\x1B]133;B\x07false\n\x1B]133;C\x07\x1B]133;D;1\x07");
        let cap = integ.capture_last_command().expect("region");
        assert_eq!(cap.exit_code, Some(1));
    }

    #[test]
    fn split_across_chunks() {
        let mut integ = Integration::new();
        // Split mid-sequence on purpose.
        integ.ingest(b"\x1B]13");
        integ.ingest(b"3;A\x07");
        assert_eq!(marker_kinds(&integ), vec![MarkerKind::PromptStart]);
    }

    #[test]
    fn ignores_unknown_osc_codes() {
        let mut integ = Integration::new();
        integ.ingest(b"\x1B]0;some title\x07\x1B]133;A\x07");
        assert_eq!(marker_kinds(&integ), vec![MarkerKind::PromptStart]);
    }

    #[test]
    fn captures_returns_none_until_full_cycle() {
        let mut integ = Integration::new();
        integ.ingest(b"\x1B]133;A\x07prompt$ \x1B]133;B\x07ls\n\x1B]133;C\x07output\n");
        assert!(integ.capture_last_command().is_none());
        integ.ingest(b"\x1B]133;D;0\x07");
        assert!(integ.capture_last_command().is_some());
    }

    #[test]
    fn strips_ansi_color_codes_from_output() {
        let mut integ = Integration::new();
        integ.ingest(b"\x1B]133;B\x07ls\n\x1B]133;C\x07\x1B[31mred\x1B[0m\n\x1B]133;D;0\x07");
        let cap = integ.capture_last_command().unwrap();
        assert_eq!(cap.output, "red\n");
    }

    #[test]
    fn truncates_when_output_falls_off_ring() {
        // Tiny ring forces eviction.
        let mut integ = Integration::with_capacity(64, 64);
        integ.ingest(b"\x1B]133;B\x07ls\n\x1B]133;C\x07");
        // Spam enough bytes to evict the C marker's start.
        for _ in 0..10 {
            integ.ingest(&[b'X'; 32]);
        }
        integ.ingest(b"\x1B]133;D;0\x07");
        let cap = integ.capture_last_command().unwrap();
        assert!(cap.truncated);
    }

    #[test]
    fn overflowing_payload_is_abandoned() {
        let mut integ = Integration::new();
        let mut payload = b"\x1B]133;A".to_vec();
        // Way past MAX_OSC_PAYLOAD with no terminator.
        payload.extend(std::iter::repeat_n(b'X', MAX_OSC_PAYLOAD + 100));
        integ.ingest(&payload);
        // Now send a real marker.
        integ.ingest(b"\x1B]133;B\x07");
        // Only the second one should land.
        assert_eq!(marker_kinds(&integ), vec![MarkerKind::CommandStart]);
    }

    #[test]
    fn collapses_carriage_returns_in_captured_output() {
        let mut integ = Integration::new();
        integ.ingest(b"\x1B]133;B\x07cmd\n\x1B]133;C\x07line1\r\nline2\r\n\x1B]133;D;0\x07");
        let cap = integ.capture_last_command().unwrap();
        assert_eq!(cap.output, "line1\nline2\n");
    }

    #[test]
    fn carriage_return_progress_bar_keeps_only_final_frame() {
        // A `\r`-redrawn progress line (pip/curl/pacman style): each frame
        // overwrites the previous from column 0. Only the last frame survives,
        // padded chars from the longest frame trimmed.
        let mut integ = Integration::new();
        integ.ingest(b"\x1B]133;B\x07dl\n\x1B]133;C\x07");
        integ.ingest(b" 10%\r 55%\r done!\n\x1B]133;D;0\x07");
        let cap = integ.capture_last_command().unwrap();
        assert_eq!(cap.output, " done!\n");
    }

    #[test]
    fn erase_in_line_clears_stale_tail() {
        // "loading..." then \r + erase-to-EOL + "ok" must not leave "ading...".
        let mut integ = Integration::new();
        integ.ingest(b"\x1B]133;B\x07x\n\x1B]133;C\x07loading...\r\x1B[Kok\n\x1B]133;D;0\x07");
        let cap = integ.capture_last_command().unwrap();
        assert_eq!(cap.output, "ok\n");
    }

    #[test]
    fn cursor_up_redraw_overwrites_earlier_line() {
        // Multi-line progress (e.g. two download bars): print two lines, move
        // the cursor up one, and overwrite the first. The second line stays.
        let mut integ = Integration::new();
        integ.ingest(b"\x1B]133;B\x07x\n\x1B]133;C\x07");
        // Print "a"/"b" bars, move up 2, rewrite line a in place + erase its
        // tail, move back down 2.
        integ.ingest(b"a: 0%\nb: 0%\n\x1B[2A\ra: 100%\x1B[K\x1B[2B\r\x1B]133;D;0\x07");
        let cap = integ.capture_last_command().unwrap();
        // Line "a" was overwritten in place to 100%; line "b" untouched.
        assert!(cap.output.contains("a: 100%"));
        assert!(cap.output.contains("b: 0%"));
        assert!(!cap.output.contains("a: 0%"));
    }

    #[test]
    fn expands_tabs_to_columns() {
        let mut integ = Integration::new();
        integ.ingest(b"\x1B]133;B\x07x\n\x1B]133;C\x07a\tb\n\x1B]133;D;0\x07");
        let cap = integ.capture_last_command().unwrap();
        // 'a' at col 0, tab advances to col 8, 'b' at col 8.
        assert_eq!(cap.output, "a       b\n");
    }

    fn run_cycle(integ: &mut Integration, cmd: &str, out: &str, exit: u8) {
        integ.ingest(b"\x1B]133;A\x07prompt$ \x1B]133;B\x07");
        integ.ingest(cmd.as_bytes());
        integ.ingest(b"\n\x1B]133;C\x07");
        integ.ingest(out.as_bytes());
        integ.ingest(format!("\x1B]133;D;{}\x07", exit).as_bytes());
    }

    #[test]
    fn capture_recent_commands_returns_oldest_first() {
        let mut integ = Integration::new();
        run_cycle(&mut integ, "ls", "a b c\n", 0);
        run_cycle(&mut integ, "echo hi", "hi\n", 0);
        run_cycle(&mut integ, "false", "", 1);

        let three = integ.capture_recent_commands(3);
        assert_eq!(three.len(), 3);
        assert_eq!(three[0].command_line.trim(), "ls");
        assert_eq!(three[1].command_line.trim(), "echo hi");
        assert_eq!(three[2].command_line.trim(), "false");
        assert_eq!(three[2].exit_code, Some(1));
    }

    #[test]
    fn capture_recent_commands_caps_at_limit() {
        let mut integ = Integration::new();
        for i in 0..5 {
            run_cycle(&mut integ, &format!("cmd{}", i), "ok\n", 0);
        }
        let two = integ.capture_recent_commands(2);
        assert_eq!(two.len(), 2);
        // Most recent two should be cmd3 and cmd4 in chronological order.
        assert_eq!(two[0].command_line.trim(), "cmd3");
        assert_eq!(two[1].command_line.trim(), "cmd4");
    }

    #[test]
    fn pending_command_captured_while_running() {
        // A C with no D yet — the user kicked off a command that hasn't
        // returned to the prompt.
        let mut integ = Integration::new();
        integ.ingest(b"\x1B]133;A\x07$ \x1B]133;B\x07");
        integ.ingest(b"sleep 5\n\x1B]133;C;cl=c2xlZXAgNQ==\x07partial output\n");
        // completed-only capture sees nothing
        assert!(integ.capture_recent_commands(5).is_empty());
        // with-pending sees the in-flight command
        let with_pending = integ.capture_recent_commands_with_pending(5, 0);
        assert_eq!(with_pending.len(), 1);
        let p = &with_pending[0];
        assert_eq!(p.command_line, "sleep 5");
        assert_eq!(p.output, "partial output\n");
        assert_eq!(p.exit_code, None);
        assert!(p.pending);
    }

    #[test]
    fn pending_watermark_returns_only_new_output() {
        // The ssh case: one long-lived command whose output grows every turn.
        let mut integ = Integration::new();
        integ.ingest(b"\x1B]133;A\x07$ \x1B]133;B\x07ssh box\n\x1B]133;C;cl=c3NoIGJveA==\x07");
        integ.ingest(b"login banner\n");

        let first = integ.capture_recent_commands_with_pending(5, 0);
        let p1 = first.last().unwrap();
        assert_eq!(p1.command_line, "ssh box");
        assert_eq!(p1.output, "login banner\n");

        // More remote output arrives; resuming from the watermark yields only it.
        integ.ingest(b"remote output\n");
        let second = integ.capture_recent_commands_with_pending(5, p1.output_end);
        let p2 = second.last().unwrap();
        assert_eq!(p2.output, "remote output\n");
        assert_eq!(p2.output_start, p1.output_end);
        assert!(p2.output_end > p2.output_start);

        // Nothing new since the last turn: an empty slice, not a re-send.
        let third = integ.capture_recent_commands_with_pending(5, p2.output_end);
        assert_eq!(third.last().unwrap().output, "");
    }

    #[test]
    fn pending_watermark_from_an_earlier_command_yields_the_whole_region() {
        // A watermark left over from a previous command must not silently
        // truncate the new one — it clamps to the new command's own start.
        let mut integ = Integration::new();
        run_cycle(&mut integ, "ls", "a b\n", 0);
        integ.ingest(b"\x1B]133;A\x07$ \x1B]133;B\x07ssh box\n\x1B]133;C;cl=c3NoIGJveA==\x07");
        integ.ingest(b"banner\n");

        let regions = integ.capture_recent_commands_with_pending(5, 1);
        let pending = regions.last().unwrap();
        assert!(pending.pending);
        assert_eq!(pending.output, "banner\n");
    }

    #[test]
    fn pending_command_line_is_available_without_slicing_output() {
        let mut integ = Integration::new();
        // At a prompt: nothing in flight, so the paste path keeps its guards.
        integ.ingest(b"\x1B]133;A\x07$ \x1B]133;B\x07");
        assert_eq!(integ.pending_command_line(), None);

        // Inside ssh: in flight, so the paste path drops them.
        integ.ingest(b"ssh box\n\x1B]133;C;cl=c3NoIGJveA==\x07banner\n");
        assert_eq!(integ.pending_command_line().as_deref(), Some("ssh box"));

        // Back at the prompt after it exits.
        integ.ingest(b"\x1B]133;D;0\x07");
        assert_eq!(integ.pending_command_line(), None);
    }

    #[test]
    fn pending_appended_after_completed_commands() {
        let mut integ = Integration::new();
        run_cycle(&mut integ, "ls", "a b\n", 0);
        // now a running command
        integ.ingest(b"\x1B]133;A\x07$ \x1B]133;B\x07top\n\x1B]133;C\x07loading\n");
        let regions = integ.capture_recent_commands_with_pending(5, 0);
        assert_eq!(regions.len(), 2);
        assert_eq!(regions[0].command_line.trim(), "ls");
        assert!(!regions[0].pending);
        assert_eq!(regions[1].command_line.trim(), "top");
        assert!(regions[1].pending);
    }

    #[test]
    fn no_pending_when_idle_at_prompt() {
        // Trailing marker is B (prompt drawn, nothing running).
        let mut integ = Integration::new();
        run_cycle(&mut integ, "ls", "a\n", 0);
        integ.ingest(b"\x1B]133;A\x07$ \x1B]133;B\x07");
        let regions = integ.capture_recent_commands_with_pending(5, 0);
        assert_eq!(regions.len(), 1);
        assert!(!regions[0].pending);
    }

    #[test]
    fn capture_recent_commands_zero_limit_is_empty() {
        let mut integ = Integration::new();
        run_cycle(&mut integ, "ls", "a\n", 0);
        assert!(integ.capture_recent_commands(0).is_empty());
    }

    #[test]
    fn c_marker_cl_attribute_overrides_byte_slice() {
        // Simulates the new bash hook: the user typed `cd plate` then
        // backspaced "te" then typed "nets" — the terminal echo bytes
        // contain stray characters, but the cl= attribute carries the
        // actual command bash executed.
        let mut integ = Integration::new();
        let cmd_b64 = BASE64.encode("cd planets");
        let payload = format!(
            "\x1B]133;A\x07$ \x1B]133;B\x07cd plate\x08 \x08\x08 \x08nets\n\x1B]133;C;cl={}\x07\x1B]133;D;0\x07",
            cmd_b64
        );
        integ.ingest(payload.as_bytes());
        let cap = integ.capture_last_command().unwrap();
        assert_eq!(cap.command_line, "cd planets");
        assert!(!cap.truncated);
    }

    #[test]
    fn c_marker_cmdline_url_attribute_decodes_fish_command() {
        // Fish 4.x emits OSC 133 natively, carrying the command line via
        // kitty's `cmdline_url=<percent-encoded>` extension. The bytes the
        // terminal echoed between B and C are fish's prompt redraw (per-char
        // cursor moves), which would byte-slice into garbage — the attribute
        // must win so the capture shows the exact command.
        let mut integ = Integration::new();
        let payload = b"\x1B]133;A\x07/tmp $ \x1B]133;B\x07\r\x1B[2Ce\r\x1B[3Cc\
\r\x1B[4Ch\r\x1B[5Co\x1B]133;C;cmdline_url=echo%20hi%20there\x07hi there\n\x1B]133;D;0\x07";
        integ.ingest(payload);
        let cap = integ.capture_last_command().unwrap();
        assert_eq!(cap.command_line, "echo hi there");
        assert!(!cap.truncated);
    }

    #[test]
    fn c_marker_without_cl_attribute_falls_back_to_byte_slice() {
        // Older hook versions / non-bash integrations emit plain
        // 133;C with no attributes. Capture should still work.
        let mut integ = Integration::new();
        integ.ingest(b"\x1B]133;A\x07$ \x1B]133;B\x07echo hi\n\x1B]133;C\x07hi\n\x1B]133;D;0\x07");
        let cap = integ.capture_last_command().unwrap();
        assert_eq!(cap.command_line.trim(), "echo hi");
    }

    #[test]
    fn d_marker_pairs_with_post_command_cwd() {
        // Hook ordering: OSC 7 fires before D, so D should be stamped
        // with the new cwd, not the previous one.
        let mut integ = Integration::new();
        integ.ingest(b"\x1B]7;file://localhost/home/tim\x07");
        integ.ingest(b"\x1B]133;A\x07$ \x1B]133;B\x07cd projects\n\x1B]133;C\x07");
        // emit cwd then D, matching the new precmd ordering
        integ.ingest(b"\x1B]7;file://localhost/home/tim/projects\x07\x1B]133;D;0\x07");
        let cap = integ.capture_last_command().unwrap();
        assert_eq!(cap.cwd.as_deref(), Some("/home/tim/projects"));
    }

    // Unix only: on Windows `bash` resolves to System32's WSL launcher before
    // PATH, which spawns fine and prints nothing on a runner with no distro.
    #[cfg(unix)]
    #[test]
    fn bash_hook_rewraps_a_prompt_rebuilt_every_prompt() {
        // starship and oh-my-bash themes assign PS1 from PROMPT_COMMAND on
        // every prompt, dropping the A/B wrap — and without B nothing is ever
        // captured. Simulate one precmd that rebuilds PS1, then run the hook's
        // PROMPT_COMMAND twice: the wrap must be back, and only once.
        let hook = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../resources/shell-integration/haruspex.bash"
        );
        let script = format!(
            "rebuild() {{ PS1='$ '; }}; PROMPT_COMMAND=rebuild; . '{hook}'; \
             eval \"$PROMPT_COMMAND\"; eval \"$PROMPT_COMMAND\"; printf %s \"$PS1\" >&2"
        );
        let Ok(out) = std::process::Command::new("bash")
            .args(["-c", &script])
            .output()
        else {
            return; // no bash on this machine
        };
        // PS1 goes to stderr: the hook writes its own markers to stdout.
        let ps1 = String::from_utf8(out.stderr).unwrap();
        assert_eq!(ps1, "\\[\\033]133;A\\007\\]$ \\[\\033]133;B\\007\\]");
    }
    #[cfg(unix)]
    #[test]
    fn zsh_hook_stays_after_a_theme_that_moves_its_precmd_last() {
        // powerlevel10k rebuilds PROMPT in its precmd and, after its first
        // prompt, moves that precmd to the end of precmd_functions, after
        // ours: the wrap was lost from the second prompt on, and only the
        // first command was ever captured. Run the hooks as zsh does, three
        // prompts over: the wrap must be there, and only once.
        let hook = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../resources/shell-integration/haruspex.zsh"
        );
        let script = format!(
            "theme() {{ PROMPT='$ '; precmd_functions=(${{precmd_functions:#theme}} theme); }}; \
             precmd_functions=(theme); . '{hook}' >/dev/null; \
             for i in 1 2 3; do for f in $precmd_functions; do $f; done; done >/dev/null; \
             print -rn -- \"$PROMPT\" >&2"
        );
        let Ok(out) = std::process::Command::new("zsh")
            .args(["-f", "-c", &script])
            .output()
        else {
            return; // no zsh on this machine
        };
        let prompt = String::from_utf8(out.stderr).unwrap();
        assert_eq!(prompt, "%{\u{1b}]133;A\u{7}%}$ %{\u{1b}]133;B\u{7}%}");
    }
}
