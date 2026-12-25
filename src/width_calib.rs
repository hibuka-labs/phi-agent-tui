//! Boot-time width calibration: measure what the terminal ACTUALLY draws for
//! the glyph classes that have displaced the grid, and compare against the
//! width policy (`phi_tui::width`).
//!
//! The instrument gap this closes (spec-screen-integrity.md): `screen-watch`
//! audits the intended buffer under the *policy* width, and the policy is an
//! empirical guess about the font. When the font disagrees with the policy a
//! row physically wraps while every app-side audit stays silent — the exact
//! blind spot of the composer-band family. A DSR cursor round-trip after a
//! known run of glyphs reads the *physical* advance back from the terminal,
//! so the disagreement is named at boot instead of after the next garble.
//!
//! Always on, no switch (2026-12-25: the product owner forgets switches).
//! Cost: one scratch-row run + one DSR per suspect glyph, once per boot.

use std::io;

use phi_tui::width::str_width;
use ratatui::layout::Position;

/// One glyph's measured-vs-policy verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlyphVerdict {
    pub glyph: String,
    pub copies: usize,
    /// Columns the terminal actually advanced for `copies` glyphs.
    pub measured: usize,
    /// Columns the policy budgets for the same run.
    pub budgeted: usize,
}

impl GlyphVerdict {
    /// The font and the policy agree — this glyph cannot wrap a row by
    /// width disagreement.
    pub fn agrees(&self) -> bool {
        self.measured == self.budgeted
    }
}

/// The suspect classes: glyphs that have displaced the grid in the incident
/// family (em-dash edge rows, the picker's `▸`, emoji table cells, ambiguous
/// arrows and rules), plus a CJK and an ASCII sample as controls.
pub const SUSPECTS: &[&str] = &["—", "→", "▸", "▌", "…", "─", "│", "✅", "汉", "±", "."];

/// Measure one glyph: rewind to the row origin, write `copies` of the glyph,
/// read where the terminal actually parked the cursor.
pub fn measure(
    glyph: &str,
    copies: usize,
    write: &mut dyn FnMut(&str),
    query: &mut dyn FnMut() -> io::Result<Position>,
) -> io::Result<GlyphVerdict> {
    write("\r");
    for _ in 0..copies {
        write(glyph);
    }
    let p = query()?;
    Ok(GlyphVerdict {
        glyph: glyph.to_string(),
        copies,
        measured: p.x as usize,
        budgeted: str_width(glyph) * copies,
    })
}

/// The whole suspect list through [`measure`]. A terminal that cannot answer
/// the cursor query stops the run — one unknown width is enough to distrust
/// every number after it.
pub fn run(
    write: &mut dyn FnMut(&str),
    query: &mut dyn FnMut() -> io::Result<Position>,
) -> Vec<GlyphVerdict> {
    let mut out = Vec::new();
    for g in SUSPECTS {
        match measure(g, 10, write, query) {
            Ok(v) => out.push(v),
            Err(_) => break,
        }
    }
    out
}

/// Log the verdicts the plain way: one line per disagreement (WARN — it is a
/// row-wrap precondition), one summary line for the agreement count (INFO).
pub fn log(verdicts: &[GlyphVerdict]) {
    let mut agreed = 0usize;
    for v in verdicts {
        if v.agrees() {
            agreed += 1;
        } else {
            tracing::warn!(
                glyph = %v.glyph.escape_debug(),
                copies = v.copies,
                measured = v.measured,
                budgeted = v.budgeted,
                "width-calibration: the font disagrees with the width policy — \
                 a row can physically wrap under the diff renderer"
            );
        }
    }
    tracing::info!(
        measured = verdicts.len(),
        agreed,
        "width-calibration: boot measurement done"
    );
}

use std::sync::atomic::{AtomicBool, Ordering};

static BOOTED: AtomicBool = AtomicBool::new(false);

/// Park at the scratch row's origin first, then measure. The park is part of
/// the contract: the run must never land on the caller's current row (the
/// composer!). `rows` is the terminal height — the last row is the scratch.
pub fn run_at(
    rows: u16,
    write: &mut dyn FnMut(&str),
    query: &mut dyn FnMut() -> io::Result<Position>,
) -> Vec<GlyphVerdict> {
    write(&format!("\x1b[{};1H", rows.max(1)));
    run(write, query)
}

