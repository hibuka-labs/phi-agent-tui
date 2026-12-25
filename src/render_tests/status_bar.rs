//! The bottom status bar.

use super::super::*;
use crate::app::{SubAgentState, SubAgentStatus, TuiEvent};
use std::time::Instant;

/// A running sub-agent row for badge fixtures.
fn running_agent(name: &str) -> SubAgentState {
    SubAgentState {
        name: name.to_string(),
        status: SubAgentStatus::Running,
        files: Vec::new(),
        started_at: Instant::now(),
        completed_at: None,
        last_tool_at: Instant::now(),
        events: Vec::new(),
    }
}

// ── Task badge (nav-ring design §3: N task(s) + ✗n + ↓ to manage) ───────────

#[test]
fn task_badge_counts_rows_with_the_manage_hint() {
    let mut app = App::new();
    app.sub_agents.insert("root/a".into(), running_agent("aaa"));
    app.sub_agents.insert("root/b".into(), running_agent("bbb"));
    let snap = snapshot_text(&mut app, 80, 24);
    let bar = snap.lines().last().unwrap_or_default();
    assert!(bar.contains("2 tasks"), "badge counts the rows:\n{snap}");
    assert!(bar.contains("↓ to manage"), "the badge teaches ↓:\n{snap}");
    assert!(
        !bar.contains("✗"),
        "no failure mark without failures:\n{snap}"
    );
}

#[test]
fn task_badge_speaks_singular_and_stays_quiet_without_rows() {
    let mut app = App::new();
    app.sub_agents.insert("root/a".into(), running_agent("aaa"));
    let snap = snapshot_text(&mut app, 80, 24);
    let bar = snap.lines().last().unwrap_or_default();
    assert!(bar.contains("1 task "), "singular for one:\n{snap}");

    // No rows: no badge, no hint — the bar is the mode block alone.
    let mut app = App::new();
    app.push_system("hello");
    let snap = snapshot_text(&mut app, 80, 24);
    let bar = snap.lines().last().unwrap_or_default();
    assert!(!bar.contains("task"), "quiet bar without rows:\n{snap}");
    assert!(!bar.contains("to manage"), "no dangling hint:\n{snap}");
}

#[test]
fn task_badge_marks_unacked_failures() {
    let mut app = App::new();
    app.sub_agents.insert("root/a".into(), running_agent("aaa"));
    app.sub_agents.insert("root/b".into(), running_agent("bbb"));
    app.mark_sub_agent_finished(
        "root/b",
        SubAgentStatus::Failed {
            summary: "boom".into(),
        },
    );
    let snap = snapshot_text(&mut app, 80, 24);
    let bar = snap.lines().last().unwrap_or_default();
    assert!(
        bar.contains("(1 failed)"),
        "the alarm rides the badge:\n{snap}"
    );
}

#[test]
fn task_badge_wears_green_with_a_dim_hint_and_red_failures() {
    let mut app = App::new();
    app.sub_agents.insert("root/a".into(), running_agent("aaa"));
    app.mark_sub_agent_finished(
        "root/a",
        SubAgentStatus::Failed {
            summary: "boom".into(),
        },
    );
    let runs = snapshot_row_colors(&mut app, 80, 24, "1 task");
    let theme = app.theme();
    let count = runs
        .iter()
        .find(|(t, _)| t.contains("1 task"))
        .expect("count run");
    assert_eq!(count.1, theme.good, "the count wears the green slot");
    let fail = runs
        .iter()
        .find(|(t, _)| t.contains("failed"))
        .expect("failure run");
    assert_eq!(fail.1, Color::Red, "the failure count is red");
    let hint = runs
        .iter()
        .find(|(t, _)| t.contains("to manage"))
        .expect("hint run");
    assert_eq!(hint.1, theme.hint, "the hint stays dim");
}

