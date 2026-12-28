//! Regression for the 20261208 row-shift class (session 20261208_d9c3552b):
//! the selection copy reads the visual map's texts while the screen shows the
//! row cache's rows. When a cache re-fill renders a line with a different row
//! count than recorded, the cache's prefix re-slices under the map — the copy
//! then lands on a neighboring row's text while the highlight looks right.
//!
//! protects: a re-fill whose row count differs from the recorded count marks
//! the map stale, and the next frame rebuilds the head before any press/copy
//! can read the drifted numbering. fails_when: the divergence persists past
//! one frame (the incident's permanent "拷出来是下一行同列的数据"). no_claim:
//! why a re-render changes row counts (fold/table drift is the standing
//! suspect) — the invariant guard is the defense.

use super::super::*;
use crossterm::event::{MouseButton, MouseEventKind};
use phi_tui::lines::OutputLine;

fn push_line(app: &mut App, text: &str) {
    app.transcript.push(OutputLine {
        spans: None,
        original: None,
        detail: None,
        text: text.into(),
        kind: LineKind::Normal,
        tool_state: None,
        process: false,
    });
}

/// The buffer row whose cells contain `needle`, as (y, x0).
fn row_of(buf: &Buffer, width: usize, needle: &str) -> Option<(usize, usize)> {
    for y in 0..buf.area.height as usize {
        let mut row = String::new();
        let mut col_of_byte: Vec<usize> = Vec::new();
        let mut x = 0usize;
        while x < width {
            let sym = buf.content()[y * width + x].symbol();
            for _ in 0..sym.len() {
                col_of_byte.push(x);
            }
            row.push_str(sym);
            x += sym.width().max(1);
        }
        if let Some(byte) = row.find(needle) {
            return Some((y, col_of_byte[byte]));
        }
    }
    None
}

#[test]
fn a_refill_row_count_drift_heals_before_the_next_copy() {
    let width = 100u16;
    let height = 30u16;
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut app = App::new();
    for i in 0..10 {
        push_line(&mut app, &format!("filler line {i}"));
    }
    push_line(&mut app, "the phrase the user sees and drags over");
    terminal.draw(|f| draw(f, &mut app)).unwrap();

    // Baseline: a drag over the phrase copies the phrase.
    let buf = terminal.backend().buffer().clone();
    let (y, x) =
        row_of(&buf, width as usize, "the phrase the user sees").expect("phrase on screen");
    app.handle_mouse(
        MouseEventKind::Down(MouseButton::Left),
        x as u16,
        y as u16,
        width,
        height,
    );
    app.handle_mouse(
        MouseEventKind::Drag(MouseButton::Left),
        (x + 23) as u16,
        y as u16,
        width,
        height,
    );
    assert_eq!(app.selection_text(), "the phrase the user sees");
    app.clear_selection();

    // The incident's divergence: line 1's rows were LRU-dropped and the
    // on-demand re-fill renders it with a different row count (the fold
    // table drifted since the map build — the standing suspect), so the
    // cache's prefix re-slices under the map.
    app.render_state.fold.skip[1] = true;
    app.render_state.cache.drop_line(1);

    // The divergence frame: the refill happens here.
    terminal.draw(|f| draw(f, &mut app)).unwrap();
    // The heal frame: map_stale must force a head rebuild.
    terminal.draw(|f| draw(f, &mut app)).unwrap();

    // What you see is what you copy — at the phrase's screen position.
    let buf = terminal.backend().buffer().clone();
    let (y, x) =
        row_of(&buf, width as usize, "the phrase the user sees").expect("phrase on screen");
    app.handle_mouse(
        MouseEventKind::Down(MouseButton::Left),
        x as u16,
        y as u16,
        width,
        height,
    );
    app.handle_mouse(
        MouseEventKind::Drag(MouseButton::Left),
        (x + 23) as u16,
        y as u16,
        width,
        height,
    );
    assert_eq!(
        app.selection_text(),
        "the phrase the user sees",
        "copy read the map's drifted numbering instead of the painted row"
    );
}

