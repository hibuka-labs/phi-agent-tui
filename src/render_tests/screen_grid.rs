//! The screen as an *external observer* sees it: replay the real byte stream a
//! frame emits through a terminal-grid model, so autowrap shifts show up.
//!
//! Session 20261210_52e9fd86 (2026-12-14, live, 5h47m): the composer band lost
//! its bottom rule; `Ctrl+L` healed it, app state was clean (no panic, no
//! resize), and the tty had NO third-party writer. What the terminal *showed*
//! was a composer row at 411 columns in a 211-column window — the `> ` input
//! row and the bottom rule wrapped into one physical line, shifting the whole
//! band up by one row and leaving a blank at the bottom. That is exactly a
//! case where `snapshot_text` (ratatui's intended buffer) disagrees with the
//! real screen, so this file tests the real screen.

use super::super::*;
use super::capture_backend::{CaptureBackend, emulate};
use ratatui::layout::Size;

/// Render `app` through the capturing backend at `cols`×`rows` and return the
/// emulated physical screen.
fn render_through_grid(
    app: &mut App,
    cols: u16,
    rows: u16,
) -> super::capture_backend::EmulatedScreen {
    let backend = CaptureBackend::new(Size {
        width: cols,
        height: rows,
    });
    let mut terminal = Terminal::new(backend).expect("capture terminal");
    terminal.draw(|f| draw(f, app)).expect("draw");
    let bytes = terminal.backend_mut().take_bytes();
    emulate(&bytes, cols as usize, rows as usize)
}

/// Identity: an ordinary idle frame at the incident geometry must show the
/// composer's two rules as two separate physical rows, and NOTHING may exceed
/// the terminal width. If this fails, the app itself is writing a shifted grid
/// and no amount of Ctrl+L is the real story.
#[test]
fn an_idle_frame_never_writes_a_row_wider_than_the_terminal() {
    let (cols, rows) = (211u16, 58u16);
    let mut app = App::new();
    app.push_system("hello");
    let screen = render_through_grid(&mut app, cols, rows);

    let oversize = screen.oversize_rows();
    assert!(
        oversize.is_empty(),
        "rows wider than the {cols}-column terminal (autowrap shift signature): {oversize:?}\n{}",
        dump(&screen)
    );

    // The composer is rule / input / rule / status — two rule rows near the
    // bottom, separated by the input row.
    let tail_start = rows as usize - 6;
    let rules: Vec<usize> = screen
        .rule_rows()
        .into_iter()
        .filter(|&r| r >= tail_start)
        .collect();
    assert_eq!(
        rules.len(),
        2,
        "composer must show its top and bottom rule as two physical rows, got {rules:?}\n{}",
        dump(&screen)
    );
}

/// Regression for the 411-column signature: a composer whose draft is exactly
/// as wide as the inner width fills the last column. If the renderer lets the
/// draft's final glyph land on the last column and then writes anything more
/// on that row, the terminal autowraps and the band shifts — the physical
/// screen (not ratatui's buffer) is what must stay within width.
#[test]
fn a_full_width_draft_does_not_push_the_bottom_rule_off_its_row() {
    let (cols, rows) = (40u16, 20u16);
    let mut app = App::new();
    // Inner width is `cols`; the composer prefixes the first line with "> " and
    // reserves the edit area to `cols - 2`. Fill it exactly.
    app.composer.insert_str(&"x".repeat(cols as usize - 2));
    let screen = render_through_grid(&mut app, cols, rows);

    let oversize = screen.oversize_rows();
    assert!(
        oversize.is_empty(),
        "a full-width draft must never produce a row wider than {cols}: {oversize:?}\n{}",
        dump(&screen)
    );

    let rules: Vec<usize> = screen.rule_rows();
    assert!(
        rules.len() >= 2,
        "both composer rules must survive on their own rows, got {rules:?}\n{}",
        dump(&screen)
    );
}

fn dump(screen: &super::capture_backend::EmulatedScreen) -> String {
    let mut out = String::new();
    for (i, row) in screen.rows.iter().enumerate() {
        out.push_str(&format!("{i:2} len={:3} |{}|\n", row.columns(), row.text));
    }
    out
}
