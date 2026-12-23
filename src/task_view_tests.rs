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
        },
    );
    let views = app.task_row_views();
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].activity_kind, ActivityKind::LiveTool);
    assert_eq!(views[0].glyph, "*");
}
