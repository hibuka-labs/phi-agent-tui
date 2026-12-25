//! The face of a tool row: the liveness law (running stays lit, a settled act
//! recedes, a failure stays loud — atomcode borrow 2026-11-28) and the
//! truncation hint naming where the rest lives (claw-code provenance borrow).

use super::super::*;
use crate::app::TuiEvent;
use phi_agent::{RuntimeEvent, SessionId};
use phi_tui::lines::{LineKind, OutputLine, ToolState};

fn started(tool: &str, args: serde_json::Value) -> RuntimeEvent {
    RuntimeEvent::ActionStarted {
        session_id: SessionId::new(1),
        tool_name: tool.to_string(),
        args_json: args.to_string(),
        agent_id: None,
        trace_id: None,
    }
}

fn finished(tool: &str, summary: &str, denied: bool) -> RuntimeEvent {
    RuntimeEvent::ActionFinished {
        session_id: SessionId::new(1),
        tool_name: tool.to_string(),
        summary: summary.to_string(),
        denied,
        details: None,
        agent_id: None,
        trace_id: None,
    }
}

/// One settled call, one denied call, one still running.
fn liveness_app() -> App {
    let mut app = App::new();
    app.push_system("start");
    app.handle_event(TuiEvent::Runtime(started(
        "edit_file",
        serde_json::json!({"path": "a.rs"}),
    )));
    app.handle_event(TuiEvent::Runtime(finished("edit_file", "done", false)));
    app.handle_event(TuiEvent::Runtime(started(
        "Memory",
        serde_json::json!({"key": "stale"}),
    )));
    app.handle_event(TuiEvent::Runtime(finished("Memory", "denied", true)));
    app.handle_event(TuiEvent::Runtime(started(
        "ListFiles",
        serde_json::json!({"path": "src/"}),
    )));
    app
}

fn name_run(runs: &[(String, ratatui::style::Color)], needle: &str) -> ratatui::style::Color {
    runs.iter()
        .find(|(t, _)| t.contains(needle))
        .unwrap_or_else(|| panic!("no run for {needle:?} in {runs:?}"))
        .1
}

/// protects: the liveness law on the call row — the running name is lit
/// (cyan), the settled name drops the running hue to prose weight (the act is
/// history; its args stay muted detail), and a denied name never greys (a
/// break stays loud). fails_when: history and now look alike, or a failure
/// dims into the background. no_claim: glyph colours (tool_state_style pins
/// those).
#[test]
fn settled_rows_recede_and_running_rows_stay_lit() {
    let mut app = liveness_app();
    let settled = snapshot_row_colors(&mut app, 110, 24, "edit_file");
    let denied = snapshot_row_colors(&mut app, 110, 24, "Memory");
    let running = snapshot_row_colors(&mut app, 110, 24, "ListFiles");
    assert_eq!(
        name_run(&settled, "edit_file"),
        ratatui::style::Color::Reset,
        "settled drops the running hue: {settled:?}"
    );
    assert_eq!(
        name_run(&running, "ListFiles"),
        ratatui::style::Color::Cyan,
        "running stays lit: {running:?}"
    );
    assert_eq!(
        name_run(&denied, "Memory"),
        ratatui::style::Color::Red,
        "a failure stays loud: {denied:?}"
    );
}

/// protects: a truncated result says where the rest lives (claw-code
/// provenance borrow) — the tier cycle is one key away. fails_when: the
/// ladder hint drops its promise and reads like data loss.
#[test]
fn the_truncation_hint_names_where_the_rest_lives() {
    let mut app = App::new();
    app.handle_event(TuiEvent::Runtime(started(
        "search_files",
        serde_json::json!({"pattern": "TODO"}),
    )));
    app.handle_event(TuiEvent::Runtime(finished(
        "search_files",
        "head line\nalpha\nbeta\ngamma\ndelta\nepsilon",
        false,
    )));
    app.result_tier = ResultTier::Default;
    let text = snapshot_text(&mut app, 80, 20);
    assert!(text.contains("... +"), "the ladder hint missing:\n{text}");
    assert!(
        text.contains("Ctrl+E"),
        "the hint must name where the rest lives:\n{text}"
    );
}

/// protects: a long command stays one row and keeps both ends (codex
/// borrow) — the verdict tail survives the cut — and Expanded brings the
/// whole command back (expansion never hides text). fails_when: the call
/// row wraps into a wall, or the cut drops the tail. no_claim: the exact
/// column split.
#[test]
fn a_long_command_stays_one_row_and_keeps_both_ends() {
    let mut app = App::new();
    app.push_system("start");
    // Longer than the 200-col window below, marker firmly mid-string.
    let cmd = format!(
        "cd /repo && {} && echo MIDDLE_MARKER && {} | wc -l",
        (0..8)
            .map(|i| format!("echo step{i}"))
            .collect::<Vec<_>>()
            .join(" && "),
        (0..8)
            .map(|i| format!("echo tail{i}"))
            .collect::<Vec<_>>()
            .join(" && "),
    );
    app.transcript.push(OutputLine {
        text: format!("* execute_command  {cmd}"),
        kind: LineKind::Tool,
        tool_state: Some(ToolState::Done),
        process: false,
        ..Default::default()
    });
    let text = snapshot_text(&mut app, 200, 24);
    let row = text
        .lines()
        .find(|l| l.contains("execute_command"))
        .expect("call row missing");
    assert!(row.contains("cd /repo &&"), "head kept: {row}");
    assert!(row.contains("| wc -l"), "verdict tail kept: {row}");
    assert!(row.contains("..."), "the cut is marked: {row}");
    assert!(!row.contains("MIDDLE_MARKER"), "the middle is cut: {row}");

    app.result_tier = ResultTier::Expanded;
    let text = snapshot_text(&mut app, 200, 24);
    assert!(
        text.contains("MIDDLE_MARKER"),
        "expansion never hides text:\n{text}"
    );
}

