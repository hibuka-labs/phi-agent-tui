//! Tool-call text projection: invocation labels, result labels, and the
//! structured block a call attaches under its invocation row.

use phi_tui::diff::{diff_to_hunks, diff_to_hunks_indexed};
use phi_tui::lines::{DiffHunk, LineDetail, LineKind, MetaHead, OutputLine, ToolState};
use phi_tui::wrap::{Elide, elide, elide_head_tail, one_line};
use unicode_width::UnicodeWidthStr;

use crate::theme::ShellToken;

/// Render a notice line for the TUI.
///
/// Product-layer copy table (design §8): the mechanism layer emits
/// cause-specific English facts ("guard judge unparsed/call failed/unavailable
/// — treating as complete"), but end users have never heard of a "judge" and
/// cannot act on the cause — the three collapse to one user-facing line. The
/// cause stays in `session.log` for debugging. Everything else renders as
/// `source: text`, unless `text` already names the source (no doubling).
pub(super) fn notice_line(source: &str, text: &str) -> String {
    if source == "guard" && text.starts_with("guard judge") {
        return "Answer accepted without verification.".to_string();
    }
    if text.starts_with(source) {
        text.to_string()
    } else {
        format!("{source}: {text}")
    }
}

/// Build the structured block a tool attaches under its invocation line, or
/// `None` when the call has no payload worth a block.
///
/// Four shapes, and the split is deliberate (design §write):
/// - `edit_file` → [`LineDetail::Diff`] — an edit is a *transformation*, and
///   its evidence is never previewed away. Rendered in full, outside the
///   preview ladder.
/// - `write_file` → [`LineDetail::Folded`] holding the content being written.
///   A create is an *artifact*, not a transformation: the useful facts are
///   "what shape, how big", so it rides the preview ladder. If the call turns
///   out to be an overwrite, [`crate::app::App::handle_runtime`] swaps this for a
///   real old→new diff — an overwrite *is* a transformation.
/// - `spawn_agent` → [`LineDetail::Folded`] holding the task brief. Also an
///   artifact (a briefing, not a change): the row keeps a gist of the head,
///   the brief rides the ladder, whole.
/// - `execute_command` → [`LineDetail::Folded`] holding the command, but only
///   when the row could not show it whole (`body` holds the flattened command
///   as the row rendered it; a command that fit needs no block). The row keeps
///   its one-line contract, the elided tail comes back at full expansion.
pub(super) fn build_tool_detail(
    tool_name: &str,
    args_json: &str,
    body: &str,
) -> Option<LineDetail> {
    let args: serde_json::Value = match serde_json::from_str(args_json) {
        Ok(v) => v,
        Err(e) => {
            tracing::debug!(tool = tool_name, error = %e, "build_tool_detail: failed to parse args_json");
            return None;
        }
    };
    // `spawn_agent` → the task brief. An artifact like written content: what
    // matters at a glance is "who, roughly what", so the invocation row keeps
    // the gist and the brief rides the preview ladder, whole.
    if tool_name == "spawn_agent" {
        let task = args.get("task").and_then(|v| v.as_str())?;
        if task.is_empty() {
            return None;
        }
        let (_, meta_head) = spawn_task_head(task);
        return Some(LineDetail::Folded {
            raw: task.to_string(),
            line_count: task.lines().count(),
            char_count: task.chars().count(),
            duration_secs: None,
            meta_head,
        });
    }
    // `execute_command` → the command pays back its elided tail. The row
    // renders the command flattened and head-elided to the row budget; the
    // fold marks that head *abbreviated* so full expansion restores the whole
    // line. When the row already holds the command whole there is nothing to
    // pay back and the block would only echo the row.
    if tool_name == "execute_command" {
        let command = args.get("command").and_then(|v| v.as_str())?;
        let flat = command.split_whitespace().collect::<Vec<_>>().join(" ");
        if flat.is_empty() || body.contains(&flat) {
            return None;
        }
        return Some(LineDetail::Folded {
            raw: flat.clone(),
            line_count: 1,
            char_count: flat.chars().count(),
            duration_secs: None,
            meta_head: MetaHead::Abbreviated,
        });
    }
    let path = {
        let p = args.get("path").and_then(|v| v.as_str())?;
        p.to_string()
    };

    match tool_name {
        "edit_file" => {
            let edits = args.get("edits")?.as_array()?;
            let mut all_hunks: Vec<DiffHunk> = Vec::new();
            for (i, edit) in edits.iter().enumerate() {
                let old_text = edit.get("old_text")?.as_str()?;
                let new_text = edit.get("new_text")?.as_str()?;
                all_hunks.extend(diff_to_hunks_indexed(old_text, new_text, 3, i));
            }
            if all_hunks.is_empty() {
                return None;
            }
            Some(LineDetail::Diff {
                path,
                hunks: all_hunks,
            })
        }
        "write_file" => {
            let content = args.get("content").and_then(|v| v.as_str())?;
            if content.is_empty() {
                return None;
            }
            Some(LineDetail::Folded {
                raw: content.to_string(),
                line_count: content.lines().count(),
                char_count: content.chars().count(),
                duration_secs: None,
                // The meta row is the invocation (`* write_file <path>`); it
                // says nothing about the content, so the body owns every row.
                meta_head: MetaHead::None,
            })
        }
        _ => None,
    }
}

