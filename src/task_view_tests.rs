//! Row-view assembly (Rev 2026-11-04; the live face's trim rules retired with
//! the face — nav-ring design `notes/task-panel-nav-ring-design.md` §3).

use std::time::{Duration, Instant};

use phi_kernel_tools::background_shell::BackgroundTaskStatus;

use super::*;
use crate::app::{App, SubAgentState, SubAgentStatus};

fn sub_agent(name: &str, status: SubAgentStatus) -> SubAgentState {
    SubAgentState {
        name: name.to_string(),
        status,
        files: Vec::new(),
        started_at: Instant::now() - Duration::from_secs(5),
        completed_at: None,
        last_tool_at: Instant::now(),
        events: Vec::new(),
    }
}

#[test]
fn row_view_marks_corpses_and_remnants() {
    let mut app = App::new();
    app.sub_agents.insert(
        "root/a".to_string(),
        sub_agent(
            "a",
            SubAgentStatus::Failed {
                summary: "boom".to_string(),
            },
        ),
    );
    app.sub_agents
        .insert("root/b".to_string(), sub_agent("b", SubAgentStatus::Done));
    app.task_panel.touched.insert("root/b".to_string());
    app.task_panel.unacked_failures.insert("root/a".to_string());

    let views = app.task_row_views();
    assert_eq!(views.len(), 2);
    let a = views.iter().find(|v| v.name == "a").unwrap();
    assert!(a.remnant);
    assert!(!a.corpse); // never touched — remnant only
    assert_eq!(a.activity_kind, ActivityKind::Verdict);
    assert!(a.activity_tail_elide); // FAILED keeps its tail
    let b = views.iter().find(|v| v.name == "b").unwrap();
    assert!(b.corpse); // touched + terminal
    assert!(!b.remnant);
}

#[test]
fn a_running_background_row_is_live_not_verdict() {
    let mut app = App::new();
    app.background_tasks.insert(
        "bg1".to_string(),
        crate::app::BackgroundTaskEntry {
            id: "bg1".to_string(),
            command: "sleep 9".to_string(),
            timeout_ms: 120_000,
            status: BackgroundTaskStatus::Running,
            started_at: Instant::now(),
            finished_at: None,
            output_tail: String::new(),
            consumed: false,
            watchdog: Default::default(),
        },
    );
    let views = app.task_row_views();
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].activity_kind, ActivityKind::LiveTool);
    assert_eq!(views[0].glyph, "*");
}

/// A background entry with the given status and watchdog facts.
fn bg_entry(
    id: &str,
    status: BackgroundTaskStatus,
    watchdog: phi_kernel_tools::watchdog::WatchdogSummary,
) -> crate::app::BackgroundTaskEntry {
    crate::app::BackgroundTaskEntry {
        id: id.to_string(),
        command: "cargo test".to_string(),
        timeout_ms: 120_000,
        status,
        started_at: Instant::now(),
        finished_at: None,
        output_tail: String::new(),
        consumed: false,
        watchdog,
    }
}

/// An armed (or not) watchdog summary.
fn watchdog_summary(armed_once: bool, alive: bool) -> phi_kernel_tools::watchdog::WatchdogSummary {
    phi_kernel_tools::watchdog::WatchdogSummary {
        armed_once,
        alive,
        armed_at: if armed_once {
            Some(Instant::now() - Duration::from_secs(80))
        } else {
            None
        },
        batches: 2,
        judge_count: 1,
        notes: vec!["something failed".to_string()],
        note_overflow: 0,
        silent_count: 3,
        err_count: 0,
        degraded: false,
        stopped: false,
    }
}

/// Value: protects=the B-case identity rule (watchdog-focus §9 card "类型翻转",
///   re-ruled by smoke 20261231_00a05757): the row's type is its true identity
///   (shell/subagent) forever — an armed eye shows as a badge, never as a type,
///   so a live command can never hide behind a "monitor" label.
///   fails_when=type flips on arming / flips back / child flips.
#[test]
fn rows_keep_their_true_kind_while_watched() {
    use crate::task_layout::TaskKind;
    let mut app = App::new();
    // Armed + running -> monitor.
    app.background_tasks.insert(
        "bg_live".to_string(),
        bg_entry(
            "bg_live",
            BackgroundTaskStatus::Running,
            watchdog_summary(true, true),
        ),
    );
    // Armed + dead -> still monitor (never flips back). Touched so the row
    // stays in the display set like a walked-away corpse.
    app.background_tasks.insert(
        "bg_dead".to_string(),
        bg_entry(
            "bg_dead",
            BackgroundTaskStatus::Done,
            watchdog_summary(true, false),
        ),
    );
    app.task_panel.touched.insert("bg_dead".to_string());
    // Never armed -> shell.
    app.background_tasks.insert(
        "bg_plain".to_string(),
        bg_entry(
            "bg_plain",
            BackgroundTaskStatus::Running,
            watchdog_summary(false, false),
        ),
    );
    // A sub-agent row never flips (P3 boundary).
    app.sub_agents.insert(
        "root/a".to_string(),
        sub_agent("a", SubAgentStatus::Running),
    );

    let views = app.task_row_views();
    let kinds: Vec<TaskKind> = views
        .iter()
        .filter(|v| v.name == "cargo test")
        .map(|v| v.kind)
        .collect();
    assert_eq!(kinds.len(), 3, "all three background rows show");
    assert_eq!(
        kinds.iter().filter(|k| **k == TaskKind::Shell).count(),
        3,
        "every background row keeps its true kind — armed, dead, or plain"
    );
    let child = views.iter().find(|v| v.name == "a").unwrap();
    assert_eq!(child.kind, TaskKind::SubAgent, "children never flip");
}

/// Value: protects=the badge slot (§9 card "徽标/态条/注释钉顶"): state rides
///   the activity tail (watch/degraded/none), identity stays in the type
///   column. fails_when=badge drift. seam=row views.
#[test]
fn badge_rides_the_activity_tail() {
    let mut app = App::new();
    // Touched so the terminal shape below stays in the display set (the
    // untouched dead row hides — 完成即隐).
    app.task_panel.touched.insert("bg1".to_string());
    let mut live = watchdog_summary(true, true);
    app.background_tasks.insert(
        "bg1".to_string(),
        bg_entry("bg1", BackgroundTaskStatus::Running, live.clone()),
    );
    let mut views = app.task_row_views();
    assert_eq!(views[0].activity, "running | watch");

    live.degraded = true;
    app.background_tasks.insert(
        "bg1".to_string(),
        bg_entry("bg1", BackgroundTaskStatus::Running, live),
    );
    views = app.task_row_views();
    assert_eq!(views[0].activity, "running | degraded");

    // Dead eye: badge gone, type stays.
    app.background_tasks.insert(
        "bg1".to_string(),
        bg_entry(
            "bg1",
            BackgroundTaskStatus::Done,
            watchdog_summary(true, false),
        ),
    );
    views = app.task_row_views();
    assert_eq!(views[0].activity, "done");
    assert_eq!(
        views[0].kind,
        crate::task_layout::TaskKind::Shell,
        "identity stays shell — the badge is state only (B case)"
    );
}
