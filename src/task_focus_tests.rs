//! Design-verify tests for the task-list nav-ring machine (design
//! `notes/task-panel-nav-ring-design.md`, 2026-12-23).
//!
//! Two states only: S0 collapsed (FocusTarget::Input, no face) ⇄ S1 in-list
//! (FocusTarget::TaskList(id), face visible). Entering is the ↓ ring (top
//! row), leaving is any boundary — the list vanishes with the focus. Covers
//! the ring boundaries, ack-on-enter, typing takeover (打字即接管), the death
//! sweeps and their exemptions.

use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyModifiers};

use crate::app::{App, FocusTarget, SubAgentState, SubAgentStatus};
use crate::task_layout::status_glyph;

// ── fixtures ────────────────────────────────────────────────────────────────

/// A running sub-agent row whose spawn time is `offset` seconds ago, so row
/// order (spawn order) is deterministic in tests.
fn running_agent(name: &str, offset: u64) -> SubAgentState {
    SubAgentState {
        name: name.to_string(),
        status: SubAgentStatus::Running,
        files: Vec::new(),
        started_at: Instant::now() - Duration::from_secs(offset),
        completed_at: None,
        last_tool_at: Instant::now(),
        events: Vec::new(),
    }
}

fn insert(app: &mut App, id: &str, name: &str, offset: u64) {
    app.sub_agents
        .insert(id.to_string(), running_agent(name, offset));
}

fn key(app: &mut App, code: KeyCode) {
    app.handle_key(code, KeyModifiers::NONE);
}

/// The ↓ ring entry from the composer (history at the draft edge, cursor on
/// the last line) — the only way into the list since Ctrl+T was removed.
fn open_list(app: &mut App) {
    key(app, KeyCode::Down);
}

fn sel(app: &App) -> Option<String> {
    app.task_panel.selected_id().map(str::to_string)
}

fn ids(app: &App) -> Vec<String> {
    app.task_rows().iter().map(|r| r.id().to_string()).collect()
}

fn fail(app: &mut App, id: &str) {
    app.mark_sub_agent_finished(
        id,
        SubAgentStatus::Failed {
            summary: "boom".into(),
        },
    );
}

// ── ring entry/exit (design §1 key table) ───────────────────────────────────

#[test]
fn down_enters_the_list_at_the_top_row_and_walks_out_at_the_bottom() {
    let mut app = App::new();
    insert(&mut app, "root/a", "a", 3);
    insert(&mut app, "root/b", "b", 2);
    insert(&mut app, "root/c", "c", 1);

    open_list(&mut app);
    assert!(app.task_panel.frame_open, "↓ opens the list");
    assert_eq!(
        sel(&app).as_deref(),
        Some("root/a"),
        "the ring lands on the TOP row"
    );

    key(&mut app, KeyCode::Down);
    assert_eq!(sel(&app).as_deref(), Some("root/b"));
    key(&mut app, KeyCode::Down);
    assert_eq!(sel(&app).as_deref(), Some("root/c"));

    // ↓ past the last row — back to the composer, the list vanishes.
    key(&mut app, KeyCode::Down);
    assert_eq!(app.task_panel.focus, FocusTarget::Input);
    assert!(!app.task_panel.frame_open, "focus leaves a row ⇒ no face");
}

#[test]
fn up_at_the_top_row_returns_to_the_composer() {
    let mut app = App::new();
    insert(&mut app, "root/a", "a", 2);
    insert(&mut app, "root/b", "b", 1);

    open_list(&mut app);
    assert_eq!(sel(&app).as_deref(), Some("root/a"));
    key(&mut app, KeyCode::Down);
    assert_eq!(sel(&app).as_deref(), Some("root/b"));
    key(&mut app, KeyCode::Up);
    assert_eq!(sel(&app).as_deref(), Some("root/a"), "↑ walks back up");

    // ↑ at the top row — the ring exits upward into the composer.
    key(&mut app, KeyCode::Up);
    assert_eq!(app.task_panel.focus, FocusTarget::Input);
    assert!(!app.task_panel.frame_open);
}

#[test]
fn up_at_the_composer_never_opens_the_list() {
    let mut app = App::new();
    insert(&mut app, "root/a", "a", 1);

    // The old "↑ opens the frame" convention is retired: ↑ is history only.
    key(&mut app, KeyCode::Up);
    assert!(!app.task_panel.frame_open, "↑ must not open the list");
    assert_eq!(app.task_panel.focus, FocusTarget::Input);
}

#[test]
fn the_list_never_opens_without_rows() {
    let mut app = App::new();
    // 框跟着事走: no rows, no face — ↓ must not open an empty list.
    open_list(&mut app);
    assert!(!app.task_panel.frame_open);
    assert_eq!(app.task_panel.focus, FocusTarget::Input);
    assert!(!app.should_show_task_panel());
}

