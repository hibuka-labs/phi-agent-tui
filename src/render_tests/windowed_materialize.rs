//! Windowed materialization (design §8): the frame builds only what the
//! window shows. No wall-clock assertions — count the rows that materialize
//! and the lines that actually render.

use super::super::*;
use crate::app::TuiEvent;
use phi_agent::{RuntimeEvent, SessionId};
use phi_tui::lines::OutputLine;

fn paint(app: &mut App) {
    let backend = TestBackend::new(80, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|f| draw(f, app)).unwrap();
}

fn push_rows(app: &mut App, n: usize) {
    for i in 0..n {
        app.transcript
            .push(OutputLine::new(format!("row {i}"), LineKind::Normal));
    }
}

/// protects: a huge history materializes only the visible window — 5000
/// rows on screen cost the same as 50 (design §8: O(terminal height)).
/// fails_when: the frame walks/clones the whole history again (the lag this
/// design exists to kill). no_claim: what the first cold build costs.
#[test]
fn materialized_rows_bounded_by_window() {
    let mut app = App::new();
    push_rows(&mut app, 5000);
    paint(&mut app);
    assert!(
        app.render_state.materialized <= 24,
        "a 24-row terminal must not materialize more than its window (got {})",
        app.render_state.materialized
    );
    app.viewport.scroll_up(1000);
    paint(&mut app);
    assert!(
        app.render_state.materialized <= 24,
        "scrolled mid-history stays window-bounded (got {})",
        app.render_state.materialized
    );
}

/// protects: idle frames render zero lines — the cache stands and only the
/// tail/window are touched (design §8: commit cost and idle cost are
/// separate budgets). fails_when: every frame re-walks the history.
#[test]
fn idle_frames_touch_zero_rows() {
    let mut app = App::new();
    push_rows(&mut app, 2000);
    paint(&mut app);
    let renders = app.render_state.row_renders;
    for _ in 0..100 {
        paint(&mut app);
    }
    assert_eq!(
        app.render_state.row_renders, renders,
        "idle frames must not re-render any line"
    );
}

/// protects: a pure-append commit renders only the new line(s) — 2000 rows
/// behind it stay cached. fails_when: one push re-renders the conversation.
#[test]
fn append_renders_only_the_new_line() {
    let mut app = App::new();
    push_rows(&mut app, 2000);
    paint(&mut app);
    let renders = app.render_state.row_renders;
    app.push_system("tail line");
    paint(&mut app);
    assert_eq!(app.render_state.row_renders, renders + 1);
}

