//! Task-panel render snapshots (split out of `task_panel_tests.rs` — the
//! 1000-line cap): activity column, timer freeze, rule-free columns and the
//! flanked title. Fixtures ride on `task_panel_tests` (20260904 + 20261126
//! UX batches).

use std::time::{Duration, Instant};

use super::task_panel_tests::{mock_completed_agent, mock_sub_agent, sub_tool_finished};
use crate::app::{App, SubAgentStatus, ToolEvent, TuiEvent};

/// Insert a SubAgentState with a preset tool event.
fn insert_agent_with_event(app: &mut App, agent_id: &str, name: &str, tool: &str, finished: bool) {
    let mut state = mock_sub_agent(name, SubAgentStatus::Running);
    state.events.push(ToolEvent {
        tool_name: tool.to_string(),
        summary: String::new(),
        is_finished: finished,
    });
    app.sub_agents.insert(agent_id.to_string(), state);
}

// ── Panel Rendering (activity column + timer freeze, 20260904 UX batch) ─────

#[test]
fn panel_shows_frozen_time_for_done_agents() {
    let mut app = App::new();
    let mut state = mock_completed_agent("auth", 10);
    // Started 65 s ago, finished 10 s ago → final runtime 55 s, frozen.
    state.started_at = Instant::now() - Duration::from_secs(65);
    state.completed_at = Some(Instant::now() - Duration::from_secs(10));
    app.sub_agents.insert("root/auth".to_string(), state);
    // Touched → the done row lingers as a dim corpse; an untouched terminal
    // row hides the moment it lands (hide-on-complete 完成即隐).
    app.task_panel.touched.insert("root/auth".to_string());
    app.task_panel.frame_open = true;

    let snap = crate::render::snapshot_text(&mut app, 100, 30);
    // The time column is gone (design mock): a done row freezes its runtime
    // in the activity cell.
    assert!(
        snap.contains("done 55s"),
        "done agent's runtime must freeze at completed-started, got:\n{snap}"
    );
}

#[test]
fn panel_activity_column_shows_latest_tool() {
    let mut app = App::new();
    insert_agent_with_event(&mut app, "root/auth", "auth", "read_file", false);
    app.task_panel.frame_open = true;

    let snap = crate::render::snapshot_text(&mut app, 100, 30);
    assert!(
        snap.contains("> read_file"),
        "panel must show the in-flight tool, got:\n{snap}"
    );

    // Finished → the checkmark form.
    app.handle_event(TuiEvent::Runtime(sub_tool_finished(
        "root/auth",
        "read_file",
        "10 lines",
    )));
    let snap = crate::render::snapshot_text(&mut app, 100, 30);
    assert!(
        snap.contains("+ read_file"),
        "finished tool must show as +, got:\n{snap}"
    );
}

#[test]
fn done_receipt_row_keeps_its_ledger_marker_and_never_spins() {
    let mut app = App::new();
    let mut state = mock_sub_agent("auth", SubAgentStatus::Running);
    state.started_at = Instant::now() - Duration::from_secs(65);
    app.sub_agents.insert("root/auth".to_string(), state);
    app.mark_sub_agent_finished("root/auth", SubAgentStatus::Done);

    // The ledger row is a process row now (design §3.2: the default view
    // skips it, the panel keeps the fact) — draw the audit view to inspect
    // its form; the default-view visibility is pinned in process_rows tests.
    app.audit_view = true;
    let snap = crate::render::snapshot_text(&mut app, 100, 30);
    // The receipt row is a permanent ledger marker, grep-able after the panel
    // row is swept: its `*` is content, not a state-glyph slot. A done row
    // wearing the braille spinner is a display bug (live 20261126: every
    // `done (…)` receipt spun forever because a `tool_state: None` marker
    // row fell into the live-call glyph path).
    let row = snap
        .lines()
        .find(|l| l.contains("] done ("))
        .expect("a done receipt row");
    assert!(
        row.trim_start().starts_with("* [root/auth] done ("),
        "the receipt must keep its ledger marker, got: {row:?}\n{snap}"
    );
    for frame in ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧"] {
        assert!(
            !row.contains(frame),
            "a done receipt must not spin, got: {row:?}\n{snap}"
        );
    }
}