#[test]
fn the_live_face_is_retired_the_badge_is_the_only_standing_surface() {
    let mut app = App::new();
    app.sub_agents
        .insert("root/probe".into(), running_agent("zzz-probe"));
    app.push_system("hello");
    let snap = snapshot_text(&mut app, 80, 24);
    assert!(
        !snap.contains("zzz-probe"),
        "no standing task rows above the composer:\n{snap}"
    );
    assert!(
        snap.lines().last().unwrap_or_default().contains("1 task"),
        "the badge is the standing surface:\n{snap}"
    );

    // The rows still render — inside the frame, opened through the ↓ ring.
    app.handle_key(
        crossterm::event::KeyCode::Down,
        crossterm::event::KeyModifiers::NONE,
    );
    let snap = snapshot_text(&mut app, 80, 24);
    assert!(
        snap.contains("zzz-probe"),
        "the framed list shows the rows:\n{snap}"
    );
}

// ── Bottom status bar (mode block left, status-driven right slot) ──────────

#[test]
fn status_bar_shows_mode_with_switch_hint() {
    let mut app = App::new();
    app.push_system("hello");
    let snap = snapshot_text(&mut app, 80, 24);
    let bar = snap.lines().last().unwrap_or_default();
    // The badge teaches its toggle where it lives (Claude Code style).
    assert_eq!(
        bar, "  >> auto mode on (shift+tab to cycle) - up for history",
        "mode block + its teaching on the bottom bar:\n{snap}"
    );
}

#[test]
fn process_row_sits_below_a_gap_row() {
    let mut app = App::new();
    app.push_system("hello");
    let snap = snapshot_text(&mut app, 80, 24);
    let lines: Vec<&str> = snap.lines().collect();
    let pos = lines
        .iter()
        .position(|l| l.contains("Idle"))
        .expect("process row present");
    assert!(
        pos > 0 && lines[pos - 1].trim().is_empty(),
        "transcript content must not crowd the process row:\n{snap}"
    );
}

#[test]
fn status_bar_right_slot_prefers_upgrade_hint() {
    let mut app = App::new();
    app.push_system("hello");
    app.upgrade_hint = Some("⬆ phimint 0.9.9 available - run: brew upgrade".to_string());
    // 96 wide: the mode block grew its `>>` anchor, and at 80 the hint's tail
    // (the command to run) lands past the elide budget — the tail is the point.
    let snap = snapshot_text(&mut app, 96, 24);
    let bar = snap.lines().last().unwrap_or_default();
    assert!(
        bar.starts_with("  >> auto mode on (shift+tab to cycle)") && bar.ends_with("brew upgrade"),
        "upgrade hint must sit in the right slot:\n{snap}"
    );
}

#[test]
fn upgrade_notice_is_committed_to_transcript() {
    // Session 20261018_7844215b: the hint lived only in the status slot, which
    // dies with the alt-screen — a quick start/exit showed the user nothing.
    // The committed transcript is what the exit replay reprints. The check
    // itself is the product's (ShellSpec update slot); its hint arrives as a
    // plain status hint.
    let mut app = App::new();
    app.handle_event(TuiEvent::StatusHint(
        "⬆ phimint 0.9.9 available - run: brew upgrade".to_string(),
    ));
    assert!(app.upgrade_hint.is_some(), "status-slot hint must remain");
    let snap = snapshot_text(&mut app, 80, 24);
    assert!(
        snap.contains("0.9.9 available"),
        "notice must be in the committed transcript (exit replay source):\n{snap}"
    );
}

#[test]
fn status_bar_right_slot_shows_scroll_position_off_bottom() {
    let mut app = App::new();
    for i in 0..100 {
        app.push_system(&format!("line {i}"));
    }
    // First frame records the pane geometry the scroll math runs on; at the
    // bottom there is nothing to report.
    let snap = snapshot_text(&mut app, 80, 20);
    let bar = snap.lines().last().unwrap_or_default();
    assert_eq!(
        bar, "  >> auto mode on (shift+tab to cycle) - up for history",
        "quiet right slot while following the bottom:\n{snap}"
    );

    app.scroll_up();
    let snap = snapshot_text(&mut app, 80, 20);
    let bar = snap.lines().last().unwrap_or_default();
    assert!(
        bar.contains("scroll ") && bar.contains("(Ctrl+End to bottom)"),
        "scrolled off the bottom must show the scroll position:\n{snap}"
    );

    app.scroll_to_bottom();
    let snap = snapshot_text(&mut app, 80, 20);
    let bar = snap.lines().last().unwrap_or_default();
    assert_eq!(
        bar, "  >> auto mode on (shift+tab to cycle) - up for history",
        "back at the bottom the slot goes quiet again:\n{snap}"
    );
}

