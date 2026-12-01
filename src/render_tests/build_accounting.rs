//! Construction-count accounting (design §8): the committed build is
//! expensive (markdown + wrap of the whole history) and must run only when
//! the transcript revision, wrap width, or view mode moves. Idle frames pay
//! O(tail + window) instead. No wall-clock assertions — count builds.

use super::super::*;
use crate::app::{SubAgentState, SubAgentStatus};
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

/// protects: a quiet transcript repaints without rebuilding — 100 frames of
/// spinner/resize-free drawing must not re-walk the committed history.
/// fails_when: every frame re-runs the full build (the lag this whole design
/// removes). no_claim: what the build costs when it does run.
#[test]
fn idle_frames_do_not_rebuild_committed() {
    let mut app = App::new();
    push_rows(&mut app, 50);
    paint(&mut app);
    let builds = app.render_state.builds;
    assert_eq!(builds, 1, "the first frame builds once");
    for _ in 0..100 {
        paint(&mut app);
    }
    assert_eq!(
        app.render_state.builds, builds,
        "idle frames must not rebuild the committed transcript"
    );
}

/// protects: a pure-append commit renders ONLY the new line — no full
/// rebuild walks the history again (design §8: commit cost O(new rows)).
/// fails_when: every commit re-renders the whole conversation (the hitch
/// this phase removes), or the append goes missing (stale tail).
#[test]
fn commit_appends_without_full_rebuild() {
    let mut app = App::new();
    push_rows(&mut app, 50);
    paint(&mut app);
    let (builds, appends, renders) = (
        app.render_state.builds,
        app.render_state.appends,
        app.render_state.row_renders,
    );
    app.push_system("one more line");
    paint(&mut app);
    paint(&mut app);
    assert_eq!(
        app.render_state.builds, builds,
        "an append must not full-rebuild"
    );
    assert_eq!(app.render_state.appends, appends + 1);
    assert_eq!(
        app.render_state.row_renders,
        renders + 1,
        "exactly the one new line renders"
    );
}

/// protects: the view mode is part of the cache key — process rows hide in
/// the default view and appear in `/audit`, so a flip must rebuild.
/// fails_when: Ctrl+O or `/audit` shows the previous mode's rows.
#[test]
fn mode_flip_invalidates_cache() {
    let mut app = App::new();
    push_rows(&mut app, 50);
    paint(&mut app);
    let builds = app.render_state.builds;
    app.show_thoughts = !app.show_thoughts;
    paint(&mut app);
    assert_eq!(
        app.render_state.builds,
        builds + 1,
        "show_thoughts rebuilds"
    );
    app.audit_view = !app.audit_view;
    paint(&mut app);
    assert_eq!(app.render_state.builds, builds + 2, "audit_view rebuilds");
}

/// protects: re-wrap (terminal width change) invalidates — rows are wrapped
/// at build time, so a width change without a rebuild would clip or shred.
#[test]
fn width_change_invalidates_cache() {
    let mut app = App::new();
    push_rows(&mut app, 50);
    paint(&mut app);
    let builds = app.render_state.builds;
    app.transcript.set_wrap_width(40);
    paint(&mut app);
    assert_eq!(app.render_state.builds, builds + 1);
}

/// protects: the cache never serves another agent's rows — a sub-agent focus
/// view always rebuilds (its transcript is a plain Vec with no revision).
#[test]
fn sub_agent_view_never_hits_the_root_cache() {
    let mut app = App::new();
    push_rows(&mut app, 20);
    paint(&mut app);
    let builds = app.render_state.builds;
    app.sub_agent_transcripts.insert(
        "child-1".into(),
        vec![OutputLine::new("child row", LineKind::Normal)],
    );
    app.sub_agents.insert(
        "child-1".into(),
        SubAgentState {
            name: "child".into(),
            status: SubAgentStatus::Running,
            files: vec![],
            started_at: std::time::Instant::now(),
            completed_at: None,
            last_tool_at: std::time::Instant::now(),
            events: Vec::new(),
        },
    );
    app.task_panel.focus = FocusTarget::TaskList("child-1".into());
    paint(&mut app);
    paint(&mut app);
    assert_eq!(
        app.render_state.builds,
        builds + 2,
        "every child-view frame rebuilds; the root key must not cache it"
    );
}