#[test]
fn down_walks_the_cursor_lines_before_the_ring_exit() {
    // Multi-line drafts keep their cursor keys: ↓ only leaves through the
    // ring on the LAST line (nav-ring §1, shell convention).
    let mut app = App::new();
    insert(&mut app, "root/a", "a", 1);
    app.composer.insert_str("a\nb\nc");
    key(&mut app, KeyCode::Up); // history is empty — cursor up to line 1
    assert_eq!(app.composer.cursor().0, 1);

    key(&mut app, KeyCode::Down);
    assert_eq!(app.composer.cursor().0, 2, "↓ moves the cursor first");
    assert!(!app.task_panel.frame_open, "and does not open the list");

    key(&mut app, KeyCode::Down);
    assert!(
        app.task_panel.frame_open,
        "the last line falls into the ring"
    );
}

#[test]
fn escape_closes_the_list_and_keeps_the_draft() {
    let mut app = App::new();
    insert(&mut app, "root/a", "a", 1);
    app.composer.insert_str("draft");
    open_list(&mut app);
    assert!(sel(&app).is_some());

    // D8: Esc only closes the list — the draft must survive untouched.
    assert!(app.task_list_escape(), "in-list Esc is consumed");
    assert!(!app.task_panel.frame_open);
    assert_eq!(app.task_panel.focus, FocusTarget::Input);
    assert_eq!(app.composer.text(), "draft");

    // At the composer the key is not ours: normal Esc semantics take it.
    assert!(!app.task_list_escape(), "S0 must not consume Esc");
}

// ── in-list navigation ──────────────────────────────────────────────────────

#[test]
fn home_end_and_page_move_the_selection() {
    let mut app = App::new();
    for i in 0..10 {
        insert(
            &mut app,
            &format!("root/{i:02}"),
            &format!("n{i:02}"),
            20 - i,
        );
    }
    open_list(&mut app);
    assert_eq!(sel(&app).as_deref(), Some("root/00"), "top row");

    key(&mut app, KeyCode::End);
    assert_eq!(sel(&app).as_deref(), Some("root/09"));
    key(&mut app, KeyCode::Home);
    assert_eq!(sel(&app).as_deref(), Some("root/00"));

    // PgUp/PgDn move by one window page (view_rows, default 6).
    key(&mut app, KeyCode::PageDown);
    assert_eq!(sel(&app).as_deref(), Some("root/06"));
    key(&mut app, KeyCode::PageUp);
    assert_eq!(sel(&app).as_deref(), Some("root/00"));
}

// ── ack-on-enter (D10, entering is coming to look) ──────────────────────────

#[test]
fn entering_the_list_acks_failures_and_lands_on_the_top_row() {
    let mut app = App::new();
    insert(&mut app, "root/a", "a", 3);
    insert(&mut app, "root/b", "b", 2);
    insert(&mut app, "root/c", "c", 1);
    fail(&mut app, "root/b");

    open_list(&mut app);
    assert_eq!(
        sel(&app).as_deref(),
        Some("root/a"),
        "landing is uniform — the ✗n badge is the failure alarm"
    );
    assert!(
        app.task_panel.unacked_failures.is_empty(),
        "entering acks every outstanding failure (D10)"
    );
}

// ── typing takeover (Rev 2026-11-04) ────────────────────────────────────────

#[test]
fn typing_hands_the_keyboard_back_to_the_composer() {
    let mut app = App::new();
    insert(&mut app, "root/a", "a", 1);
    open_list(&mut app);
    assert!(sel(&app).is_some());

    app.handle_key(KeyCode::Char('h'), KeyModifiers::NONE);
    assert_eq!(app.task_panel.focus, FocusTarget::Input, "typing takeover");
    assert!(
        !app.task_panel.frame_open,
        "the list vanishes with the focus"
    );
    assert_eq!(app.composer.text(), "h", "the key still types");

    // The walked-away pin demotes to a corpse (pin-release): a lingering pin
    // would block the all-complete sweep.
    assert!(app.task_panel.touched.contains("root/a"));

    // Enter steals too: re-enter, then submit (empty) — focus ends at Input.
    open_list(&mut app);
    assert!(sel(&app).is_some());
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.task_panel.focus, FocusTarget::Input);
    assert!(!app.task_panel.frame_open);
}

// ── display set + death sweeps (Rev 2026-11-04) ────────────────────────────

#[test]
fn a_touchless_terminal_row_hides_the_moment_it_lands() {
    let mut app = App::new();
    insert(&mut app, "root/a", "a", 2);
    insert(&mut app, "root/b", "b", 1);
    app.mark_sub_agent_finished("root/a", SubAgentStatus::Done);

    // Hide-on-complete 完成即隐: the row leaves the display set at the terminal …
    assert_eq!(ids(&app), ["root/b"]);
    // … but the store keeps it until a death sweep (late fan-in reports).
    assert!(app.sub_agents.contains_key("root/a"));
    app.turn_end_sweep();
    assert!(
        !app.sub_agents.contains_key("root/a"),
        "untouched terminal rows go at the sweep"
    );
}