/// Basename of a filesystem path for an invocation line.
///
/// The file name is what identifies the call; the parent directories are the
/// same `/Users/…/projects/-Users-…/memory/` prefix repeated on every row.
/// The full path is still in `session.log` and in the tool result.
fn path_label(path: &str) -> String {
    let name = std::path::Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(path);
    // Flatten: every row value is single-spaced so the `  ` separators stay
    // unambiguous (the renderer splits the purpose tail on them).
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `(tool, key)` pairs whose schema default is `false` — a flag that only
/// carries information when it is `true`.
const FALSE_DEFAULT_FLAGS: &[(&str, &str)] = &[
    ("execute_command", "background"),
    ("history_list_items", "recent_first"),
    ("history_list_windows", "recent_first"),
    ("list_files", "recursive"),
    ("task_output", "wait"),
    ("write_file", "overwrite"),
];

/// `(tool, key, default)` numeric knobs at their schema-documented default.
/// `execute_command.timeout_ms` is conditional on `background` and lives in
/// [`is_default_noise`].
const DEFAULT_NUMBERS: &[(&str, &str, u64)] = &[
    ("history_list_items", "limit", 50),
    ("history_list_windows", "limit", 20),
    ("history_read_item", "limit_chars", 3_000),
    ("history_read_item", "offset_chars", 0),
    ("history_search_contents", "limit", 10),
    ("list_files", "limit", 500),
    ("notes_list_files", "max_results", 50),
    ("notes_read", "start_line", 1),
    ("notes_search_contents", "max_files", 20),
    ("notes_search_contents", "max_matches", 5),
    ("read_file", "limit", 2_000),
    ("search", "max_results", 20),
    ("task_output", "timeout_ms", 120_000),
];

/// The schema default for `(tool_name, key)`, when the knob has one.
fn default_number(tool_name: &str, key: &str) -> Option<u64> {
    DEFAULT_NUMBERS
        .iter()
        .find(|(t, k, _)| *t == tool_name && *k == key)
        .map(|&(_, _, d)| d)
}

/// Whether `(key, value)` only spells out the tool's schema default.
///
/// Models routinely pass every knob they see — `{"background": false,
/// "timeout_ms": 120000, "command": "cargo build"}` is one fact wearing two
/// decorations. The call still executes with those values and the raw JSON
/// stays in `session.log`; the projection only decides what the row spends
/// its columns on. "Default" means the one the schema documents (the model's
/// notion of leaving a knob alone), so `working_dir` at the workspace the
/// process runs in counts too. A real choice — `background=true`,
/// `limit=100` — is the call and always stays.
fn is_default_noise(
    tool_name: &str,
    key: &str,
    v: &serde_json::Value,
    background: bool,
    workspace_root: &std::path::Path,
) -> bool {
    match v {
        serde_json::Value::Bool(false) => FALSE_DEFAULT_FLAGS.contains(&(tool_name, key)),
        serde_json::Value::Number(n) => {
            let default = if (tool_name, key) == ("execute_command", "timeout_ms") {
                // Foreground dies at the tool timeout (schema: 120000);
                // background runs until it ends (0 = never kill).
                Some(if background { 0 } else { 120_000 })
            } else {
                default_number(tool_name, key)
            };
            default.is_some_and(|d| n.as_u64() == Some(d))
        }
        serde_json::Value::String(s) => match (tool_name, key) {
            // "Wherever the tool already is": the workspace the process runs
            // in, spelled absolute or as `.`.
            ("execute_command", "working_dir") | ("list_files", "path") | ("search", "path") => {
                let s = s.trim();
                s == "." || std::path::Path::new(s) == workspace_root
            }
            _ => false,
        },
        _ => false,
    }
}

/// Argument values that identify a call, with the JSON syntax dropped.
///
/// `args_json` is a syntax dump — `{"limit": 60, "path": "/Users/…/x.md"}` —
/// whose braces, quoted keys and full paths eat the line budget while adding
/// nothing the tool name doesn't already say. The transcript shows the values
/// (rule 3: tool name + readable arguments); the raw JSON stays in the log. Values that
/// merely spell out a schema default are dropped entirely — see
/// [`is_default_noise`].
///
/// Content payloads (`content`, `old_text`/`new_text`, `edits`, `task`) are
/// never inlined here — they are either multi-KB or already rendered as the
/// tool's structured block.
///
/// `budget` is the display columns the joined label may occupy — the room the
/// terminal actually has after the `* {tool}  ` gutter. Each value elides to
/// the columns still left, so a lone `command` fills the line instead of a
/// fixed char count truncating it while the row is still empty. Eliding
/// flattens whitespace first (`split_whitespace`), matching the old
/// `one_line` single-row contract.
fn args_label(
    tool_name: &str,
    args: &serde_json::Value,
    budget: usize,
    workspace_root: &std::path::Path,
) -> String {
    // Payload keys shown elsewhere (structured block) or too long to inline.
    const SKIP: &[&str] = &[
        "content",
        "old_text",
        "new_text",
        "edits",
        "task",
        "description",
        "prompt",
    ];
    // Path-shaped keys: show the basename only.
    const PATHISH: &[&str] = &["path", "file", "file_path", "dir", "directory", "target"];

    let obj = match args.as_object() {
        Some(o) => o,
        None => return String::new(),
    };

    // read_file's identifying detail is the range, not just the name.
    if tool_name == "read_file" {
        let mut out = match obj.get("path").and_then(|v| v.as_str()) {
            Some(p) => path_label(p),
            None => String::new(),
        };
        let offset = obj.get("offset").and_then(|v| v.as_u64()).unwrap_or(0);
        let limit = obj.get("limit").and_then(|v| v.as_u64());
        // The defaults read on from the top of the file; only an explicit
        // window is a fact about this call.
        if offset > 0 {
            out.push_str(&format!(" from L{}", offset + 1));
        }
        if let Some(end) = limit
            .filter(|l| Some(*l) != default_number("read_file", "limit"))
            .map(|l| offset + l)
        {
            out.push_str(&format!(" to L{end}"));
        }
        return out;
    }

    let background = obj
        .get("background")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let mut parts: Vec<String> = Vec::new();
    let mut remaining = budget;

    // The purpose is the call's intent (C 域 §3.1) — the one part of the
    // row that says WHY. Since the 2026-12-06 revision it no longer fights
    // the command for row columns: the command gets the whole row, and the
    // purpose rides a trailing `  purpose …` segment that the renderer moves
    // onto its own grey row (or keeps inline when it is the row's only
    // visible content — see `split_purpose_tail` in render/lines.rs). The
    // label is a caption, not a `key=value` argument (the `=` is exactly
    // what made it read like one). The cap is the caption's: a phrase, not
    // a paragraph (the audit keeps 200 chars; the contract is one line).
    const PURPOSE_MAX_COLS: usize = 64;
    let purpose_text = obj
        .get("purpose")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    // `command` leads, bare: it IS the call (every other knob decorates it),
    // and putting it first spends the row's columns on the payload instead of
    // on flags. The rest keeps JSON (alphabetical) order.
    if let Some(serde_json::Value::String(s)) = obj.get("command") {
        let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
        if !flat.is_empty() {
            // Middle cut: a command's tail (`| tail -15`, `2>&1`) carries
            // meaning that a head-only cut drops.
            let shown = elide_middle(&flat, remaining);
            remaining = remaining.saturating_sub(shown.width() + 2);
            parts.push(shown);
        }
    }
    for (k, v) in obj {
        if k == "command" || k == "purpose" {
            continue;
        }
        if SKIP.contains(&k.as_str()) {
            continue;
        }
        if is_default_noise(tool_name, k, v, background, workspace_root) {
            continue;
        }
        if PATHISH.contains(&k.as_str()) {
            if let Some(p) = v.as_str() {
                let label = path_label(p);
                if !label.is_empty() {
                    remaining = remaining.saturating_sub(label.width() + 2);
                    parts.push(label);
                }
            }
            continue;
        }
        match v {
            serde_json::Value::String(s) if s.is_empty() => {}
            serde_json::Value::String(s) => {
                // A command or a pattern is worth showing whole-ish; a bare name
                // reads better without its key. `task_id` is a call's handle
                // (`bg_…`), self-identifying by shape like a basename.
                let bare = k == "name" || k == "pattern" || k == "task_id";
                let kv = if bare { String::new() } else { format!("{k}=") };
                let avail = remaining.saturating_sub(kv.width());
                let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
                let shown = elide(&flat, avail, Elide::Head);
                remaining = remaining.saturating_sub(kv.width() + shown.width() + 2);
                if bare {
                    parts.push(shown);
                } else {
                    parts.push(format!("{kv}{shown}"));
                }
            }
            serde_json::Value::Number(n) => {
                // Durations speak seconds/minutes, not raw milliseconds —
                // `timeout_ms=180000` is machine talk on a human-facing row.
                if let Some(stem) = k.strip_suffix("_ms") {
                    let pretty = n.as_u64().map(fmt_ms).unwrap_or_else(|| n.to_string());
                    parts.push(format!("{stem}={pretty}"));
                } else {
                    parts.push(format!("{k}={n}"));
                }
            }
            // A flag carries information only when set — bare reads as the
            // adjective it is (`background`, `wait`), never `flag=true`.
            serde_json::Value::Bool(true) => parts.push(k.clone()),
            serde_json::Value::Bool(false) => parts.push(format!("{k}=false")),
            serde_json::Value::Null => {}
            // Objects/arrays are structure, not values — they live in the
            // structured block or the log.
            _ => {}
        }
    }
    let mut label = parts.join("  ");
    if let Some(purpose) = purpose_text {
        // Flatten first: the `  `-separator split only works because no value
        // contains a double space (see `split_purpose_tail`), and a multi-line
        // purpose must not break the row's one-line text. Head kept, tail cut
        // — the intent opens the phrase.
        let flat = purpose.split_whitespace().collect::<Vec<_>>().join(" ");
        let shown = elide(&flat, PURPOSE_MAX_COLS, Elide::Head);
        if !label.is_empty() {
            label.push_str("  ");
        }
        label.push_str("purpose ");
        label.push_str(&shown);
    }
    label
}

/// Middle truncation inside a column budget: keep the head and the tail, cut
/// the middle (phi-tui's `elide_head_tail`, budget-corrected — the helper
/// may return three columns wider than head+tail).
///
/// The tail gets about a third of the budget: a command's tail (`| tail -15`,
/// `2>&1`) says what the command really did, while the head only says which
/// program ran.
fn elide_middle(s: &str, max_cols: usize) -> String {
    if s.width() <= max_cols {
        return s.to_string();
    }
    if max_cols <= 3 {
        return ".".repeat(max_cols);
    }
    let tail_cols = ((max_cols - 3) / 3).max(4).min(max_cols - 3);
    let head_cols = max_cols - 3 - tail_cols;
    elide_head_tail(s, head_cols, tail_cols)
}

/// Milliseconds in the unit a human would say: `180000` → `3m`, `12000` →
/// `12s`. Sub-second stays raw (`500ms`) — rounding there would lie.
fn fmt_ms(ms: u64) -> String {
    if ms >= 60_000 && ms.is_multiple_of(60_000) {
        format!("{}m", ms / 60_000)
    } else if ms >= 1_000 && ms.is_multiple_of(1_000) {
        format!("{}s", ms / 1_000)
    } else {
        format!("{ms}ms")
    }
}

/// Human label for a tool-result head when the head is a known status
/// envelope — `display projection only`: `raw` keeps the envelope whole (the
/// fold, selection and copy all read `raw`), this only decides what the meta
/// row spells. Unknown heads come back `None` and render as themselves.
pub(super) fn result_head_label(head: &str) -> Option<String> {
    if let Some(rest) = head
        .strip_prefix("[Command Failed (exit code: ")
        .and_then(|r| r.strip_suffix(")]"))
    {
        return Some(format!("failed (exit {rest})"));
    }
    if let Some(rest) = head
        .strip_prefix("[Command Timed Out after ")
        .and_then(|r| r.strip_suffix("ms]"))
    {
        let secs = rest.parse::<u64>().ok().map(fmt_ms)?;
        return Some(format!("timed out ({secs})"));
    }
    match head {
        "[Command Timed Out]" | "[Tool Timeout]" => Some("timed out".to_string()),
        "[Command Terminated]" => Some("terminated".to_string()),
        _ => None,
    }
}

/// Invocation-line body for a tool call: `tool_name` plus readable arguments.
/// No leading glyph — the renderer draws that from the call's [`ToolState`].
///
/// `max_cols` is the terminal width the row may fill; the argument label is
/// budgeted to the columns left after the `* {prefix}{tool_name}  ` gutter so
/// a lone `command` uses the space the row actually has.
pub(super) fn tool_invocation_text(
    tool_name: &str,
    args_json: &str,
    prefix: &str,
    max_cols: usize,
    workspace_root: &std::path::Path,
) -> String {
    if tool_name == "spawn_agent" {
        return spawn_invocation_text(args_json, prefix)
            .unwrap_or_else(|| format!("{prefix}{tool_name}"));
    }
    let args: serde_json::Value = match serde_json::from_str(args_json) {
        Ok(v) => v,
        Err(_) => return format!("{prefix}{tool_name}"),
    };
    let gutter = 2 + prefix.width() + tool_name.width() + 2;
    let budget = max_cols.saturating_sub(gutter).max(8);
    let label = args_label(tool_name, &args, budget, workspace_root);
    if label.is_empty() {
        format!("{prefix}{tool_name}")
    } else {
        format!("{prefix}{tool_name}  {label}")
    }
}

/// The rewrite announcement a shell result carries as its last line:
/// `[rtk] {original} -> {rewritten}`. `phimint`'s shell policy appends it as
/// one extra text content (`after_call_hint`), so it is always the result's
/// tail.
const RTK_NOTE_PREFIX: &str = "[rtk] ";

/// Move a shell result's trailing rtk announcement out of the result body.
///
/// The note records a rewrite — the command that ran was the one `rtk`
/// produced — a fact about the *call*, not part of the command's answer, so it
/// belongs on the invocation row instead of buried at the end of the fold. The
/// note's original side is the call's own command (this is the same call whose
/// args `args_json` holds), so anchoring on it splits the pair deterministically
/// even when a command itself contains ` -> `. Returns the rewritten command and
/// the body with the note dropped, or `None` when the tail is not a note for
/// this call (no rewrite happened).
pub(super) fn strip_rtk_note(summary: &str, args_json: &str) -> Option<(String, String)> {
    let args: serde_json::Value = serde_json::from_str(args_json).ok()?;
    let original = args.get("command").and_then(serde_json::Value::as_str)?;
    let (body, last) = summary.rsplit_once('\n').unwrap_or(("", summary));
    let rewritten = last
        .strip_prefix(RTK_NOTE_PREFIX)?
        .strip_prefix(original)?
        .strip_prefix(" -> ")?
        .trim();
    if rewritten.is_empty() {
        return None;
    }
    Some((rewritten.to_string(), body.to_string()))
}

/// Redraw an `execute_command` invocation row for the command rtk actually ran.
///
/// Same projection as `ActionStarted` (`tool_invocation_text` +
/// `build_tool_detail`), with `command` replaced by the rewritten form, so the
/// row reads `* execute_command  rtk …`. Returns the row text and the block to
/// re-attach, or `None` when `args_json` is not a shell call carrying a
/// `command` — nothing to swap.
pub(super) fn rewritten_shell_invocation(
    args_json: &str,
    rewritten: &str,
    prefix: &str,
    max_cols: usize,
    workspace_root: &std::path::Path,
) -> Option<(String, Option<LineDetail>)> {
    let mut args: serde_json::Value = serde_json::from_str(args_json).ok()?;
    let obj = args.as_object_mut()?;
    if !obj.contains_key("command") {
        return None;
    }
    obj.insert(
        "command".to_string(),
        serde_json::Value::String(rewritten.to_string()),
    );
    let args_json = serde_json::to_string(&args).ok()?;
    let body = tool_invocation_text(
        "execute_command",
        &args_json,
        prefix,
        max_cols,
        workspace_root,
    );
    let detail = build_tool_detail("execute_command", &args_json, &body);
    Some((format!("* {body}"), detail))
}

/// Budget for the task gist on a `spawn_agent` invocation line, and for the
/// outcome message on its result line.
///
/// **Not** the terminal width: the gist is a label, and a label that
/// re-expands into a paragraph on a wide terminal is the exact dump this line
/// exists to avoid (session 20261006_9264ba3e — four spawn briefs ate the
/// pane). The task brief itself rides the preview ladder, whole, one
/// keypress away.
const SPAWN_GIST_COLS: usize = 56;

/// The task head a spawn invocation line shows, and how it relates to the
/// payload's first line (`MetaHead`), for the fold that carries the brief.
fn spawn_task_head(task: &str) -> (String, MetaHead) {
    let head = task.lines().next().unwrap_or("").trim();
    let gist = one_line(head, SPAWN_GIST_COLS);
    let meta_head = if gist == head {
        MetaHead::Whole
    } else {
        MetaHead::Abbreviated
    };
    (gist, meta_head)
}

/// Compact invocation text for `spawn_agent`: `spawn_agent <name> - <task
/// gist>`. The raw args JSON is a multi-KB dump (the full self-contained
/// task text) — in session 20260904_e6612477 its invisible tail was the dead
/// air of a 20 s LLM call. Name + one task line is all the transcript needs;
/// the fold under the line, the task panel and the tool result carry the rest.
/// `None` → the caller falls back to the generic rendering.
fn spawn_invocation_text(args_json: &str, prefix: &str) -> Option<String> {
    let args: serde_json::Value = serde_json::from_str(args_json).ok()?;
    let name = args.get("task_name").and_then(|v| v.as_str())?;
    let task = args.get("task").and_then(|v| v.as_str()).unwrap_or("");
    let (gist, _) = spawn_task_head(task);
    Some(if gist.is_empty() {
        format!("{prefix}spawn_agent {name}")
    } else {
        format!("{prefix}spawn_agent {name} - {gist}")
    })
}

/// Human label for a `spawn_agent` result.
///
/// The tool answers with structured JSON (`{"agent_path":…,"message":…}`),
/// and a raw JSON row is a machine dump where the transcript wants a fact:
/// whom was spawned, with what capability. The two facts that must never be
/// silent — a recycled registration slot, a read-only degradation — come
/// from the tool's own `message`; the registered-tool list is a dump and
/// rides the fold with the rest of the raw result.
///
/// `None` when the summary is not that shape → the generic head/meta path.
pub(super) fn spawn_result_label(summary: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(summary).ok()?;
    let path = v.get("agent_path").and_then(serde_json::Value::as_str)?;
    let msg = v
        .get("message")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    if path.is_empty() {
        // The spawn failed and the orphan was closed — the message *is* the
        // outcome ("Agent spawned but task delivery failed…").
        return Some(one_line(msg, SPAWN_GIST_COLS));
    }
    let mut facts: Vec<&str> = Vec::new();
    if msg.contains("recycled a finished agent") {
        facts.push("recycled");
    }
    if msg.contains("tools degraded to read-only") {
        facts.push("degraded to read-only");
    } else if let Some(cap) = msg
        .split_once("(tools: ")
        .and_then(|(_, rest)| rest.split([';', ')']).next())
        .map(str::trim)
        .filter(|c| !c.is_empty())
    {
        facts.push(cap);
    }
    if facts.is_empty() {
        Some(format!("spawned {path}"))
    } else {
        Some(format!("spawned {path} ({})", facts.join(", ")))
    }
}

/// Human label for an `execute_command` background-start result.
///
/// The tool answers with structured JSON
/// (`{"background":true,"task_id":…,"message":…}`), and the fact the row
/// exists for is which task id now owns the command — the task panel and
/// `task_output` are keyed on it. The raw result (with the tool's own
/// `message`) rides the fold.
///
/// `None` when the summary is not that shape → the generic head/meta path.
pub(super) fn bg_start_result_label(summary: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(summary).ok()?;
    if v.get("background").and_then(serde_json::Value::as_bool) != Some(true) {
        return None;
    }
    let task_id = v
        .get("task_id")
        .and_then(serde_json::Value::as_str)
        .filter(|id| !id.is_empty())?;
    Some(format!("background task {task_id} started"))
}

/// Prefix for sub-agent output lines (e.g., `[task_name] `).
pub(crate) fn agent_prefix(agent_id: Option<&str>) -> String {
    match agent_id {
        Some(id) if !id.is_empty() => format!("[{id}] "),
        _ => String::new(),
    }
}

/// The tool name a call row names: the first word after the `* ` marker and
/// any `[agent] ` sub-agent prefix — `* [agent] execute_command  args` and the
/// spawn shorthand `* spawn_agent name - gist` both yield their tool name.
fn row_tool_name(text: &str) -> &str {
    let body = text.strip_prefix("* ").unwrap_or(text);
    let body = body
        .strip_prefix('[')
        .and_then(|r| r.split_once("] "))
        .map(|(_, rest)| rest)
        .unwrap_or(body);
    body.split(' ').next().unwrap_or(body)
}

/// Settle the invocation this result belongs to: refill its state, and for a
/// `write_file` overwrite swap the staged written-content block for a real
/// old→new diff (an overwrite is a transformation, so it earns the same
/// always-full diff treatment an edit gets).
///
/// Pairing is by tool name, first-started wins. Parallel calls materialize
/// together and finish in any order, so "the last running row" would settle
/// the *wrong* call — both its state glyph and, for `write_file`, the diff
/// swap. No call id travels on the events, so two same-name parallel calls
/// still pair FIFO.
///
/// Returns whether the result may drop the redundant tool name: only when
/// the name is uninformative — the call's block is all one tool (the name
/// would just echo the call rows) and no prose separates the call from where
/// the result lands. Mixed or far blocks keep the name as their attribution.
pub(super) fn settle_tool_call(
    output: &mut [OutputLine<ShellToken>],
    settled: ToolState,
    details: Option<&serde_json::Value>,
    tool_name: &str,
) -> (bool, Option<usize>) {
    let inv_idx = output
        .iter()
        .position(|l| {
            l.kind == LineKind::Tool
                && l.tool_state == Some(ToolState::Running)
                && row_tool_name(&l.text) == tool_name
        })
        .or_else(|| {
            output
                .iter()
                .position(|l| l.kind == LineKind::Tool && l.tool_state == Some(ToolState::Running))
        });
    let Some(idx) = inv_idx else {
        return (false, None);
    };
    // May the result drop its tool name? Only when the name carries no
    // information: the call's block (the contiguous tool-row run around it)
    // is all one tool — a name repeated there echoes the rows above — and
    // no prose separates the call from where the result lands. A mixed block
    // (parallel `execute_command` + `task_output`) keeps the name on every
    // result: it is the only attribution the interleaved rows leave.
    let mut block_start = idx;
    while block_start > 0
        && matches!(
            output[block_start - 1].kind,
            LineKind::Tool | LineKind::ToolResult
        )
    {
        block_start -= 1;
    }
    let mut block_end = idx + 1;
    while block_end < output.len()
        && matches!(
            output[block_end].kind,
            LineKind::Tool | LineKind::ToolResult
        )
    {
        block_end += 1;
    }
    let homogeneous = output[block_start..block_end]
        .iter()
        .filter(|l| l.kind == LineKind::Tool)
        .all(|l| row_tool_name(&l.text) == tool_name);
    let same_block = homogeneous
        && output[idx + 1..]
            .iter()
            .all(|l| matches!(l.kind, LineKind::Tool | LineKind::ToolResult));
    let inv = &mut output[idx];
    inv.tool_state = Some(settled);

    // Overwrite is a transformation, so it earns a diff. The tool reports
    // `write_mode` + `old_content`; the new content is what we staged on the
    // line at `ActionStarted`.
    let Some(det) = details else {
        return (same_block, Some(idx));
    };
    if det.get("write_mode").and_then(|v| v.as_str()) != Some("overwrite") {
        return (same_block, Some(idx));
    }
    let Some(LineDetail::Folded {
        raw: new_content, ..
    }) = inv.detail.clone()
    else {
        return (same_block, Some(idx));
    };
    let old = det
        .get("old_content")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let path = det
        .get("path")
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .unwrap_or_default();
    let hunks = diff_to_hunks(old, &new_content, 3);
    if !hunks.is_empty() {
        inv.detail = Some(LineDetail::Diff { path, hunks });
    }
    (same_block, Some(idx))
}

/// The human label a conclusion row wears (design §4): the tool's result
/// head re-read as a sentence. Display projection only — `raw` keeps the
/// tool's own answer whole, this only decides what the row spells.
///
/// Shapes pinned from live session logs; anything unrecognised comes back
/// `None` and the caller keeps today's head display (unrecognised heads fall back untouched).
pub(super) fn conclusion_label(tool: &str, summary: &str) -> Option<String> {
    let head = summary.lines().next().unwrap_or("");
    // Labels are fixed UI copy and go English (i18n: the rest of the chrome
    // is English too). Pluralization matches "thinking - N lines".
    fn plural(n: u64, one: &'static str, many: &'static str) -> &'static str {
        if n == 1 { one } else { many }
    }
    match tool {
        // `File: /path/x.md (lines 1-29 of 29)`
        "read_file" => {
            let rest = head.strip_prefix("File: ")?;
            let (path, tail) = rest.split_once(" (lines ")?;
            let n = tail
                .trim_end_matches(')')
                .rsplit_once(" of ")?
                .1
                .parse::<u64>()
                .ok()?;
            let name = std::path::Path::new(path).file_name()?.to_str()?;
            Some(format!("read {name} ({n} {})", plural(n, "line", "lines")))
        }
        // `20 match(es) for 'pattern':`
        "search" => {
            let (n, rest) = head.split_once(" match(es) for '")?;
            let n: u64 = n.trim().parse().ok()?;
            let pattern = rest.strip_suffix("':")?;
            Some(format!(
                "found {n} {} ({pattern})",
                plural(n, "match", "matches")
            ))
        }
        // `Listing '.' (19 files, 20 dirs):`
        "list_files" => {
            let rest = head.strip_prefix("Listing ")?;
            let (path, tail) = rest.split_once(" (")?;
            let n = tail.split_once(" files")?.0.parse::<u64>().ok()?;
            let path = path.trim_matches('\'');
            Some(format!(
                "listed {n} {} ({path})",
                plural(n, "file", "files")
            ))
        }
        // `Repository layout (1 module, 126 files):`
        "repo_map" => {
            let tail = head
                .strip_prefix("Repository layout (")?
                .strip_suffix("):")?;
            let (modules, files) = tail.split_once(", ")?;
            let k = modules
                .split_once(" module")?
                .0
                .trim()
                .parse::<u64>()
                .ok()?;
            let n = files.split_once(" files")?.0.trim().parse::<u64>().ok()?;
            Some(format!(
                "repo map ({} {}, {} {})",
                k,
                plural(k, "module", "modules"),
                n,
                plural(n, "file", "files")
            ))
        }
        _ => None,
    }
}