/// protects: the purpose is the call's WHY on its own grey caption row right
/// under the call (2026-12-06 revision: it used to ride the row tail and
/// fight the command for columns). fails_when: purpose shares the call row
/// with the command, the caption lands anywhere but the row under the call,
/// or the caption is not grey.
#[test]
fn purpose_rides_its_own_row_under_the_call() {
    let mut app = App::new();
    app.push_system("start");
    app.handle_event(TuiEvent::Runtime(started(
        "execute_command",
        serde_json::json!({
            "command": "grep -rn Pigear /Users | cut -c1-160",
            "purpose": "定位后端上传三个命令的处理类",
        }),
    )));
    let text = snapshot_text(&mut app, 100, 20);
    let lines: Vec<&str> = text.lines().collect();
    let i = lines
        .iter()
        .position(|l| l.contains("execute_command"))
        .expect("call row missing");
    assert!(
        !lines[i].contains("purpose"),
        "the call row keeps only the command: {}",
        lines[i]
    );
    assert!(
        i + 1 < lines.len() && lines[i + 1].contains("purpose 定位后端上传三个命令的处理类"),
        "the caption is the row right under the call: {:?}",
        &lines[i..lines.len().min(i + 2)]
    );
    let runs = snapshot_row_colors(&mut app, 100, 20, "purpose ");
    assert_eq!(
        name_run(&runs, "purpose "),
        ratatui::style::Color::Gray,
        "the caption is grey: {runs:?}"
    );
}

/// protects: the content rule's render half — when the purpose is the row's
/// only visible argument (payload tools: code_cell's cell code never inlines)
/// it stays on the call row, so the call never renders as a bare title above
/// a caption. fails_when: the split over-fires and drops a lone purpose under
/// the row. why_new=the split's off-switch. The merged label face
/// (2026-12-18): code_cell's phrase is the cell's own `purpose`.
#[test]
fn a_purpose_alone_stays_on_the_call_row() {
    let mut app = App::new();
    app.push_system("start");
    app.handle_event(TuiEvent::Runtime(started(
        "code_cell",
        serde_json::json!({
            "cells": [{"purpose": "why the cell runs", "code": "print(1)"}],
        }),
    )));
    let text = snapshot_text(&mut app, 100, 20);
    let lines: Vec<&str> = text.lines().collect();
    let i = lines
        .iter()
        .position(|l| l.contains("code_cell"))
        .expect("call row missing");
    assert!(
        lines[i].contains("purpose why the cell runs"),
        "the lone purpose stays on the call row: {}",
        lines[i]
    );
    if let Some(next) = lines.get(i + 1) {
        assert!(
            !next.contains("purpose "),
            "no caption row under a lone purpose: {next}"
        );
    }
}

/// protects: code_cell's merged label face (2026-12-18) — the row's phrase
/// reads off the cell, legacy `intent` alias included. fails_when: the row
/// goes anonymous on the merged face or drops the alias.
#[test]
fn a_code_cell_row_reads_the_label_off_the_cell() {
    let mut app = App::new();
    app.push_system("start");
    app.handle_event(TuiEvent::Runtime(started(
        "code_cell",
        serde_json::json!({"cells": [{"intent": "legacy label", "code": "print(1)"}]}),
    )));
    let text = snapshot_text(&mut app, 100, 20);
    let row = text
        .lines()
        .find(|l| l.contains("code_cell"))
        .expect("call row missing");
    assert!(
        row.contains("purpose legacy label"),
        "the alias still labels the row: {row}"
    );
}

/// protects: an Agent spawn row rides the Shell row's two courtesies — the
/// purpose splits onto its own grey caption row (the two-space contract of
/// `split_tool_body`), and the head is elided to the row budget instead of
/// swallowing the whole line (2026-12-25 rollout: a one-space join fed the
/// whole `name - head` to `who`, which is never elided — overlong rows, and
/// the purpose tail read as a lone purpose so no caption appeared).
/// fails_when=the purpose rides inline on the call row, or the head runs
/// past the row width.
#[test]
fn agent_spawn_rows_split_the_purpose_and_stay_inside_the_row() {
    let mut app = App::new();
    app.set_wrap_width(80);
    let head = "分析".repeat(40); // 160 display cols — over any row budget
    app.handle_event(TuiEvent::Runtime(started(
        "Agent",
        serde_json::json!({
            "action": "spawn",
            "purpose": "看 LSP 模块",
            "task_name": "lsp-core",
            "task": format!("{head}\n第二行"),
        }),
    )));
    let snap = snapshot_text(&mut app, 80, 24);
    let rows: Vec<&str> = snap.lines().collect();
    let i = rows
        .iter()
        .position(|r| r.contains("lsp-core"))
        .expect("call row present");
    assert!(
        phi_tui::width::str_width(rows[i]) <= 80,
        "row overflows: {:?}",
        rows[i]
    );
    assert!(!rows[i].contains(&head), "head dumped whole: {:?}", rows[i]);
    assert!(
        rows[i + 1].trim_start().starts_with("purpose "),
        "the purpose must be its own caption row: {:?}",
        &rows[i..(i + 2).min(rows.len())]
    );
}
