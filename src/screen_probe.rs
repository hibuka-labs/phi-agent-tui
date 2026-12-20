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

use std::collections::VecDeque;
use std::io;
use std::time::{Duration, Instant};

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
    /// The answer matches a *recent* park, not the current one — crossterm's
    /// `position()` returns the first buffered `CursorPosition`, so a reply
    /// that lost a timeout race arrives one or two probes late
    /// (2026-12-20 14:10, `20261214_b98d5b97`: `actual` lagged `expected` by
    /// exactly two samples across a Chinese-IME typing burst). Not evidence.
    StaleAnswer { reported: Position },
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

/// Classify with the last few parks at hand: an answer that replays one of
/// them is a stale reply (see [`CursorIntegrity::StaleAnswer`]), never a
/// drift. This is the difference between "the grid moved" and "the DSR
/// round-trip lost the race with the IME" — the 2026-12-20 false-positive
/// burst was eight consecutive WARNs of exactly this shape.
pub fn classify_with_history(
    expected: Position,
    reported: io::Result<Position>,
    recent_parks: &[Position],
) -> CursorIntegrity {
    match reported {
        Ok(actual) => {
            if actual == expected {
                CursorIntegrity::InSync
            } else if recent_parks.contains(&actual) {
                CursorIntegrity::StaleAnswer { reported: actual }
            } else {
                CursorIntegrity::Drifted { expected, actual }
            }
        }
        Err(_) => CursorIntegrity::NoAnswer,
    }
}

/// Probe loop state: the arming flag, the 1 Hz cadence, the input-settle
/// gate, and the recent-park history that tells a stale answer from a drift.
pub struct ScreenProbeState {
    pub enabled: bool,
    last_check: Instant,
    /// Last time the app saw user input (keys/paste/mouse). The probe only
    /// interrogates a settled screen: a DSR round-trip races the IME's
    /// marked-text drawing while a composition is open, and a composition
    /// produces **no** key events — so "no events this batch" is not settle.
    last_input: Option<Instant>,
    recent: VecDeque<Position>,
}

impl ScreenProbeState {
    /// `settle` is how long input must have stopped before the first query.
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            last_check: Instant::now(),
            // None = never typed: treat the session start as settled so a
            // long-idle window is still watched.
            last_input: None,
            recent: VecDeque::new(),
        }
    }

    /// The screen just saw user input — push the settle window out.
    pub fn note_input(&mut self) {
        self.last_input = Some(Instant::now());
    }

    /// Record where the app parked the cursor this frame.
    pub fn note_park(&mut self, pos: Position) {
        if self.recent.back() != Some(&pos) {
            self.recent.push_back(pos);
        }
        while self.recent.len() > 8 {
            self.recent.pop_front();
        }
    }

    /// Is the screen settled enough to interrogate? A DSR round-trip races
    /// the IME's marked-text drawing while a composition is open — and a
    /// composition produces **no** key events, so "no events this batch" is
    /// not settle; input must have been quiet for [`Self::SETTLE`].
    pub fn settled(&self, frame_dirty: bool, events_this_batch: usize) -> bool {
        !frame_dirty
            && events_this_batch == 0
            && self.last_input.is_none_or(|t| t.elapsed() >= Self::SETTLE)
    }

    /// May we interrogate the terminal right now? Settled, armed, and at
    /// most once a second.
    pub fn due(&self, frame_dirty: bool, events_this_batch: usize) -> bool {
        self.enabled
            && self.settled(frame_dirty, events_this_batch)
            && self.last_check.elapsed() >= Duration::from_secs(1)
    }

    /// How long input must stop before a query is safe.
    pub const SETTLE: Duration = Duration::from_secs(3);

    pub fn take_due(&mut self) -> bool {
        let due = self.last_check.elapsed() >= Duration::from_secs(1);
        if due {
            self.last_check = Instant::now();
        }
        due
    }

    pub fn recent(&self) -> Vec<Position> {
        self.recent.iter().copied().collect()
    }
}

/// Ask the terminal where the cursor is (the raw `CSI 6n` round-trip).
///
/// Blocks for at most crossterm's internal DSR timeout (2 s) on a terminal
/// that never answers; callers gate it to at most 1 Hz so a dead query cannot
/// stall the loop.
pub fn query_position() -> io::Result<Position> {
    crossterm::cursor::position().map(|(x, y)| Position { x, y })
}

/// Ask the terminal where the cursor is and compare with one expected park.
pub fn check_cursor(expected: Position) -> CursorIntegrity {
    classify(expected, query_position())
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
        CursorIntegrity::StaleAnswer { reported } => format!(
            "screen-probe: stale DSR answer replayed ({},{}) — timed-out reply, not drift",
            reported.x, reported.y
        ),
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

    #[test]
    fn an_answer_that_replays_a_recent_park_is_stale_not_drift() {
        // The 2026-12-20 false-positive burst: expected moved with the
        // caret (6 → 16 → 2 …) while actual replayed the park from two
        // probes earlier.
        let recent = [pos(2, 55), pos(6, 55), pos(16, 55)];
        let r = classify_with_history(pos(20, 55), Ok(pos(6, 55)), &recent);
        assert_eq!(
            r,
            CursorIntegrity::StaleAnswer {
                reported: pos(6, 55)
            }
        );
        assert!(!r.is_band_shift());
    }

    #[test]
    fn an_answer_that_matches_no_park_is_a_drift() {
        let recent = [pos(2, 55), pos(6, 55)];
        let r = classify_with_history(pos(6, 55), Ok(pos(6, 54)), &recent);
        assert!(r.is_band_shift(), "{r:?}");
    }

    #[test]
    fn the_settle_gate_waits_out_an_ime_burst() {
        let mut s = ScreenProbeState::new(true);
        s.note_park(pos(2, 55));
        // No input yet — a settled idle window is watchable.
        assert!(s.settled(false, 0));
        // Input just landed (a key, or a commit out of a composition).
        s.note_input();
        assert!(
            !s.settled(false, 0),
            "must not interrogate right after input"
        );
        assert!(!s.settled(true, 0), "must not interrogate a dirty frame");
        assert!(!s.settled(false, 3), "must not interrogate mid-batch");
    }
}