#[cfg(test)]
mod conclusion_label_tests {
    use super::conclusion_label;

    /// protects: the four high-frequency conclusion labels re-read the real
    /// result heads as sentences (design §4). fails_when: a label drifts
    /// from the pinned form. no_claim: the payload's body.
    #[test]
    fn labels_re_read_the_real_heads() {
        assert_eq!(
            conclusion_label(
                "read_file",
                "File: /a/b/phimint-code-review.md (lines 1-29 of 29)\n     1|---"
            ),
            Some("read phimint-code-review.md (29 lines)".to_string())
        );
        assert_eq!(
            conclusion_label(
                "search",
                "20 match(es) for 'VerifyGate|ledger':\nsrc/x.rs:1: hit"
            ),
            Some("found 20 matches (VerifyGate|ledger)".to_string())
        );
        assert_eq!(
            conclusion_label("list_files", "Listing '.' (19 files, 20 dirs):\n  .git/"),
            Some("listed 19 files (.)".to_string())
        );
        assert_eq!(
            conclusion_label("repo_map", "Repository layout (1 module, 126 files):\n  ./"),
            Some("repo map (1 module, 126 files)".to_string())
        );
    }

    /// protects: an unrecognised head (or a tail tool) falls back to the
    /// caller's stock display instead of guessing (unrecognised heads fall back untouched).
    /// fails_when: the label fn fabricates a sentence out of noise.
    #[test]
    fn unknown_heads_fall_back() {
        assert_eq!(
            conclusion_label("diagnostics", "No LSP server is registered"),
            None
        );
        assert_eq!(conclusion_label("read_file", "weird shape here"), None);
        assert_eq!(conclusion_label("task_output", "any text"), None);
    }
}