#[test]
fn auto_sweep_clears_the_face_when_everything_is_done() {
    let mut app = App::new();
    insert(&mut app, "root/a", "a", 1);
    open_list(&mut app); // pins root/a — a selection waits for the next death point
    app.mark_sub_agent_finished("root/a", SubAgentStatus::Done);
    assert!(
        app.sub_agents.contains_key("root/a"),
        "the pinned row blocks the sweep even at all-complete"
    );
    assert_eq!(
        ids(&app),
        ["root/a"],
        "inspection freeze: the pinned row shows"
    );

    // Walk away: the pin demotes to a corpse and the sweep is now due.
    assert!(app.task_list_escape());
    assert!(!app.sub_agents.contains_key("root/a"), "all-complete sweep");
    assert!(
        !app.task_panel.frame_open,
        "the frame follows the work: no rows, no face"
    );
    assert_eq!(app.task_panel.focus, FocusTarget::Input);
}

#[test]
fn turn_end_sweep_removes_corpses_but_spares_the_pin_and_the_remnant() {
    let mut app = App::new();
    insert(&mut app, "root/a", "a", 3);
    insert(&mut app, "root/b", "b", 2);
    insert(&mut app, "root/c", "c", 1);
    open_list(&mut app); // lands root/a
    key(&mut app, KeyCode::Down); // root/b
    key(&mut app, KeyCode::Down); // root/c — every row touched, pin on root/c

    app.mark_sub_agent_finished("root/a", SubAgentStatus::Done);
    fail(&mut app, "root/b");
    app.mark_sub_agent_finished("root/c", SubAgentStatus::Done);

    assert_eq!(ids(&app), ["root/a", "root/b", "root/c"]);
    app.turn_end_sweep();
    // root/a was a swept corpse; the pin (root/c) and the unacked failure
    // (root/b) survive — principle ① / the worst residue.
    assert_eq!(ids(&app), ["root/b", "root/c"]);
    assert!(!app.sub_agents.contains_key("root/a"));
    assert!(app.sub_agents.contains_key("root/b"));
    assert!(app.sub_agents.contains_key("root/c"));
    assert!(app.task_panel.frame_open, "the face still has rows");
}

#[test]
fn an_unacked_failure_remnant_lingers_until_seen() {
    let mut app = App::new();
    insert(&mut app, "root/a", "a", 1);
    fail(&mut app, "root/a");

    // No auto-expand (retired): the ✗n badge is the alarm — and the remnant
    // row outlives every sweep until the user comes to look.
    assert!(!app.task_panel.frame_open);
    assert_eq!(ids(&app), ["root/a"], "the remnant keeps its row");
    app.turn_end_sweep();
    assert!(
        app.sub_agents.contains_key("root/a"),
        "the worst residue is the red failure row"
    );

    // Coming to look (entering the list) lands on it and acks it away.
    open_list(&mut app);
    assert_eq!(sel(&app).as_deref(), Some("root/a"));
    assert!(app.task_panel.unacked_failures.is_empty());
}

// ── three-way encoding (design detail 6) ────────────────────────────────────

#[test]
fn failure_and_cancel_encode_three_ways_each() {
    let mut app = App::new();
    insert(&mut app, "root/bad", "bad", 2);
    insert(&mut app, "root/nope", "nope", 1);
    fail(&mut app, "root/bad");
    app.mark_sub_agent_finished("root/nope", SubAgentStatus::Cancelled);

    // Failure: red `!` row + a `FAILED (…)` verdict and ledger marker.
    let (glyph, tint) = status_glyph(&SubAgentStatus::Failed {
        summary: "boom".into(),
    });
    assert_eq!(glyph, "!");
    assert_eq!(tint, crate::task_layout::RowTint::Error);
    assert!(
        app.transcript
            .output
            .iter()
            .any(|l| l.text == "* [root/bad] FAILED (boom)"),
        "transcript must record the failure: {:?}",
        app.transcript
            .output
            .iter()
            .map(|l| &l.text)
            .collect::<Vec<_>>()
    );

    // Cancel: yellow `-` row + a `CANCELLED` marker — never red (D9).
    let (glyph, tint) = status_glyph(&SubAgentStatus::Cancelled);
    assert_eq!(glyph, "-");
    assert_eq!(tint, crate::task_layout::RowTint::Warn);
    assert!(
        app.transcript
            .output
            .iter()
            .any(|l| l.text == "* [root/nope] CANCELLED"),
        "transcript must record the cancel"
    );
}