#[test]
fn status_bar_elides_long_right_notices() {
    let mut app = App::new();
    app.push_system("hello");
    app.upgrade_hint = Some(format!(
        "⬆ phimint 9.9.9 available - run: {}",
        "x".repeat(200)
    ));
    let snap = snapshot_text(&mut app, 50, 24);
    let bar = snap.lines().last().unwrap_or_default();
    assert!(
        bar.starts_with("  >> auto mode on (shift+tab to cycle)"),
        "mode block keeps its columns:\n{snap}"
    );
    assert!(
        bar.contains("..."),
        "an overlong right notice elides instead of wrapping:\n{snap}"
    );
    assert!(
        !bar.contains("xxxxxxxxxx"),
        "the elision must cut the overflow away:\n{snap}"
    );
}

// ── Mode row (chevron anchor, content column, interrupt hint) ───────────

#[test]
fn mode_row_wears_the_chevron_anchor_on_the_content_column() {
    let mut app = App::new();
    app.push_system("hello");
    let snap = snapshot_text(&mut app, 80, 24);
    let bar = snap.lines().last().unwrap_or_default();
    assert!(
        bar.starts_with("  >> auto mode on"),
        "the anchor lights the 2-col content column:\n{snap}"
    );
}

#[test]
fn interrupt_hint_rides_only_while_a_turn_runs() {
    // Idle: the row ends at the cycle hint — a key that does nothing is a
    // false hint, so it never shows.
    let mut app = App::new();
    app.push_system("hello");
    let snap = snapshot_text(&mut app, 80, 24);
    let bar = snap.lines().last().unwrap_or_default();
    assert!(
        bar.contains("auto mode on (shift+tab to cycle)"),
        "the cycle hint is standing:\n{snap}"
    );
    assert!(
        !bar.contains("esc to interrupt"),
        "idle carries no interrupt hint:\n{snap}"
    );

    // Running: the hint lands behind the cycle hint.
    let mut app = App::new();
    app.push_system("hello");
    app.status = AgentStatus::Running {
        phase: Phase::Thinking,
    };
    let snap = snapshot_text(&mut app, 80, 24);
    let bar = snap.lines().last().unwrap_or_default();
    assert!(
        bar.contains("(shift+tab to cycle) - esc to interrupt"),
        "running teaches the interrupt key:\n{snap}"
    );
}

/// protects: the action hints teach keys — they stand only while the
/// composer is empty. Typed text is the user's own plan; a "what now?" hint
/// competing with it is noise. The mode badge is state, not teaching, and
/// stays. fails_when: hints ride over typed text.
#[test]
fn typing_hides_the_action_hints() {
    let mut app = App::new();
    app.push_system("hello");
    app.composer.insert_str("on it");
    let snap = snapshot_text(&mut app, 80, 24);
    let bar = snap.lines().last().unwrap_or_default();
    assert!(
        bar.starts_with("  >> auto mode on"),
        "the badge is state — it stays:\n{snap}"
    );
    assert!(
        !bar.contains("(shift+tab to cycle)"),
        "the cycle hint must hide while typing:\n{snap}"
    );
    assert!(
        !bar.contains("esc to interrupt") && !bar.contains("for history"),
        "action hints must hide while typing:\n{snap}"
    );
}

/// protects: the idle row teaches the one key worth knowing when there is
/// nothing to interrupt — history recall (ASCII wording: the arrows class
/// is CJK-double-width and the chrome guard keeps it out). fails_when: the
/// idle row ends at the cycle hint with no action hint.
#[test]
fn idle_hint_teaches_history_recall() {
    let mut app = App::new();
    app.push_system("hello");
    let snap = snapshot_text(&mut app, 80, 24);
    let bar = snap.lines().last().unwrap_or_default();
    assert!(
        bar.contains("(shift+tab to cycle) - up for history"),
        "the idle row must teach history recall:\n{snap}"
    );
}
