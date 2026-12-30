//! Shell-wiring tests for the background-task auto-wake.
//!
//! The delivery policy (hold gates / quiet window / batch / report-once) is
//! tested headless in `phi_agent::bg_wake`; what stays here is the wiring
//! this shell owns: the App's turn state feeding the hold gate — including
//! synthetic turns (issue #29: `running` used to be set only on keyboard
//! submit) — and the Waiting-count status machine following the task map.

use std::time::Instant;

use phi_kernel_tools::background_shell::BackgroundTaskStatus;

use super::super::app::{AgentStatus, App, Phase, SubAgentState, SubAgentStatus};
use super::{mock_bg_entry, track_bg, track_bg_stopped};

/// Insert a bounded background job (`timeout_ms > 0`) into the panel *and*
/// the wake router's tracked state.
fn insert_bg(app: &mut App, id: &str, command: &str, status: BackgroundTaskStatus) {
    let entry = mock_bg_entry(id, command, status, 120_000);
    track_bg(app, &entry);
    app.background_tasks.insert(id.to_string(), entry);
}

fn running_child(app: &mut App, path: &str) {
    app.sub_agents.insert(
        path.to_string(),
        SubAgentState {
            name: path.to_string(),
            status: SubAgentStatus::Running,
            files: Vec::new(),
            started_at: std::time::Instant::now(),
            completed_at: None,
            last_tool_at: std::time::Instant::now(),
            events: Vec::new(),
        },
    );
}

#[test]
fn wake_holds_while_agent_is_running() {
    let mut app = App::new();
    insert_bg(
        &mut app,
        "bg_aaaa1111",
        "cargo test",
        BackgroundTaskStatus::Done,
    );
    app.running = true;
    assert!(
        app.take_bg_wake(std::time::Instant::now()).is_none(),
        "must not inject mid-turn"
    );
    // Same state, agent idle → fires.
    app.running = false;
    assert!(app.take_bg_wake(std::time::Instant::now()).is_some());
}

#[test]
fn wake_holds_for_synthetic_turns_too() {
    // Issue #29: `running` used to be set only on keyboard submit, so a wake
    // composed mid-run of a *synthetic* turn (bg wake / child inject) queued
    // behind the in-flight run and arrived alone minutes later. The hold must
    // look at the status machine too, not just the bool.
    let mut app = App::new();
    insert_bg(
        &mut app,
        "bg_aaaa1111",
        "cargo test",
        BackgroundTaskStatus::Done,
    );
    app.status = AgentStatus::Running {
        phase: Phase::Thinking,
    };
    assert!(
        app.take_bg_wake(std::time::Instant::now()).is_none(),
        "synthetic turn in flight must hold"
    );

    // Turn over → the wake is due.
    app.status = AgentStatus::Idle;
    assert!(app.take_bg_wake(std::time::Instant::now()).is_some());
}

#[test]
fn wake_fires_while_sub_agents_are_running() {
    // Smoke 20261230_3556ac12: two shells finished while two sub-agents ran —
    // their report sat held three minutes behind the children. Children are
    // not in the gate picture at all any more.
    let mut app = App::new();
    insert_bg(
        &mut app,
        "bg_aaaa1111",
        "cargo test",
        BackgroundTaskStatus::Done,
    );
    running_child(&mut app, "root/auth");
    assert!(
        app.take_bg_wake(std::time::Instant::now()).is_some(),
        "children must not embargo the report"
    );
}

#[test]
fn shutdown_capture_records_running_children_only() {
    // Smoke 20261230_3556ac12 fix (design notes/design/child-exit-loss.md):
    // the exit record captures in-flight children before the kill (P1: with
    // their work trail); terminal children are not losses and must not be
    // disclosed. The count return feeds P2's exit line.
    let mut app = App::new();
    running_child(&mut app, "root/live");
    running_child(&mut app, "root/finished");
    if let Some(state) = app.sub_agents.get_mut("root/live") {
        state.events.push(crate::app::ToolEvent {
            tool_name: "Read".to_string(),
            summary: "code-intel/src/lib.rs".to_string(),
            is_finished: true,
        });
    }
    app.mark_sub_agent_finished("root/finished", SubAgentStatus::Done);
    let dir = tempfile::tempdir().unwrap();
    let count = crate::run::capture_lost_children(&app, dir.path());
    assert_eq!(
        count, 1,
        "P2 reads the count; only the in-flight child counts"
    );
    let text = std::fs::read_to_string(dir.path().join("lost_children.jsonl"))
        .expect("the in-flight child is recorded");
    assert!(text.contains("root/live"), "{text}");
    assert!(
        !text.contains("root/finished"),
        "terminal children are not losses: {text}"
    );
    assert!(
        text.contains("code-intel/src/lib.rs"),
        "the residual carries the work trail: {text}"
    );
}

#[test]
fn waiting_count_follows_bg_tasks_and_drops_to_idle() {
    let mut app = App::new();
    insert_bg(
        &mut app,
        "bg_aaaa1111",
        "one",
        BackgroundTaskStatus::Running,
    );
    insert_bg(
        &mut app,
        "bg_bbbb2222",
        "two",
        BackgroundTaskStatus::Running,
    );
    app.status = AgentStatus::Waiting { running: 0, bg: 2 };

    // Refresh path: finishing a sub-agent entry refreshes both counts; use a
    // no-op id so only the refresh effect is observed.
    app.background_tasks.get_mut("bg_aaaa1111").unwrap().status = BackgroundTaskStatus::Done;
    app.mark_sub_agent_finished("__noop_refresh__", SubAgentStatus::Done);
    assert!(matches!(
        app.status,
        AgentStatus::Waiting { running: 0, bg: 1 }
    ));

    app.background_tasks.get_mut("bg_bbbb2222").unwrap().status = BackgroundTaskStatus::Done;
    app.mark_sub_agent_finished("__noop_refresh__", SubAgentStatus::Done);
    assert_eq!(app.status, AgentStatus::Idle);
}

#[test]
fn agent_stopped_task_yields_a_note_and_no_wake() {
    // The TUI seam for attribution: the note drains as transcript rows and
    // never opens a turn (the wake must stay silent for these).
    let mut app = App::default();
    track_bg_stopped(
        &mut app,
        "bg_aaaa1111",
        "mvn -o spring-boot:run",
        "pkill -f spring-boot:run",
    );

    let notes = app.take_bg_stop_notes();
    assert_eq!(notes.len(), 1, "one note: {notes:?}");
    assert!(
        notes[0].contains("- `mvn -o spring-boot:run`"),
        "names the victim: {}",
        notes[0]
    );
    assert!(
        notes[0].contains("pkill -f spring-boot:run"),
        "names the kill: {}",
        notes[0]
    );
    assert!(
        app.take_bg_stop_notes().is_empty(),
        "note-once: second drain is empty"
    );
    assert!(
        app.take_bg_wake(Instant::now() + phi_agent::bg_wake::BG_WAKE_QUIET)
            .is_none(),
        "an attributed stop must not open a turn"
    );
}