#[test]
fn panel_columns_align_with_long_names() {
    let mut app = App::new();
    insert_agent_with_event(
        &mut app,
        "root/analyze-deepseek-harness",
        "analyze-deepseek-harness",
        "read_file",
        false,
    );
    insert_agent_with_event(&mut app, "root/pi", "pi", "read_file", false);
    app.task_panel.frame_open = true;

    let snap = crate::render::snapshot_text(&mut app, 100, 30);
    // #13 任务列宽: the name column widened to 28, so this 25-column name now
    // fits whole instead of being ellipsized at the old 16-column cap.
    assert!(snap.contains("analyze-deepseek-harness"), "got:\n{snap}");
    // Both rows' files column must start at the same character position. The
    // columns are separated by whitespace alone (规则线不入列), so the anchor
    // is the cell's own text — same isolation, no rule characters.
    let cols: Vec<usize> = snap
        .lines()
        .filter(|l| l.contains("analyze-deepseek-harness") || l.contains(" pi "))
        .filter_map(|l| l.find("1 file"))
        .collect();
    assert_eq!(cols.len(), 2, "both panel rows expected, got:\n{snap}");
    assert_eq!(cols[0], cols[1], "columns must align, got:\n{snap}");
}

#[test]
fn panel_columns_align_across_cjk_and_ascii_names() {
    let mut app = App::new();
    // 11 CJK chars = 22 display columns, so it hits the 16-column name cap and
    // must be elided by width. Laid out by char count, one CJK char counts as
    // one cell while occupying two, and every later column slides right.
    insert_agent_with_event(
        &mut app,
        "root/analyze",
        "分析设计文档的实现方案",
        "read_file",
        false,
    );
    insert_agent_with_event(&mut app, "root/pi", "pi", "read_file", false);
    app.task_panel.frame_open = true;

    let snap = crate::render::snapshot_text(&mut app, 100, 30);
    // Both rows' files column must sit on the same DISPLAY column. Comparing
    // char indices would hide the misalignment, so measure the display width
    // of the prefix before the cell's text. The columns are separated by
    // whitespace alone (规则线不入列) — the anchor is the cell text, not a
    // rule character.
    let cols: Vec<usize> = snap
        .lines()
        .filter(|l| l.contains("read_file"))
        .filter_map(|l| {
            let idx = l.find("1 file")?;
            Some(unicode_width::UnicodeWidthStr::width(&l[..idx]))
        })
        .collect();
    assert_eq!(cols.len(), 2, "both panel rows expected, got:\n{snap}");
    assert!(
        cols.iter().all(|&c| c > 1),
        "measured the name column, not the files column: {cols:?}\n{snap}"
    );
    assert_eq!(
        cols[0], cols[1],
        "columns must align in display columns, got:\n{snap}"
    );
}

// ── Rule-free columns + flanked title (20261126 UX batch) ────────────────────

#[test]
fn panel_columns_carry_no_rule_characters() {
    let mut app = App::new();
    insert_agent_with_event(&mut app, "root/auth", "auth", "read_file", false);
    app.task_panel.frame_open = true;

    let snap = crate::render::snapshot_text(&mut app, 100, 30);
    // 规则线不入列: the columns are held apart by whitespace and their own
    // padding — a `│` on a task row would be content the layout invented.
    let rows: Vec<&str> = snap.lines().filter(|l| l.contains("auth")).collect();
    assert!(!rows.is_empty(), "a task row expected:\n{snap}");
    for row in &rows {
        assert!(
            !row.contains('│'),
            "task rows must be rule-free: {row:?}\n{snap}"
        );
    }
}

#[test]
fn panel_title_rides_the_rule_flanked() {
    let mut app = App::new();
    insert_agent_with_event(&mut app, "root/auth", "auth", "read_file", false);
    app.task_panel.frame_open = true;

    let snap = crate::render::snapshot_text(&mut app, 100, 30);
    let rule = snap
        .lines()
        .find(|l| l.contains("Tasks (1)"))
        .unwrap_or_else(|| panic!("the title must ride the top rule:\n{snap}"));
    // 横条夹字，不顶两端: the label is flanked by a rule stub and inset from
    // the panel's endpoints — `─ Tasks (1) ───…`.
    assert!(
        rule.trim_start().starts_with("─ Tasks (1)"),
        "the title needs a rule stub before it: {rule:?}\n{snap}"
    );
    // nav-ring design §4: the close hint is gone — the rule ends in the stub.
    assert!(
        !rule.contains("^T"),
        "no key hint may ride the rule: {rule:?}\n{snap}"
    );
}

#[test]
fn panel_columns_spread_with_the_frame_width() {
    let mut app = App::new();
    insert_agent_with_event(&mut app, "root/auth", "auth", "read_file", false);
    app.task_panel.frame_open = true;

    // 列随框走: the gap between columns widens with the frame, so a wide
    // panel does not read as one left-packed clump.
    let mut files_col = |width: u16| -> usize {
        let snap = crate::render::snapshot_text(&mut app, width, 30);
        snap.lines()
            .find(|l| l.contains("auth"))
            .and_then(|l| l.find("1 file"))
            .unwrap_or_else(|| panic!("files cell expected at {width} cols:\n{snap}"))
    };
    let narrow = files_col(70);
    let wide = files_col(150);
    assert!(
        wide > narrow,
        "the files column must move right with the frame: narrow {narrow}, wide {wide}"
    );
}