#[cfg(test)]
mod invocation_intent_tests {
    use super::*;
    use serde_json::json;

    fn label(args: serde_json::Value, budget: usize) -> String {
        args_label(
            "execute_command",
            &args,
            budget,
            std::path::Path::new("/tmp"),
        )
    }

    fn label_for(tool: &str, args: serde_json::Value, budget: usize) -> String {
        args_label(tool, &args, budget, std::path::Path::new("/tmp"))
    }

    /// protects: the command gets the whole row budget — the purpose no
    /// longer reserves its share first (2026-12-06 revision: purpose moved
    /// to its own grey row, and the old reserve starved the command).
    /// fails_when: the command is middle-cut while the row had room for it
    /// whole. why_new=the reserve is gone.
    #[test]
    fn the_command_gets_the_whole_row_budget() {
        let out = label(
            json!({
                "command": "cargo test --all-features --workspace --all-targets 2>&1 | tail -15",
                "purpose": "再次运行测试确认全绿",
            }),
            72,
        );
        let (cmd, _) = out
            .split_once("  purpose ")
            .expect("purpose rides the tail");
        assert_eq!(
            cmd,
            "cargo test --all-features --workspace --all-targets 2>&1 | tail -15"
        );
    }

    /// protects: a command wider than its row is cut in the MIDDLE (the tail
    /// carries the verdict) and the purpose still survives as the tail
    /// segment the renderer moves under the call. fails_when: the cut drops
    /// the tail, or the purpose is squeezed out.
    #[test]
    fn a_wider_command_keeps_its_tail_and_the_purpose() {
        let out = label(
            json!({
                "command": "cargo test --all-features --workspace --all-targets 2>&1 | tail -15",
                "purpose": "再次运行测试确认全绿",
            }),
            40,
        );
        assert!(out.contains("..."), "the command must be cut: {out}");
        assert!(
            out.contains("tail -15"),
            "the verdict tail must survive: {out}"
        );
        assert!(
            out.trim_end().ends_with("purpose 再次运行测试确认全绿"),
            "the purpose must survive: {out}"
        );
    }