/// protects: the user-message fold survives windowing — one marker for the
/// hidden middle, the hidden rows in the middle never appear, the head and
/// tail rows do (design §5.1: neighbor effects are baked into layout rows).
/// fails_when: scrolling across the fold shows the middle, duplicates the
/// marker, or drops the head/tail rows.
#[test]
fn fold_marker_survives_windowing() {
    let mut app = App::new();
    // A 40-row user message folds to 8 head rows + 1 marker + 2 tail rows.
    let body: String = (0..40)
        .map(|i| format!("user line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    app.transcript.push_user(&body);
    paint(&mut app);
    // The fold's whole contribution reads through the map: 8 head rows, one
    // marker, 2 tail rows — and never a hidden middle row.
    let rows: Vec<String> = app.visual_map.texts().to_vec();
    let markers = rows.iter().filter(|r| r.contains("lines hidden")).count();
    assert_eq!(markers, 1, "exactly one fold marker: {rows:?}");
    assert!(
        !rows.iter().any(|r| r.contains("user line 20")),
        "the hidden middle never appears: {rows:?}"
    );
    assert!(
        rows.iter().any(|r| r.contains("user line 0")),
        "head rows show: {rows:?}"
    );
    assert!(
        rows.iter().any(|r| r.contains("user line 39")),
        "tail rows show: {rows:?}"
    );
}

/// protects: idle frames never move the reader — the window head is stable
/// across paints when nothing changed (anchor semantics preserved through
/// the cache). fails_when: the view drifts or jumps on repaint.
#[test]
fn scroll_position_stable_across_idle_frames() {
    let mut app = App::new();
    push_rows(&mut app, 500);
    paint(&mut app);
    app.viewport.scroll_up(40);
    paint(&mut app);
    let head1 = app.viewport.window_range(app.visual_map.len(), 16).start;
    for _ in 0..5 {
        paint(&mut app);
    }
    let head2 = app.viewport.window_range(app.visual_map.len(), 16).start;
    assert_eq!(head1, head2, "idle repaints must not move the reader");
}

/// protects: an in-place row edit (tool settle) re-renders THAT row and
/// keeps the rest cached — the dirty channel is per-row, not structural.
/// fails_when: every tool settlement rebuilds the conversation.
#[test]
fn row_edit_renders_only_the_dirty_row() {
    let mut app = App::new();
    push_rows(&mut app, 2000);
    paint(&mut app);
    let (renders, builds) = (app.render_state.row_renders, app.render_state.builds);
    // Simulate a settle: edit row 3 in place and mark it.
    app.transcript.output[3].text = "row 3 settled".into();
    app.transcript.mark_row_mutated(3);
    paint(&mut app);
    assert_eq!(
        app.render_state.row_renders,
        renders + 1,
        "exactly the dirty row re-renders"
    );
    assert_eq!(
        app.render_state.builds,
        builds + 1,
        "a dirty-row pass is one warm walk"
    );
    assert!(
        app.visual_map
            .texts()
            .iter()
            .any(|t| t.contains("row 3 settled")),
        "the edit is visible"
    );
}

/// protects: the scrollback fuse drains the oldest rows down to its target,
/// marks the splice so anchors translate, and says so once (design §3③).
/// fails_when: a runaway session grows past the ceiling without bound, or
/// the drain panics/moves the reader off its anchor.
#[test]
fn fuse_drains_head_and_notices_once() {
    let mut app = App::new();
    push_rows(&mut app, 300);
    paint(&mut app);
    app.render_state.fuse_max = 200;
    app.render_state.fuse_target = 180;
    paint(&mut app); // the fuse triggers from last frame's count
    assert!(
        app.transcript.len() < 300,
        "the head drains (got {})",
        app.transcript.len()
    );
    assert!(app.transcript.len() <= 185, "down to near target");
    let texts: Vec<String> = app.visual_map.texts().to_vec();
    let notices = texts
        .iter()
        .filter(|t| t.contains("older output archived to session.log"))
        .count();
    assert_eq!(notices, 1, "the fuse says so once: {texts:?}");
    // The view still works: scroll math is consistent, no panic.
    paint(&mut app);
    app.viewport.scroll_up(30);
    paint(&mut app);
}

/// protects: the LRU budget bounds cached rows while offsets stand — far
/// rows lose their rendered rows and re-fill on demand when scrolled back
/// (design §3③: eviction never moves the reader). fails_when: eviction
/// drops row counts (window drifts) or the far rows cannot come back.
/// negative-probe partner: `row_cache::tests::eviction_is_ineffective_when_violated`.
#[test]
fn lru_evicts_far_rows_and_refills_on_scroll() {
    let mut app = App::new();
    push_rows(&mut app, 500);
    paint(&mut app);
    app.render_state.cache.set_budget(50);
    paint(&mut app); // eviction runs with the new budget
    let total = app.visual_map.len();
    assert_eq!(total, 500, "row counts stand through eviction");
    assert!(
        app.render_state.cache.cached_rows() <= 50 + 24,
        "cache respects the budget (got {})",
        app.render_state.cache.cached_rows()
    );
    // Scroll far away (the evicted top): those rows re-fill on demand.
    let renders = app.render_state.row_renders;
    app.viewport.scroll_to_top();
    paint(&mut app);
    assert!(
        app.render_state.row_renders > renders,
        "scrolled-back rows re-render on demand"
    );
    app.viewport.scroll_to_bottom();
    paint(&mut app);
    assert_eq!(
        app.visual_map.len(),
        500,
        "the map never shrinks from eviction"
    );
}

/// protects: a settle whose re-render changes the line's ROW COUNT survives
/// the render. An `Edit` overwrite (mode=write on an existing file) swaps the
/// staged folded block for a real old→new diff (settle_tool_call), so the same
/// OutputLine grows from a handful of preview rows into a full diff block — an
/// in-place edit the row cache must re-slice, not assert on. fails_when: the
/// first overwrite settle after a warm build panics the draw — the exact live
/// failure (session 20261202_e83f6cd8: 758 caught draw panics, terminal
/// destroyed).
#[test]
fn settle_row_count_change_survives_render() {
    let mut app = App::new();
    app.push_system("start");
    app.handle_event(TuiEvent::Runtime(RuntimeEvent::ActionStarted {
        session_id: SessionId::new(1),
        tool_name: "Edit".to_string(),
        args_json: serde_json::json!({"path": "a.pub", "mode": "write", "content": "line1\nline2"})
            .to_string(),
        agent_id: None,
        trace_id: None,
    }));
    paint(&mut app); // warm build: the folded block is cached at its old count
    app.handle_event(TuiEvent::Runtime(RuntimeEvent::ActionFinished {
        session_id: SessionId::new(1),
        tool_name: "Edit".to_string(),
        summary: "Wrote a.pub (2 lines)".to_string(),
        denied: false,
        details: Some(serde_json::json!({
            "write_mode": "overwrite",
            "old_content": "old1\nold2",
            "path": "a.pub",
        })),
        agent_id: None,
        trace_id: None,
    }));
    paint(&mut app); // the diff block re-render changes the row count
    let texts: Vec<String> = app.visual_map.texts().to_vec();
    assert!(
        texts.iter().any(|t| t.contains("a.pub")),
        "the settled block is visible: {texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|t| t.contains('│') || t.contains("+") || t.contains("-")),
        "the swap landed a real diff block: {texts:?}"
    );
}
