//! The face of a tool row: the liveness law (running stays lit, a settled act
//! recedes, a failure stays loud — atomcode borrow 2026-11-28) and the
//! truncation hint naming where the rest lives (claw-code provenance borrow).

use super::super::*;
use crate::app::TuiEvent;
use phi_agent::{RuntimeEvent, SessionId};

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
        "memory_delete",
        serde_json::json!({"key": "stale"}),
    )));
    app.handle_event(TuiEvent::Runtime(finished("memory_delete", "denied", true)));
    app.handle_event(TuiEvent::Runtime(started(
        "list_files",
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
    let denied = snapshot_row_colors(&mut app, 110, 24, "memory_delete");
    let running = snapshot_row_colors(&mut app, 110, 24, "list_files");
    assert_eq!(
        name_run(&settled, "edit_file"),
        ratatui::style::Color::Reset,
        "settled drops the running hue: {settled:?}"
    );
    assert_eq!(
        name_run(&running, "list_files"),
        ratatui::style::Color::Cyan,
        "running stays lit: {running:?}"
    );
    assert_eq!(
        name_run(&denied, "memory_delete"),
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
        "head line\nalpha\nbeta\ngamma",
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