    /// protects: the caption cap — 64 cols (32 CJK chars) is a full intent
    /// phrase, and past it the tail is cut (head kept: the intent opens the
    /// phrase). fails_when: a phrase at the cap is cut, or an over-long one
    /// loses its head. why_new=the cap moved 40 -> 64 with the row move.
    #[test]
    fn the_purpose_caption_cap_is_64_cols() {
        let fits = "目的".repeat(16); // 32 CJK chars = 64 cols exactly
        let out = label(json!({"command": "cargo test", "purpose": &fits}), 120);
        assert!(
            out.trim_end().ends_with(&format!("purpose {fits}")),
            "a phrase at the cap stays whole: {out}"
        );

        let long = "目的".repeat(40); // 80 cols
        let out = label(json!({"command": "cargo test", "purpose": long}), 120);
        assert!(
            out.trim_end()
                .ends_with(&format!("purpose {}...", "目的".repeat(15))),
            "head kept, tail cut: {out}"
        );
    }

    /// protects: the content rule's commit half — a purpose that is the
    /// row's only visible argument (payload tools: code_cell's cell code
    /// never inlines) is the whole label, which is the renderer's signal to
    /// keep it on the call row. fails_when: the lone purpose picks up
    /// padding or a trailing separator.
    #[test]
    fn a_purpose_alone_is_the_whole_label() {
        let out = label_for(
            "code_cell",
            json!({
                "cells": [{"purpose": "why the cell runs", "code": "print(1)"}],
                "purpose": "统计今天各文件上传完成情况",
            }),
            80,
        );
        assert_eq!(out, "purpose 统计今天各文件上传完成情况");
    }

