//! Tool-call text projection: invocation labels, result labels, and the
//! structured block a call attaches under its invocation row.

use phi_tui::diff::{diff_to_hunks, diff_to_hunks_indexed};
use phi_tui::lines::{DiffHunk, LineDetail, LineKind, MetaHead, OutputLine, ToolState};
use phi_tui::wrap::one_line;

use crate::theme::ShellToken;

mod annotate;
mod args_label;
use args_label::{args_label, elide_middle, fmt_ms};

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
/// - `Edit` (replace) → [`LineDetail::Diff`] — an edit is a *transformation*,
///   and its evidence is never previewed away. Rendered in full, outside the
///   preview ladder. Two wire shapes feed the same engine: one
///   `old_string`/`new_string` pair, or a batch `edits` array (each entry
///   keeps its `edit_index` for the finish-side real line numbers).
/// - `Edit` (write) → [`LineDetail::Folded`] holding the content being
///   written. A create is an *artifact*, not a transformation: the useful
///   facts are "what shape, how big", so it rides the preview ladder. If the
///   call turns out to be an overwrite, [`crate::app::App::handle_runtime`]
///   swaps this for a real old→new diff — an overwrite *is* a transformation.
/// - `Agent` (spawn) → [`LineDetail::Folded`] holding the task brief. Also an
///   artifact (a briefing, not a change): the row keeps a gist of the head,
///   the brief rides the ladder, whole.
/// - `Shell` → [`LineDetail::Folded`] holding the command, but only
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
    // `Agent` spawn → the task brief. An artifact like written content: what
    // matters at a glance is "who, roughly what", so the invocation row keeps
    // the gist and the brief rides the preview ladder, whole.
    let is_spawn = tool_name == "SpawnAgent"
        || (tool_name == "Agent" && args.get("action").and_then(|v| v.as_str()) == Some("spawn"));
    if is_spawn {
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
    // `Shell` → the command pays back its elided tail. The row renders the
    // command flattened and middle-elided to the row budget; the fold marks
    // that head *abbreviated* so full expansion restores the whole line. When
    // the row already holds the command whole there is nothing to pay back
    // and the block would only echo the row.
    if tool_name == "Shell" {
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
        "Edit" => {
            let mode = args
                .get("mode")
                .and_then(|v| v.as_str())
                .unwrap_or("replace");
            match mode {
                "replace" => {
                    // Two wire shapes, one engine: a single
                    // `old_string`/`new_string` pair, or a batch `edits` array
                    // (`old_text`/`new_text` entries).
                    let mut all_hunks: Vec<DiffHunk> = Vec::new();
                    if let (Some(old), Some(new)) = (args.get("old_string"), args.get("new_string"))
                    {
                        let old_text = old.as_str().unwrap_or("");
                        let new_text = new.as_str().unwrap_or("");
                        if !old_text.is_empty() {
                            let mut hunks = diff_to_hunks_indexed(old_text, new_text, 3, 0);
                            annotate::annotate(&mut hunks, old_text, new_text, &path);
                            all_hunks.extend(hunks);
                        }
                    } else if let Some(edits) = args.get("edits").and_then(|v| v.as_array()) {
                        for (i, edit) in edits.iter().enumerate() {
                            let old_text = edit.get("old_text")?.as_str()?;
                            let new_text = edit.get("new_text")?.as_str()?;
                            if old_text.is_empty() {
                                continue;
                            }
                            let mut hunks = diff_to_hunks_indexed(old_text, new_text, 3, i);
                            annotate::annotate(&mut hunks, old_text, new_text, &path);
                            all_hunks.extend(hunks);
                        }
                    }
                    if all_hunks.is_empty() {
                        return None;
                    }
                    Some(LineDetail::Diff {
                        path,
                        hunks: all_hunks,
                    })
                }
                "write" => {
                    let content = args.get("content").and_then(|v| v.as_str())?;
                    if content.is_empty() {
                        return None;
                    }
                    Some(LineDetail::Folded {
                        raw: content.to_string(),
                        line_count: content.lines().count(),
                        char_count: content.chars().count(),
                        duration_secs: None,
                        // The meta row is the invocation (`* Edit <path>`); it
                        // says nothing about the content, so the body owns every row.
                        meta_head: MetaHead::None,
                    })
                }
                // `patch` is one V4A body touching N files — no single-file
                // block to stage. The result head carries the per-file facts.
                _ => None,
            }
        }
        _ => None,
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
pub(crate) fn tool_invocation_text(
    tool_name: &str,
    args_json: &str,
    prefix: &str,
    max_cols: usize,
    workspace_root: &std::path::Path,
) -> String {
    let parsed: Option<serde_json::Value> = serde_json::from_str(args_json).ok();
    let is_spawn = tool_name == "SpawnAgent"
        || (tool_name == "Agent"
            && parsed
                .as_ref()
                .and_then(|a| a.get("action"))
                .and_then(|v| v.as_str())
                == Some("spawn"));
    if is_spawn {
        return spawn_invocation_text(tool_name, args_json, prefix, max_cols)
            .unwrap_or_else(|| format!("{prefix}{tool_name}"));
    }
    let args: serde_json::Value = match parsed {
        Some(v) => v,
        None => return format!("{prefix}{tool_name}"),
    };
    let gutter = 2 + phi_tui::width::str_width(prefix) + phi_tui::width::str_width(tool_name) + 2;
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

/// Redraw a `Shell` invocation row for the command rtk actually ran.
///
/// Same projection as `ActionStarted` (`tool_invocation_text` +
/// `build_tool_detail`), with `command` replaced by the rewritten form, so the
/// row reads `* Shell  rtk …`. Returns the row text and the block to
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
    let body = tool_invocation_text("Shell", &args_json, prefix, max_cols, workspace_root);
    let detail = build_tool_detail("Shell", &args_json, &body);
    Some((format!("* {body}"), detail))
}

/// Budget for the outcome message on a `SpawnAgent` result line.
///
/// **Not** the terminal width: the outcome is a label, and a label that
/// re-expands into a paragraph on a wide terminal is the exact dump this line
/// exists to avoid (session 20261006_9264ba3e — four spawn briefs ate the
/// pane). The task brief itself rides the preview ladder, whole, one
/// keypress away. (The invocation row's head stopped using this cap on
/// 2026-12-25 — it now follows the Shell row budget.)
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

/// Compact invocation text for `SpawnAgent`: `spawn_agent <name> - <task
/// head>  purpose …`. The raw args JSON is a multi-KB dump (the full
/// self-contained task text) — in session 20260904_e6612477 its invisible
/// tail was the dead air of a 20 s LLM call. Name + one task line is all the
/// transcript needs; the fold under the line, the task panel and the tool
/// result carry the rest. `None` → the caller falls back to the generic
/// rendering.
///
/// 2026-12-25: the head now rides WHOLE (flattened) — the row face elides it
/// to the row budget exactly like a Shell command, instead of the old 56-col
/// gist cap that cut subagent rows far earlier than Shell rows on the same
/// screen. The purpose rides the same `  purpose …` tail contract as the
/// generic label (`args_label`), so it lands on its own grey caption row.
fn spawn_invocation_text(
    tool_name: &str,
    args_json: &str,
    prefix: &str,
    max_cols: usize,
) -> Option<String> {
    let args: serde_json::Value = serde_json::from_str(args_json).ok()?;
    let name = args.get("task_name").and_then(|v| v.as_str())?;
    let task = args.get("task").and_then(|v| v.as_str()).unwrap_or("");
    let head = task.lines().next().unwrap_or("").trim();
    let flat_head = head.split_whitespace().collect::<Vec<_>>().join(" ");
    // The head gets the row's budget and the Shell command's cut (middle:
    // head and tail both survive) — one row, and a row that fills the
    // terminal like every other tool row.
    // TWO spaces after the tool name — `split_tool_body`'s parser contract.
    // One space swallowed the whole `name - head` into `who` (never elided →
    // the overlong rows) and pushed the purpose tail into the lone-purpose
    // case (no caption row).
    let gutter = 2
        + phi_tui::width::str_width(prefix)
        + phi_tui::width::str_width(tool_name)
        + 2
        + phi_tui::width::str_width(name)
        + 3; // " - "
    let budget = max_cols.saturating_sub(gutter).max(8);
    let shown = elide_middle(&flat_head, budget);
    let mut row = if shown.is_empty() {
        format!("{prefix}{tool_name}  {name}")
    } else {
        format!("{prefix}{tool_name}  {name} - {shown}")
    };
    // The purpose is the call's WHY (C 域 §3.1) — same tail contract as the
    // generic label, capped as a phrase (mirrors `args_label`'s cap).
    const PURPOSE_MAX_COLS: usize = 64;
    let purpose = args
        .get("purpose")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| one_line(s, PURPOSE_MAX_COLS))
        .filter(|s| !s.is_empty());
    if let Some(p) = purpose {
        row.push_str("  purpose ");
        row.push_str(&p);
    }
    Some(row)
}

/// Human label for a `SpawnAgent` result.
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

/// Human label for an `Shell` background-start result.
///
/// The tool answers with structured JSON
/// (`{"started":true,"background":true,"pid":…,"output_file":…}`), and the
/// fact the row exists for is the run's handles — the raw result rides the
/// fold. User vocabulary ("task") is fine here: this row is the user's face;
/// the agent-facing payload carries no task bookkeeping at all.
///
/// `None` when the summary is not that shape → the generic head/meta path.
pub(super) fn bg_start_result_label(summary: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(summary).ok()?;
    if v.get("background").and_then(serde_json::Value::as_bool) != Some(true) {
        return None;
    }
    let started = v.get("started").and_then(serde_json::Value::as_bool) == Some(true);
    if !started {
        return None;
    }
    match v.get("pid").and_then(serde_json::Value::as_u64) {
        Some(pid) => Some(format!("background task started (pid {pid})")),
        None => Some("background task started".to_string()),
    }
}

/// Prefix for sub-agent output lines (e.g., `[task_name] `).
pub(crate) fn agent_prefix(agent_id: Option<&str>) -> String {
    match agent_id {
        Some(id) if !id.is_empty() => format!("[{id}] "),
        _ => String::new(),
    }
}

/// The tool name a call row names: the first word after the `* ` marker and
/// any `[agent] ` sub-agent prefix — `* [agent] Shell  args` and the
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
/// `Edit` overwrite swap the staged written-content block for a real
/// old→new diff (an overwrite is a transformation, so it earns the same
/// always-full diff treatment an edit gets).
///
/// Pairing is by tool name, first-started wins. Parallel calls materialize
/// together and finish in any order, so "the last running row" would settle
/// the *wrong* call — both its state glyph and, for `Edit`, the diff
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
    // (parallel `Shell` + `Edit`) keeps the name on every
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

    let Some(det) = details else {
        return (same_block, Some(idx));
    };
    // A replace that reported both contents swaps its snippet diff for the
    // real file diff — context rows and true old/new numbers (the same
    // transformation-evidence treatment the overwrite below gets).
    if let (Some(old), Some(new)) = (
        det.get("old_content").and_then(|v| v.as_str()),
        det.get("new_content").and_then(|v| v.as_str()),
    ) {
        if let Some(LineDetail::Diff { path, hunks: _ }) = inv.detail.clone() {
            let mut fresh = diff_to_hunks(old, new, 3);
            annotate::annotate(&mut fresh, old, new, &path);
            if !fresh.is_empty() {
                inv.detail = Some(LineDetail::Diff { path, hunks: fresh });
            }
        }
        return (same_block, Some(idx));
    }
    // Overwrite is a transformation, so it earns a diff. The tool reports
    // `write_mode` + `old_content`; the new content is what we staged on the
    // line at `ActionStarted`.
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
    let mut hunks = diff_to_hunks(old, &new_content, 3);
    annotate::annotate(&mut hunks, old, &new_content, &path);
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
        "Read" => {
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
        "ListFiles" => {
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
        "RepoMap" => {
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

/// The result row's display projection: the body that follows the `<` marker
/// and the fold the preview ladder expands under it.
///
/// One projection for two consumers — the live `ActionFinished` path and the
/// resume replay — so the replayed row can never drift from the row the user
/// saw live (the replay simply drops the fold: Ctrl+O history is not
/// resumed). The label chain is the live precedence: a spawn/background
/// answer states its fact (`spawn_result_label`/`bg_start_result_label`), a
/// recognised head becomes a conclusion sentence (`conclusion_label`), and
/// anything else keeps its own head line (`result_head_label` else
/// `one_line`). `same_block` is the live `settle_tool_call` verdict: the
/// result may drop the redundant tool name only when the call's block is all
/// one tool and no prose separates the two.
pub(crate) fn result_row_projection(
    tool_name: &str,
    summary: &str,
    same_block: bool,
    max_cols: usize,
) -> (String, Option<LineDetail>) {
    if let Some(label) = spawn_result_label(summary).or_else(|| bg_start_result_label(summary)) {
        let body = if same_block {
            label
        } else {
            format!("{tool_name}  {label}")
        };
        // A spawn/bg answer is a label row by contract — the raw result
        // always rides the fold (`MetaHead::None`: the row is a label, not
        // the payload's head).
        let raw = summary.to_string();
        let detail = Some(LineDetail::Folded {
            line_count: raw.lines().count(),
            char_count: raw.chars().count(),
            duration_secs: None,
            raw,
            meta_head: MetaHead::None,
        });
        return (body, detail);
    }
    // Fold only when there is something to fold: a lone short line stays a
    // plain line. `raw` keeps the tool's own answer whole and unrewritten.
    let raw = summary.to_string();
    let line_count = raw.lines().count();
    let char_count = raw.chars().count();
    let folds = !raw.is_empty() && (line_count > 1 || char_count > max_cols);
    if let Some(label) = conclusion_label(tool_name, summary) {
        // The conclusion label replaces the machine head; `raw` still owns
        // every row from the first (`MetaHead::None`) — expansion is the
        // tool's own words.
        let detail = folds.then_some(LineDetail::Folded {
            raw,
            line_count,
            char_count,
            duration_secs: None,
            meta_head: MetaHead::None,
        });
        return (label, detail);
    }
    // The meta row is the answer's head (`  < head`), abbreviated to the
    // line budget — record which, so the ladder neither draws the head twice
    // nor loses the truncated tail at full expansion.
    let head = raw.lines().next().unwrap_or("");
    let s = match result_head_label(head) {
        // A status envelope's head is machine shorthand
        // (`[Command Failed (exit code: 1)]`); the meta row projects it to a
        // human label (`failed (exit 1)`) while `raw` keeps the envelope
        // whole.
        Some(label) => label,
        None => one_line(head, max_cols),
    };
    let meta_head = if s == head {
        MetaHead::Whole
    } else {
        MetaHead::Abbreviated
    };
    // When the result sits in its call's block the tool name is already on
    // the line above — repeating it is chrome, not content. Far
    // (prose-separated) results carry the name so the attachment stays
    // readable.
    let body = if s.is_empty() {
        if same_block {
            String::new()
        } else {
            tool_name.to_string()
        }
    } else if same_block {
        s
    } else {
        format!("{tool_name}  {s}")
    };
    let detail = folds.then_some(LineDetail::Folded {
        raw,
        line_count,
        char_count,
        duration_secs: None,
        meta_head,
    });
    (body, detail)
}

#[cfg(test)]
#[path = "tool_text/conclusion_label_tests.rs"]
mod conclusion_label_tests;

#[cfg(test)]
#[path = "tool_text/invocation_intent_tests.rs"]
mod invocation_intent_tests;

#[cfg(test)]
#[path = "tool_text/rtk_note_tests.rs"]
mod rtk_note_tests;