/// protects: the truncate seam (2026-12-08_d41ad9cf live-stream incident) —
/// when the cache's rows move under the map without a map build, the next
/// render repairs the head BEFORE any press/copy can read the stale rows.
/// fails_when: the stale tail-era rows survive in the map and the copy lands
/// on the neighboring row ("写完这一段…" dropped, the row below pasted).
/// no_claim: which upstream flow moved the cache (the live-stream handoff is
/// the standing suspect) — the seam guard is the defense.
#[test]
fn a_cache_shift_under_the_map_heals_before_the_next_copy() {
    use crate::render::layout::CachedRow;
    use phi_tui::visual::Seam;

    let width = 100u16;
    let height = 30u16;
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut app = App::new();
    push_line(
        &mut app,
        "first line wraps at the wide width so it owns two visual rows of its own",
    );
    push_line(&mut app, "the phrase the user sees and drags over");
    terminal.draw(|f| draw(f, &mut app)).unwrap();

    // Baseline: a drag over the phrase copies the phrase.
    let buf = terminal.backend().buffer().clone();
    let (y, x) = row_of(&buf, width as usize, "the phrase the user sees").expect("on screen");
    app.handle_mouse(
        MouseEventKind::Down(MouseButton::Left),
        x as u16,
        y as u16,
        width,
        height,
    );
    app.handle_mouse(
        MouseEventKind::Drag(MouseButton::Left),
        (x + 23) as u16,
        y as u16,
        width,
        height,
    );
    assert_eq!(app.selection_text(), "the phrase the user sees");
    app.clear_selection();

    // The incident's drift: line 0 re-fills with ONE row instead of two and
    // the prefix re-slices — the cache's numbering moves under the map.
    app.render_state.cache.set_rows(
        0,
        vec![CachedRow {
            styled: Line::from("short"),
            text: "short".to_string(),
            seam: Seam::Break,
            mapped: true,
            lead: 0,
        }],
    );

    // The heal frame: the truncate seam must rebuild the head.
    terminal.draw(|f| draw(f, &mut app)).unwrap();

    let buf = terminal.backend().buffer().clone();
    let (y, x) = row_of(&buf, width as usize, "the phrase the user sees").expect("on screen");
    app.handle_mouse(
        MouseEventKind::Down(MouseButton::Left),
        x as u16,
        y as u16,
        width,
        height,
    );
    app.handle_mouse(
        MouseEventKind::Drag(MouseButton::Left),
        (x + 23) as u16,
        y as u16,
        width,
        height,
    );
    assert_eq!(
        app.selection_text(),
        "the phrase the user sees",
        "copy read the map's stale numbering instead of the painted row"
    );
}

/// protects: the map/cache shrink-drain (2026-12-26 map/cache drift, session
/// 20261226_d7fc5a74) — a transcript shrink leaves a stale cache line past the
/// transcript whose recorded count keeps inflating `total_rows`, so the map's
/// head and the cache's totals fall out of step and the guard trips every frame.
/// fails_when: the stale line survives the rebuild and `cache.line_count()`
/// stays past the transcript. no_claim: which upstream shrink ran (splice /
/// rotation) — the invariant that the cache never holds lines past the
/// transcript is the defense.
#[test]
fn a_stale_cache_line_past_the_transcript_is_drained_on_rebuild() {
    use crate::render::layout::CachedRow;
    use phi_tui::visual::Seam;

    let width = 100u16;
    let height = 30u16;
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut app = App::new();
    for i in 0..3 {
        push_line(&mut app, &format!("filler line {i}"));
    }
    terminal.draw(|f| draw(f, &mut app)).unwrap();
    let lines = app.transcript.len();
    assert_eq!(app.render_state.cache.line_count(), lines);

    // The incident's shape: a stale cache line past the transcript (a shrink
    // dropped the source line but its cache count stood).
    app.render_state.cache.push_line(vec![CachedRow {
        styled: Line::from("stale"),
        text: "stale".to_string(),
        seam: Seam::Break,
        mapped: true,
        lead: 0,
    }]);
    assert_eq!(app.render_state.cache.line_count(), lines + 1);

    // The next build must drain it (the map/cache guard trips and rebuilds).
    terminal.draw(|f| draw(f, &mut app)).unwrap();
    assert_eq!(
        app.render_state.cache.line_count(),
        lines,
        "the stale line past the transcript must be drained, not counted"
    );
}
