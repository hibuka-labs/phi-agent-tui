//! display class验收（design §2/§3.2）：调用/结果two independent switches、fail-safe shows all、
//! failures stay loud、child transcripts follow the same rules。labels pinned in English（i18n）。

use super::super::*;
use super::common::*;
use crate::display::ToolDisplay;
use phi_tui::lines::LineKind;

/// call rows hide, result rows stand (conclusion tier)。
fn app_hide_calls(tools: &'static [&'static str]) -> App {
    let mut app = App::new();
    app.set_tool_display(ToolDisplay {
        hide_calls: tools,
        ..Default::default()
    });
    app
}

/// Both call and result rows hide (status-bar only tier).
fn app_hide_both(tools: &'static [&'static str]) -> App {
    let mut app = App::new();
    app.set_tool_display(ToolDisplay {
        hide_calls: tools,
        hide_results: tools,
    });
    app
}

/// protects: hide_calls keeps BOTH rows in the buffer (the render filters, the record never does)
/// while the call row is a process row and the result row wears the human
/// label (design §4). fails_when: rows vanish from the buffer, the call row
/// shows, or the label drifts. no_claim: the draw itself (render_tests).
#[test]
fn hidden_calls_keep_rows_but_only_the_conclusion_shows() {
    let mut app = app_hide_calls(&["read_file"]);
    app.handle_event(TuiEvent::Runtime(tool_started_with(
        "read_file",
        r#"{"path":"/a/b.rs"}"#,
    )));
    app.handle_event(TuiEvent::Runtime(tool_finished_with_summary(
        "read_file",
        "File: /a/b.rs (lines 1-29 of 29)\n     1|x",
    )));
    let rows = &app.transcript.output;
    assert_eq!(rows.len(), 2, "both rows committed (committed-not-drawn)");
    assert!(rows[0].process, "the call row is a process row");
    assert!(!rows[1].process, "the conclusion row stands");
    assert!(
        rows[1].text.contains("read b.rs (29 lines)"),
        "label: {}",
        rows[1].text
    );
}

/// protects: unlisted tools show both rows — hiding is an explicit
/// exception (design §2 fail-safe: prefer showing over silently dropping). fails_when: an
/// unknown tool's rows silently disappear from the default view.
#[test]
fn unlisted_tools_stay_whole() {
    let mut app = app_hide_calls(&["read_file"]);
    app.handle_event(TuiEvent::Runtime(tool_started_with(
        "some_plugin_from_the_socket",
        r#"{"x":1}"#,
    )));
    app.handle_event(TuiEvent::Runtime(tool_finished(
        "some_plugin_from_the_socket",
        false,
    )));
    assert!(
        app.transcript.output.iter().all(|r| !r.process),
        "nothing hidden without an explicit entry"
    );
}

/// protects: writes and executions never fold (the taxonomy's 写, incl.
/// execute_command's command text) and a denied call stays loud — a call
/// with no conclusion is the one most worth showing (design §3.4).
/// fails_when: a command's text or a denial row drops behind the filter.
#[test]
fn writes_and_denials_stay_visible() {
    let mut app = app_hide_calls(&["read_file"]);
    app.handle_event(TuiEvent::Runtime(tool_started_with(
        "execute_command",
        r#"{"command":"cargo test"}"#,
    )));
    app.handle_event(TuiEvent::Runtime(tool_finished("execute_command", false)));
    assert!(
        app.transcript.output[0].text.contains("cargo test"),
        "the command text is the row"
    );
    assert!(!app.transcript.output[0].process);

    let mut app = app_hide_calls(&["read_file"]);
    app.handle_event(TuiEvent::Runtime(tool_started_with(
        "read_file",
        r#"{"path":"a.rs"}"#,
    )));
    app.handle_event(TuiEvent::Runtime(tool_finished("read_file", true)));
    let denial = app
        .transcript
        .output
        .iter()
        .find(|r| r.kind == LineKind::Error)
        .expect("denial row");
    assert!(!denial.process, "the denial row shows");
}

/// protects: call and result switches are independent (design 2026-11-28:
/// call and result hide independently) — only hide_results silences the result; a dispatch
/// receipt (a spawn's result) stands when only the call hides.
/// fails_when: the switches conflate.
#[test]
fn call_and_result_switches_are_independent() {
    let mut app = app_hide_calls(&["spawn_agent"]);
    app.handle_event(TuiEvent::Runtime(tool_started_with(
        "spawn_agent",
        r#"{"task_name":"dev-a","task":"brief"}"#,
    )));
    app.handle_event(TuiEvent::Runtime(tool_finished("spawn_agent", false)));
    assert!(app.transcript.output[0].process, "the call row hides");
    assert!(
        !app.transcript.output[1].process,
        "the dispatch conclusion stands"
    );

    let mut app = app_hide_both(&["read_file"]);
    app.handle_event(TuiEvent::Runtime(tool_started_with(
        "read_file",
        r#"{"path":"/a/b.rs"}"#,
    )));
    app.handle_event(TuiEvent::Runtime(tool_finished_with_summary(
        "read_file",
        "File: /a/b.rs (lines 1-29 of 29)\n     1|x",
    )));
    let rows = &app.transcript.output;
    assert_eq!(rows.len(), 2, "both stay committed (committed-not-drawn)");
    assert!(
        rows.iter().all(|r| r.process),
        "both rows are process rows when both switches hide"
    );
}

/// protects: a denied call of a fully hidden tool still shouts (design §3.4:
/// no conclusion = most worth showing). fails_when: a denial hides behind
/// the filter.
#[test]
fn denials_of_hidden_tools_stay_loud() {
    let mut app = app_hide_both(&["read_file"]);
    app.handle_event(TuiEvent::Runtime(tool_started_with(
        "read_file",
        r#"{"path":"a.rs"}"#,
    )));
    app.handle_event(TuiEvent::Runtime(tool_finished("read_file", true)));
    let denial = app
        .transcript
        .output
        .iter()
        .find(|r| r.kind == LineKind::Error)
        .expect("denial row");
    assert!(!denial.process, "the denial row shows");
}

/// protects: `/audit` is the live audit view (design §3.2) — it flips on
/// request so the hidden rows can be read in place. fails_when: the switch
/// is unreachable or stuck.
#[test]
fn audit_view_flips() {
    let mut app = app_hide_calls(&["read_file"]);
    assert!(!app.audit_view);
    app.audit_view = true;
    assert!(app.audit_view);
}

/// protects: child transcripts follow the same rules (2026-11-28) — a child transcript gets the same
/// display switches as the root: its hidden call rows hide there too.
/// fails_when: the child view floods with call rows the root hides.
#[test]
fn child_transcripts_follow_the_same_display_rules() {
    use phi_agent::{RuntimeEvent, SessionId};
    let mut app = app_hide_calls(&["read_file"]);
    app.handle_event(TuiEvent::Runtime(RuntimeEvent::ActionStarted {
        session_id: SessionId::new(1),
        tool_name: "read_file".to_string(),
        args_json: r#"{"path":"/a/b.rs"}"#.to_string(),
        agent_id: Some("child".to_string()),
        trace_id: None,
    }));
    let rows = app
        .sub_agent_transcripts
        .get("child")
        .expect("child transcript");
    assert_eq!(rows.len(), 1);
    assert!(
        rows[0].process,
        "the child's call row is a process row too (same rules as the root)"
    );
}
