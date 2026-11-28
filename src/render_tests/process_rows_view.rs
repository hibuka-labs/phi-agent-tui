//! 呈现档绘制验收（design §3.2 不画但留）：默认视图跳过过程行且**一个空行
//! 不留**，`/audit` 全亮，两个视图的版面节奏都不得变成空档沙漠
//! (session 20261128_7a506544: hidden rows keeping their spacers turned the
//! read-heavy view into blank deserts).

use super::super::*;
use phi_tui::lines::{LineKind, OutputLine};

fn row(text: &str, kind: LineKind, process: bool) -> OutputLine<ShellToken> {
    OutputLine {
        text: text.to_string(),
        kind,
        process,
        ..Default::default()
    }
}

/// Two tool calls: a hidden read call whose conclusion row stands, and a
/// visible write.
fn mixed_app() -> App {
    let mut app = App::new();
    app.transcript
        .push(row("* read_file  b.rs", LineKind::Tool, true));
    app.transcript
        .push(row("  < read b.rs (29 lines)", LineKind::ToolResult, false));
    app.transcript
        .push(row("* write_file  c.rs", LineKind::Tool, false));
    app.transcript
        .push(row("  < done", LineKind::ToolResult, false));
    app
}

/// Long content: every view window is full, so any blank run in the snapshot
/// is rhythm (spacers) — never tail padding.
fn tall_app() -> App {
    let mut app = App::new();
    for i in 0..12 {
        app.transcript.push(row(
            &format!("note {i} is visible prose"),
            LineKind::Normal,
            false,
        ));
        app.transcript
            .push(row(&format!("* read_file  f{i}.rs"), LineKind::Tool, true));
        app.transcript.push(row(
            &format!("  < read f{i}.rs (2 lines)"),
            LineKind::ToolResult,
            true,
        ));
    }
    app.transcript
        .push(row("closing note", LineKind::Normal, false));
    app
}

fn max_blank_run(text: &str) -> usize {
    let mut run = 0;
    let mut max = 0;
    for line in text.lines() {
        if line.trim().is_empty() {
            run += 1;
            max = max.max(run);
        } else {
            run = 0;
        }
    }
    max
}

/// protects: the default view draws the conclusion and the write but not the
/// process rows — and hidden rows leave NOTHING behind (2026-11-28 reversal
/// of the "keep their spacers" call: with the read family fully hidden the
/// spacers became blank deserts). fails_when: the call row leaks into the
/// frame or a blank desert forms. no_claim: colors.
#[test]
fn the_default_view_skips_process_rows_and_leaves_no_gap() {
    let mut app = mixed_app();
    let text = snapshot_text(&mut app, 80, 12);
    assert!(
        !text.contains("read_file"),
        "the call row is not drawn: {text}"
    );
    assert!(text.contains("read b.rs (29 lines)"), "{text}");
    assert!(text.contains("write_file"), "{text}");
}

/// protects: the audit view draws everything the buffer holds (the same rows
/// the exit dump reads). fails_when: /audit still hides a process row.
#[test]
fn the_audit_view_draws_process_rows() {
    let mut app = mixed_app();
    app.audit_view = true;
    let text = snapshot_text(&mut app, 80, 12);
    assert!(
        text.contains("read_file"),
        "audit shows the call row: {text}"
    );
    assert!(text.contains("read b.rs (29 lines)"), "{text}");
}

/// protects: hiding must not break the layout — and turning the display
/// feature back on (`/audit`) must not break it either (2026-11-28: "比如
/// 我把显示功能加上去，不要布局又坏掉了"). Both views keep a sane rhythm:
/// no blank deserts, in either direction. fails_when: either view's blanks
/// run away (the spacer-desert symptom).
#[test]
fn both_views_keep_a_sane_rhythm() {
    let mut app = tall_app();
    let text = snapshot_text(&mut app, 80, 16);
    assert!(
        max_blank_run(&text) <= 2,
        "default view grew a blank desert: {text}"
    );
    assert!(!text.contains("read_file"), "hidden in the default view");
    app.audit_view = true;
    let text = snapshot_text(&mut app, 80, 16);
    assert!(
        max_blank_run(&text) <= 2,
        "audit view grew a blank desert: {text}"
    );
    assert!(
        text.contains("read_file"),
        "the audit view draws the process rows: {text}"
    );
}