/// Boot-time entry: measure once per process and log the verdicts. The
/// caller owns the terminal, so it supplies the scratch-row write and the
/// DSR query. Returns `true` when this call did the measurement — the caller
/// should repaint, because the scratch run dirtied the bottom row.
pub fn boot_once(
    rows: u16,
    write: &mut dyn FnMut(&str),
    query: &mut dyn FnMut() -> io::Result<Position>,
) -> bool {
    if BOOTED.swap(true, Ordering::SeqCst) {
        return false;
    }
    let verdicts = run_at(rows, write, query);
    log(&verdicts);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two callbacks a measurement runs on.
    type FakeIo = (
        Box<dyn FnMut(&str)>,
        Box<dyn FnMut() -> io::Result<Position>>,
    );

    /// A fake font: `narrow` glyphs draw 1 column, everything else 2.
    fn fake_font(narrow: char) -> FakeIo {
        let x = std::rc::Rc::new(std::cell::Cell::new(0u16));
        let xw = std::rc::Rc::clone(&x);
        let write = move |s: &str| {
            for c in s.chars() {
                if c != '\r' {
                    xw.set(xw.get() + if c == narrow { 1 } else { 2 });
                } else {
                    xw.set(0);
                }
            }
        };
        let query = move || Ok(Position { x: x.get(), y: 0 });
        (Box::new(write), Box::new(query))
    }

    #[test]
    fn a_font_that_draws_narrow_disagrees_with_the_policy() {
        // The em-dash drawn NARROW while the policy budgets the disagreeing
        // class at two — the width disagreement that wraps rows.
        let (mut w, mut q) = fake_font('—');
        let v = measure("—", 10, &mut w, &mut q).unwrap();
        assert_eq!(v.measured, 10);
        assert_eq!(v.budgeted, str_width("—") * 10, "policy comes from phi-tui");
        assert!(v.budgeted > v.measured, "policy must budget wider here");
        assert!(!v.agrees(), "narrow em-dash must be flagged: {v:?}");
    }

    #[test]
    fn an_agreeing_font_stays_silent() {
        let (mut w, mut q) = fake_font('\u{0}'); // nothing draws narrow
        let v = measure("—", 10, &mut w, &mut q).unwrap();
        assert!(v.agrees(), "measured must equal budgeted: {v:?}");
    }

    #[test]
    fn the_measure_rewinds_to_the_row_origin_first() {
        let mut written = String::new();
        let mut w = |s: &str| written.push_str(s);
        let mut q = || Ok(Position { x: 2, y: 0 });
        let v = measure("x", 2, &mut w, &mut q).unwrap();
        assert!(written.starts_with('\r'), "must rewind first: {written:?}");
        assert_eq!(v.measured, 2);
    }

    #[test]
    fn one_dead_answer_stops_the_run_before_the_numbers_can_lie() {
        let mut w = |_: &str| {};
        let calls = std::cell::Cell::new(0usize);
        let mut q = || {
            calls.set(calls.get() + 1);
            if calls.get() == 3 {
                Err(io::Error::other("one dead answer"))
            } else {
                Ok(Position { x: 20, y: 0 })
            }
        };
        let vs = run(&mut w, &mut q);
        assert_eq!(
            vs.len(),
            2,
            "one dead answer stops the run — verdicts after it cannot be trusted: {vs:?}"
        );
    }

    #[test]
    fn the_run_measures_every_suspect_when_the_terminal_answers() {
        let (mut w, mut q) = fake_font('\u{0}');
        let vs = run(&mut w, &mut q);
        assert_eq!(vs.len(), SUSPECTS.len(), "every suspect gets a verdict");
    }

    #[test]
    fn the_run_parks_on_the_scratch_row_before_writing_anything() {
        let mut written = String::new();
        let mut w = |s: &str| written.push_str(s);
        let mut q = || Ok(Position { x: 0, y: 0 });
        let _ = run_at(58, &mut w, &mut q);
        assert!(
            written.starts_with("\x1b[58;1H"),
            "must park on the last row first, never scribble the composer: {written:?}"
        );
    }

    #[test]
    fn a_tiny_terminal_clamps_the_scratch_row() {
        let mut written = String::new();
        let mut w = |s: &str| written.push_str(s);
        let mut q = || Ok(Position { x: 0, y: 0 });
        let _ = run_at(0, &mut w, &mut q);
        assert!(
            written.starts_with("\x1b[1;1H"),
            "row 0 clamps to 1: {written:?}"
        );
    }
}