    /// protects: a call without a purpose keeps the old shape — nothing to
    /// show shows nothing. fails_when: an empty `purpose=` shows up.
    #[test]
    fn a_call_without_a_purpose_is_unchanged() {
        let out = label(json!({"command": "cargo test --all"}), 60);
        assert!(!out.contains("purpose"), "{out}");
        assert!(out.starts_with("cargo test"), "{out}");
    }
}

#[cfg(test)]
mod rtk_note_tests {
    use super::{rewritten_shell_invocation, strip_rtk_note};

    /// protects: the trailing `[rtk] original -> rewritten` note is split off
    /// the result body. fails_when: the note survives in the body, or the
    /// rewritten side is wrong.
    #[test]
    fn a_trailing_note_is_split_off() {
        let (rewritten, body) = strip_rtk_note(
            "out\n[rtk] cat log.txt -> rtk read log.txt",
            r#"{"command":"cat log.txt"}"#,
        )
        .expect("note");
        assert_eq!(rewritten, "rtk read log.txt");
        assert_eq!(body, "out");
    }

    /// protects: the split anchors on the call's own command, so an original
    /// containing ` -> ` (which `rtk` does not prefix-copy — `cat` became
    /// `read`) is not mis-split. fails_when: a naive left/right arrow scan.
    #[test]
    fn an_arrow_in_the_original_does_not_confuse_the_split() {
        let (rewritten, _) = strip_rtk_note(
            "body\n[rtk] echo a -> b -> rtk echo a -> b",
            r#"{"command":"echo a -> b"}"#,
        )
        .expect("note");
        assert_eq!(rewritten, "rtk echo a -> b");
    }

