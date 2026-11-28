//! The box-handoff (design §19): the boxed thinking panel holds its last
//! thought open until the next visible row — hidden rows never hand off, the
//! turn end or a terminal too small for the panel force the fold.

use super::super::*;
use crate::app::{AgentStatus, Phase, SubAgentState, SubAgentStatus, TuiEvent};
use phi_agent::{RuntimeEvent, SessionId};
use phi_tui::lines::{LineDetail, LineKind, MetaHead, OutputLine};

fn fold_row(raw: &str) -> OutputLine<ShellToken> {
    OutputLine {
        spans: None,
        original: None,
        detail: Some(LineDetail::Folded {
            raw: raw.to_string(),
            line_count: raw.lines().count(),
            char_count: raw.chars().count(),
            duration_secs: Some(3),
            meta_head: MetaHead::None,
        }),
        text: raw.lines().next().unwrap_or("").to_string(),
        kind: LineKind::Thought,
        tool_state: None,
        process: false,
    }
}

fn hidden_row(text: &str) -> OutputLine<ShellToken> {
    OutputLine {
        text: text.to_string(),
        kind: LineKind::Tool,
        process: true,
        ..Default::default()
    }
}

/// A settled thought followed by an invisible read stretch: the box holds,
/// the fold summary stands down.
fn held_app() -> App {
    let mut app = App::new();
    app.push_system("session start");
    app.transcript
        .push(fold_row("we need to widen the search first"));
    app.transcript.push(hidden_row("* read_file  a.rs"));
    app.transcript.push(hidden_row("  < read a.rs (12 lines)"));
    app.status = AgentStatus::Running {
        phase: Phase::Thinking,
    };
    app
}

/// protects: the box holds the full text while only hidden rows follow, and
/// hands off — fold summary up, raw gone — when a visible row arrives
/// (design §19: 以下一个交互点的出现再消失). fails_when: the box folds
/// across a hidden stretch or hangs over the handoff. no_claim: colors.
#[test]
fn the_box_holds_until_the_next_visible_row_arrives() {
    let mut app = held_app();
    let text = snapshot_text(&mut app, 80, 24);
    assert!(
        text.contains("widen the search"),
        "the held box shows the text:\n{text}"
    );
    assert!(
        !text.contains("Ctrl+O"),
        "the fold summary stands down while held:\n{text}"
    );

    app.transcript.push(OutputLine {
        text: "the next move is clear".into(),
        kind: LineKind::Normal,
        process: false,
        ..Default::default()
    });
    let text = snapshot_text(&mut app, 80, 24);
    assert!(text.contains("the next move is clear"), "{text}");
    assert!(
        !text.contains("widen the search"),
        "raw is folded after the handoff:\n{text}"
    );
    assert!(
        text.contains("Ctrl+O"),
        "the fold summary stands after the handoff:\n{text}"
    );
}

/// protects: a terminal too small for the panel falls back to the fold
/// summary — the thought is never lost, only its face changes. fails_when:
/// the held row disappears with no panel to show it.
#[test]
fn the_fold_stands_in_when_the_panel_cannot_fit() {
    let mut app = held_app();
    let text = snapshot_text(&mut app, 80, 10);
    assert!(
        !text.contains("widen the search"),
        "no panel fits this terminal:\n{text}"
    );
    assert!(
        text.contains("Ctrl+O"),
        "the summary stands instead — the thought survives:\n{text}"
    );
}

/// protects: turn end forces the fold (design §19 hard bound) — the box must
/// never outlive the run. fails_when: a zombie box hangs at the tail after
/// the turn settles.
#[test]
fn the_turn_end_forces_the_fold() {
    let mut app = held_app();
    app.status = AgentStatus::Idle;
    let text = snapshot_text(&mut app, 80, 24);
    assert!(!text.contains("widen the search"), "{text}");
    assert!(text.contains("Ctrl+O"), "{text}");
}

/// protects: a new segment grows into the same box (设计 §19 并框 — hidden
/// rows do not split the chain). fails_when: two boxes stack, or the held
/// text is dropped while a new segment streams.
#[test]
fn a_new_segment_grows_into_the_held_box() {
    let mut app = held_app();
    app.handle_event(TuiEvent::Runtime(RuntimeEvent::ThoughtDelta {
        session_id: SessionId::new(1),
        text: "and then re-check the map".into(),
        agent_id: None,
        trace_id: None,
    }));
    let text = snapshot_text(&mut app, 80, 24);
    assert!(text.contains("widen the search"), "{text}");
    assert!(text.contains("re-check the map"), "{text}");
}

/// protects: the audit view draws the hidden rows — they follow the thought
/// in time, so the box hands off there (the drawn-row rule is view-relative).
/// fails_when: the audit view shows a stale box over later rows.
#[test]
fn the_audit_view_hands_off_early() {
    let mut app = held_app();
    app.audit_view = true;
    let text = snapshot_text(&mut app, 80, 24);
    assert!(
        !text.contains("widen the search"),
        "the hidden rows are drawn — the box has handed off:\n{text}"
    );
    assert!(text.contains("Ctrl+O"), "{text}");
    assert!(
        text.contains("read_file"),
        "the audit view draws the process rows:\n{text}"
    );
}

/// protects: a focused sub-agent holds its box under the same rule (子代同
/// 规则), with the task anchor above and the `[{agent}] ` prefix owned by the
/// title, not repeated in the body; the child's end forces the fold.
/// fails_when: the child view drops to blanks mid-thought or boxes after
/// `Done`.
#[test]
fn the_child_view_holds_the_box_too() {
    let mut app = App::new();
    app.sub_agents.insert(
        "root/searcher".to_string(),
        SubAgentState {
            name: "searcher".to_string(),
            status: SubAgentStatus::Running,
            files: Vec::new(),
            started_at: std::time::Instant::now(),
            completed_at: None,
            last_tool_at: std::time::Instant::now(),
            events: Vec::new(),
        },
    );
    app.sub_agent_transcripts.insert(
        "root/searcher".to_string(),
        vec![
            fold_row("[root/searcher] scanning the tree"),
            hidden_row("* list_files  src/"),
        ],
    );
    app.task_panel.focus = FocusTarget::TaskList("root/searcher".to_string());
    let text = snapshot_text(&mut app, 80, 24);
    assert!(text.contains("task started: searcher"), "{text}");
    assert!(text.contains("scanning the tree"), "{text}");
    assert!(
        !text.contains("[root/searcher]"),
        "title owns attribution:\n{text}"
    );

    app.sub_agents
        .get_mut("root/searcher")
        .expect("inserted above")
        .status = SubAgentStatus::Done;
    let text = snapshot_text(&mut app, 80, 24);
    assert!(
        !text.contains("scanning the tree"),
        "the child's end forces the fold:\n{text}"
    );
    assert!(text.contains("Ctrl+O"), "{text}");
}
