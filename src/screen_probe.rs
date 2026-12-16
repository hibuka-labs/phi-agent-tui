//! Screen-integrity forensics: does the terminal's grid still match the app's?
//!
//! The failure family (20261014_25c28bee, 20261210, and the live
//! 20261214_167b257e / 20261210_52e9fd86 incident): the composer band loses a
//! row or a rule, `Ctrl+L` heals it, app state is clean (no panic, no resize),
//! and the tty has **no third-party writer**. The renderer diffs, so it only
//! resends *changed* cells. Once the real grid is displaced (an autowrap, a
//! scroll, a terminal-side redraw the app cannot see), a static band such as
//! the composer is never repainted — which is exactly why only a full
//! `terminal.clear()` (Ctrl+L) brings it back. `snapshot_text` reads ratatui's
//! *intended* buffer and is always clean, so the flipbook cannot witness this.
//!
//! Terminals disagree on a cell read-back protocol. DECRQCRA (`CSI … * y`,
//! checksum a rectangle) is standard but Terminal.app does not answer it
//! (verified 2026-12-14). What every VT does answer is `CSI 6n`, a cursor
//! position report. And the app already parks the *real* cursor on the composer
//! caret every frame (`render::frame::render_composer`). So one `CSI 6n` per
//! frame — or once a second while idle — compares the position the terminal
//! *reports* against the position the app last *set*. A drift means the real
//! grid moved under the diff renderer: the exact precondition for the vanished
//! composer, caught before the user notices.
//!
//! Cost is one escape-sequence round-trip; off unless the product opts in
//! (`ShellSpec.screen_probe`). It must run where it is the only input reader
//! for the round-trip (the run loop's pump), so the reply is consumed here and
//! never leaks into the key queue — crossterm filters `CursorPosition` replies
//! out of the key stream by design.

use std::io;

use ratatui::layout::Position;

/// What a cursor-integrity check found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorIntegrity {
    /// The terminal reports the cursor exactly where the app parked it.
    InSync,
    /// The terminal reports a different cell — the grid drifted under the app.
    Drifted {
        expected: Position,
        actual: Position,
    },
    /// The terminal did not answer the position query (older/limited terminal,
    /// or output interleaved); inconclusive, not a fault.
    NoAnswer,
}

impl CursorIntegrity {
    /// A drift that is *not* explained by the cursor being on a just-typed
    /// cell. We only trust drift where the two differ by a whole row or more,
    /// or by several columns — a one-column gap is routinely the IME moving
    /// the caret within the line and is not the band-shift we hunt.
    pub fn is_band_shift(&self) -> bool {
        match self {
            CursorIntegrity::Drifted { expected, actual } => {
                expected.y != actual.y || expected.x.abs_diff(actual.x) >= 3
            }
            _ => false,
        }
    }
}

/// Pure core: classify a (expected, reported) pair. Split out so the rule is
/// pin-able without a terminal.
pub fn classify(expected: Position, reported: io::Result<Position>) -> CursorIntegrity {
    match reported {
        Ok(actual) if actual == expected => CursorIntegrity::InSync,
        Ok(actual) => CursorIntegrity::Drifted { expected, actual },
        Err(_) => CursorIntegrity::NoAnswer,
    }
}

/// Ask the terminal where the cursor is and compare with the app's belief.
///
/// Blocks for at most crossterm's internal DSR timeout (2 s) on a terminal
/// that never answers; callers gate it to at most 1 Hz so a dead query cannot
/// stall the loop.
pub fn check_cursor(expected: Position) -> CursorIntegrity {
    let reported = crossterm::cursor::position().map(|(x, y)| Position { x, y });
    classify(expected, reported)
}

/// Format a result for the session log: one greppable line.
pub fn format_result(result: CursorIntegrity) -> String {
    match result {
        CursorIntegrity::InSync => "screen-probe: cursor in sync".to_string(),
        CursorIntegrity::Drifted { expected, actual } => format!(
            "screen-probe: CURSOR DRIFT expected=({},{}) actual=({},{}) — grid moved under the diff renderer",
            expected.x, expected.y, actual.x, actual.y
        ),
        CursorIntegrity::NoAnswer => "screen-probe: cursor query unanswered".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pos(x: u16, y: u16) -> Position {
        Position { x, y }
    }

    #[test]
    fn same_cell_is_in_sync() {
        assert_eq!(
            classify(pos(5, 10), Ok(pos(5, 10))),
            CursorIntegrity::InSync
        );
    }

    #[test]
    fn a_whole_row_off_is_a_band_shift() {
        let d = classify(pos(5, 10), Ok(pos(5, 11)));
        assert_eq!(
            d,
            CursorIntegrity::Drifted {
                expected: pos(5, 10),
                actual: pos(5, 11)
            }
        );
        assert!(d.is_band_shift(), "a row offset is the composer-shift tell");
    }

    #[test]
    fn a_small_column_nudge_is_not_a_band_shift() {
        // IME preedit routinely moves the caret one or two columns.
        assert!(!classify(pos(5, 10), Ok(pos(6, 10))).is_band_shift());
        assert!(!classify(pos(5, 10), Ok(pos(7, 10))).is_band_shift());
        assert!(classify(pos(5, 10), Ok(pos(8, 10))).is_band_shift());
    }

    #[test]
    fn no_reply_is_inconclusive_not_a_fault() {
        let r = classify(pos(1, 1), Err(io::Error::other("no DSR")));
        assert_eq!(r, CursorIntegrity::NoAnswer);
        assert!(!r.is_band_shift());
    }

    #[test]
    fn the_log_line_names_both_positions() {
        let line = format_result(CursorIntegrity::Drifted {
            expected: pos(2, 54),
            actual: pos(2, 55),
        });
        assert!(line.contains("DRIFT"));
        assert!(line.contains("(2,54)") && line.contains("(2,55)"));
    }
}