    /// protects: a note that is the whole result leaves an empty body.
    #[test]
    fn a_lone_note_leaves_an_empty_body() {
        let (rewritten, body) = strip_rtk_note(
            "[rtk] cat log.txt -> rtk read log.txt",
            r#"{"command":"cat log.txt"}"#,
        )
        .expect("note");
        assert_eq!(rewritten, "rtk read log.txt");
        assert_eq!(body, "");
    }

    /// protects: a result with no note is untouched — the common case where
    /// rtk did not rewrite. fails_when: ordinary output is mistaken for a note.
    #[test]
    fn a_plain_result_has_no_note() {
        let args = r#"{"command":"cat log.txt"}"#;
        assert!(strip_rtk_note("just some output\nmore output", args).is_none());
        assert!(strip_rtk_note("[rtk] no arrow here", args).is_none());
        // A note for a different command (not this call's) is not taken.
        assert!(strip_rtk_note("[rtk] other cmd -> rtk other cmd", args).is_none());
    }

    /// protects: the invocation row is redrawn from the rewritten command,
    /// keeping the `* execute_command  …` shape the call start produced.
    /// fails_when: the row keeps the original command or loses the tool name.
    #[test]
    fn the_row_shows_the_rewritten_command() {
        let (text, _detail) = rewritten_shell_invocation(
            r#"{"command":"cat log.txt"}"#,
            "rtk read log.txt",
            "", // root agent: `agent_prefix(None)`
            80,
            std::path::Path::new("/tmp"),
        )
        .expect("redrawn");
        assert_eq!(text, "* execute_command  rtk read log.txt");
    }

    /// protects: a non-shell payload is not redrawn. fails_when: a missing
    /// `command` is treated as a rewriteable call.
    #[test]
    fn a_payload_without_a_command_is_not_redrawn() {
        assert!(
            rewritten_shell_invocation(
                r#"{"path":"/a/b"}"#,
                "rtk ls",
                "",
                80,
                std::path::Path::new("/tmp"),
            )
            .is_none()
        );
    }
}
