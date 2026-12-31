//! Runtime screen-integrity watcher: name the glyph that would displace the
//! grid **on the frame it happens**, not on the next incident.
//!
//! The diff renderer assumes every glyph fits the width budget it was laid
//! out with. When a glyph draws wider than budgeted (the East Asian
//! *Ambiguous* class — see [`phi_tui::width`] — or a font surprise), the run
//! overflows the last column, the terminal wraps/scrolls, and every later
//! diff write lands one row/column off. The static composer band is never
//! repainted, so the user sees a garbled input box until `Ctrl+L`
//! (20261210_52e9fd86's 411-column row; 20261214_e0b4ca18).
//!
//! This watcher scans the buffer the app just painted, under the **current**
//! width policy, and logs a WARN that points at the offending glyph, its
//! cell, and its row. It never repaints (the 2026-12-10 no-blind-remediation
//! ruling); the log is the witness.
//!
//! Control characters in painted cells are the same displacement by other
//! means: a `\r` written raw rewinds the tty cursor mid-row. ratatui's
//! `set_stringn` filters control chars, so a cell holding one means a write
//! bypassed that filter — worth naming on the frame it happens.

use std::sync::atomic::{AtomicU64, Ordering};

use ratatui::buffer::CellWidth;

/// One audited buffer cell: `(x, symbol, reserved columns)` — continuation
/// cells already skipped. `reserved` is the cell's buffer advance.
pub type AuditedCell<'a> = (u16, &'a str, u16);
/// [`collect_rows`]'s owned cell: `(x, symbol, reserved columns)`.
pub type OwnedCell = (u16, String, u16);

/// Where a row's budget is blown or a wrap-risk glyph sits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchHit {
    pub row: u16,
    pub col: u16,
    /// The glyph whose drawn width crosses the terminal edge.
    pub glyph: String,
    pub reason: HitKind,
    /// The whole painted row (head-capped) — the "content either side" of the
    /// verdict.
    pub row_text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitKind {
    /// Cumulative drawn width passes `cols` — the row *will* wrap a tail onto
    /// the next physical row.
    OversizeRow,
    /// A 2-budget glyph sitting on the last cell — one extra column of font
    /// disagreement wraps it.
    EdgeGlyph,
    /// A control char in a painted cell — written raw it moves the tty cursor
    /// (a `\r` rewinds the row) and the grid shifts under the diff renderer.
    ControlGlyph,
}

impl std::fmt::Display for HitKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HitKind::OversizeRow => write!(f, "oversize-row"),
            HitKind::EdgeGlyph => write!(f, "edge-glyph"),
            HitKind::ControlGlyph => write!(f, "control-glyph"),
        }
    }
}

/// Suspicious control chars in text bound for the grid: C0 except newline
/// (a line break is legitimate). A `\r` here is the CR-line-ended clipboard
/// fingerprint (incident 20261221_4a22cd52; again 20261210_52e9fd86's
/// 2026-12-23 resumed run).
pub fn ctrl_count(s: &str) -> usize {
    s.chars().filter(|c| c.is_control() && *c != '\n').count()
}

/// Pure core: audit one painted row. `cells` is `(x, symbol, reserved)` in
/// left-to-right order, continuation cells already skipped. `reserved` is the
/// cell's buffer advance (what the terminal cursor moves): the paint layer's
/// filler cell (`"→ "`, one cell owning 2 columns) must count 2 — measuring
/// its symbol with `str_width` counts the embedded pad too and inflates the
/// row by one column per ambiguous glyph (20261231_6c77118a's false
/// `oversize-row` on rows that fit).
pub fn check_row(y: u16, cols: u16, cells: &[AuditedCell<'_>]) -> Vec<WatchHit> {
    let mut hits = Vec::new();
    if cols == 0 {
        return hits;
    }
    let row_text: String = {
        let mut s: String = cells.iter().map(|(_, sym, _)| *sym).collect();
        if s.chars().count() > 120 {
            s = s.chars().take(120).collect::<String>() + "…";
        }
        s
    };
    let mut drawn = 0usize;
    for &(x, sym, reserved) in cells {
        // Control chars are not width citizens — ratatui's set_stringn drops
        // them, so a cell holding one means a write bypassed the filter.
        // Flag it before any width math.
        if sym.chars().any(char::is_control) {
            hits.push(WatchHit {
                row: y,
                col: x,
                glyph: sym.chars().take(8).collect(),
                reason: HitKind::ControlGlyph,
                row_text: row_text.clone(),
            });
            continue;
        }
        let w = reserved as usize;
        if drawn + w > cols as usize {
            hits.push(WatchHit {
                row: y,
                col: x,
                glyph: sym.chars().take(8).collect(),
                reason: HitKind::OversizeRow,
                row_text: row_text.clone(),
            });
            break;
        }
        if w >= 2 && x + 1 >= cols {
            hits.push(WatchHit {
                row: y,
                col: x,
                glyph: sym.chars().take(8).collect(),
                reason: HitKind::EdgeGlyph,
                row_text: row_text.clone(),
            });
        }
        drawn += w;
    }
    hits
}

/// Audit every painted row of one frame and log what it finds.
///
/// Rate-limited: the first few hits land in full, the rest every 200th — a
/// repeating offender is one verdict, not a log flood.
pub fn audit(rows: &[(u16, Vec<OwnedCell>)], cols: u16) -> usize {
    static SEEN: AtomicU64 = AtomicU64::new(0);
    let mut found = 0usize;
    for (y, cells) in rows {
        let borrowed: Vec<AuditedCell<'_>> =
            cells.iter().map(|(x, s, w)| (*x, s.as_str(), *w)).collect();
        for hit in check_row(*y, cols, &borrowed) {
            found += 1;
            let n = SEEN.fetch_add(1, Ordering::Relaxed);
            if n < 8 || n.is_multiple_of(200) {
                let what = match hit.reason {
                    HitKind::ControlGlyph => {
                        "screen-watch: a control char in a painted cell moves the tty cursor — \
                         the grid shifts under the diff renderer"
                    }
                    _ => {
                        "screen-watch: a glyph's drawn width crosses the terminal edge — \
                         this run wraps and shifts the grid under the diff renderer"
                    }
                };
                tracing::warn!(
                    target: "phi_agent_tui::render::screen_watch",
                    row = hit.row,
                    col = hit.col,
                    reason = %hit.reason,
                    glyph = %hit.glyph.escape_debug(),
                    row_text = %hit.row_text.escape_debug(),
                    "{}", what
                );
            }
        }
    }
    found
}

/// Extract the painted grid as `(row, [(x, symbol)])`, skipping continuation
/// cells and trailing blank padding. `cell_at` yields
/// `(x, y) -> (symbol, cell_width)` in buffer order; a wide symbol owns
/// `cell_width` columns, so the following placeholder cells (ratatui resets
/// them to `" "`) must not be counted again — otherwise every wide CJK glyph
/// inflates the row budget by one column and trips a false `oversize-row`
/// warning.
pub fn collect_rows(
    cols: u16,
    rows: u16,
    mut cell_at: impl FnMut(u16, u16) -> Option<(String, u16)>,
) -> Vec<(u16, Vec<OwnedCell>)> {
    let mut out = Vec::with_capacity(rows as usize);
    for y in 0..rows {
        let mut cells = Vec::new();
        let mut skip = 0u16;
        for x in 0..cols {
            if skip > 0 {
                skip -= 1;
                continue;
            }
            if let Some((sym, width)) = cell_at(x, y) {
                if !sym.is_empty() {
                    cells.push((x, sym, width));
                }
                skip = width.saturating_sub(1);
            }
        }
        // Trailing blank cells are ratatui's padding to the pane width, not
        // drawn glyphs. Counting them inflated every row containing an
        // East-Asian-Ambiguous glyph by its extra policy column (smoke
        // 20261221_8b5e1855: ~56k false oversize hits, rows like
        // `heading — wiring` with blank padding past the text).
        while cells.last().is_some_and(|(_, sym, _)| sym == " ") {
            cells.pop();
        }
        // A bordered row pads its interior with blank cells up to the closing
        // vertical border (`│text        │`). Those blanks are layout padding,
        // not drawn glyphs; counting them pushed a row containing an ambiguous
        // glyph one column over (smoke 20261221_19136dd3: thinking panel row).
        // Drop the blank run immediately before the closing border, keeping
        // the border cell itself.
        if cells.len() >= 2
            && cells
                .last()
                .is_some_and(|(_, sym, _)| is_vertical_border(sym))
        {
            let border_at = cells.len() - 1;
            let mut content_end = border_at;
            while content_end > 0 && cells[content_end - 1].1 == " " {
                content_end -= 1;
            }
            if content_end < border_at {
                let border = cells.remove(border_at);
                cells.truncate(content_end);
                cells.push(border);
            }
        }
        out.push((y, cells));
    }
    out
}

fn is_vertical_border(sym: &str) -> bool {
    matches!(sym, "│" | "┃" | "║" | "|" | "┆" | "┊" | "╎")
}

/// Audit the frame the app just painted. Called once per draw, right after
/// `render::draw` filled the buffer — the last witness before the bytes leave
/// for the terminal.
/// Audit the frame just painted. Forensics only needs a sample, but the walk
/// touches every painted cell (`symbol().to_string()` per cell) — a per-frame
/// cost proportional to the screen. Gate it to at most once a second so a
/// scrolled frame does not pay for the whole-buffer walk on every draw.
pub fn audit_buffer(buf: &ratatui::buffer::Buffer, area: ratatui::layout::Rect) -> usize {
    use std::sync::atomic::{AtomicU64, Ordering};
    static LAST_RUN_MS: AtomicU64 = AtomicU64::new(0);
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let last = LAST_RUN_MS.load(Ordering::Relaxed);
    if now_ms.saturating_sub(last) < 1_000 {
        return 0;
    }
    LAST_RUN_MS.store(now_ms, Ordering::Relaxed);
    let rows = collect_rows(area.width, area.height, |x, y| {
        buf.cell((x, y))
            .map(|c| (c.symbol().to_string(), c.cell_width()))
    });
    let found = audit(&rows, area.width);
    if found > 0 {
        // A hit is the frame the grid would displace — keep its bytes (the
        // dump is internally throttled; a storm is one case file).
        crate::emission::dump_on_hit("screen-watch");
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quiet_row_reports_nothing() {
        let cells = vec![(0, "h", 1), (1, "i", 1)];
        assert!(check_row(3, 10, &cells).is_empty());
    }

    #[test]
    fn a_carriage_return_cell_is_the_incident_shape() {
        // 2026-12-23 (20261210_52e9fd86's resumed run): a cell can hold a
        // control char only when a write bypasses set_stringn's filter (it
        // drops them — ratatui-core buffer.rs). Name that class before any
        // width math: a `\r` written raw rewinds the tty cursor mid-row.
        let cells = vec![(0, "云", 2), (2, "效", 2), (4, "\r", 1), (5, "脚", 2)];
        let hits = check_row(55, 80, &cells);
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].reason, HitKind::ControlGlyph);
        assert_eq!(hits[0].col, 4);
        assert_eq!(hits[0].glyph, "\r");
    }

    #[test]
    fn ctrl_count_finds_the_cr_fingerprint_but_not_newlines() {
        assert_eq!(ctrl_count("rm -f a\rtar xvf b"), 1);
        assert_eq!(ctrl_count("line\nbreak is fine"), 0);
        assert_eq!(ctrl_count("tab\there"), 1);
    }

    #[test]
    fn an_em_dash_on_the_last_cell_is_the_incident_shape() {
        // 2026-12-20: `—` parked at column 210 of a 211-wide window. Under a
        // CJK font it draws 2 → the run wraps → the composer band moves.
        let cells = vec![(0, "a", 1), (10, "—", 2)];
        let hits = check_row(55, 11, &cells);
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].reason, HitKind::EdgeGlyph);
        assert_eq!(hits[0].col, 10);
        assert_eq!(hits[0].glyph, "—");
    }

    #[test]
    fn a_row_whose_budget_passes_the_edge_is_oversize() {
        // Six em dashes budget 12 columns in an 11-wide terminal.
        let cells: Vec<(u16, &str, u16)> = (0..6).map(|i| (i, "—", 2)).collect();
        let hits = check_row(7, 11, &cells);
        assert!(
            hits.iter().any(|h| h.reason == HitKind::OversizeRow),
            "{hits:?}"
        );
    }

    #[test]
    fn wide_cjk_inside_the_budget_is_quiet() {
        let cells = vec![(0, "中", 2), (2, "文", 2), (4, "!", 1)];
        assert!(check_row(0, 11, &cells).is_empty());
    }

    #[test]
    fn buffer_ambiguous_glyph_with_trailing_blank_padding_is_quiet() {
        // Regression (smoke 20261221_8b5e1855): a short prose row with an em
        // dash was followed by blank padding to the pane edge; summing the
        // padding as drawn cells pushed the row budget one column over.
        let area = ratatui::layout::Rect::new(0, 0, 30, 1);
        let mut buf = ratatui::buffer::Buffer::empty(area);
        buf.set_string(
            0,
            0,
            "heading — wiring 中文",
            ratatui::style::Style::default(),
        );
        let rows = collect_rows(area.width, area.height, |x, y| {
            buf.cell((x, y))
                .map(|c| (c.symbol().to_string(), c.cell_width()))
        });
        assert!(
            rows[0].1.last().is_some_and(|(_, sym, _)| sym != " "),
            "trailing padding must be trimmed: {:?}",
            rows[0].1
        );
        let hits = audit(&rows, area.width);
        assert_eq!(hits, 0, "content fits the pane; padding is not a glyph");
    }

    #[test]
    fn bordered_row_padding_before_right_border_is_quiet() {
        // Regression (smoke 20261221_19136dd3): a bordered thinking-panel row
        // `│—b        │` padded its interior to the closing border; counting
        // the padding as drawn cells pushed the budget one column over.
        let area = ratatui::layout::Rect::new(0, 0, 30, 1);
        let mut buf = ratatui::buffer::Buffer::empty(area);
        buf[(0, 0)].set_symbol("│");
        buf[(1, 0)].set_symbol("—");
        buf[(2, 0)].set_symbol("b");
        buf[(29, 0)].set_symbol("│");
        let rows = collect_rows(area.width, area.height, |x, y| {
            buf.cell((x, y))
                .map(|c| (c.symbol().to_string(), c.cell_width()))
        });
        let symbols: Vec<&str> = rows[0].1.iter().map(|(_, s, _)| s.as_str()).collect();
        assert_eq!(symbols, ["│", "—", "b", "│"], "padding must be trimmed");
        let hits = audit(&rows, area.width);
        assert_eq!(hits, 0, "bordered row fits; padding is not a glyph");
    }

    #[test]
    fn buffer_wide_glyph_continuation_placeholders_are_not_counted() {
        // Regression (smoke 20261221_7c8a6b2d): ratatui resets the trailing
        // cell of every wide glyph to " "; counting it as a regular space
        // made every CJK-heavy row exceed the width budget and log a false
        // oversize-row warning.
        let area = ratatui::layout::Rect::new(0, 0, 20, 1);
        let mut buf = ratatui::buffer::Buffer::empty(area);
        buf.set_string(0, 0, "中".repeat(10), ratatui::style::Style::default());
        let rows = collect_rows(area.width, area.height, |x, y| {
            buf.cell((x, y))
                .map(|c| (c.symbol().to_string(), c.cell_width()))
        });
        assert_eq!(
            rows[0].1.len(),
            10,
            "continuation placeholders must not become cells: {:?}",
            rows[0].1
        );
        let hits = audit(&rows, area.width);
        assert_eq!(hits, 0, "wide glyphs inside budget must not log a hit");
    }

    #[test]
    fn filler_cell_symbols_must_not_inflate_the_watch_budget() {
        // Session 20261231_6c77118a hit 13:16:27 row 40 col 206 glyph 有
        // (cols=211): the row's true span is 208 columns, but `check_row`
        // measures the paint layer's filler cell symbol (`"“ "`, one cell
        // reserving 2 columns) with `str_width` = 3, so four fillers push
        // `drawn` to 210 and the next 2-wide glyph "overflows" 211 — a
        // false `oversize-row` on a row that fits.
        let mut cells: Vec<(u16, &str, u16)> = Vec::new();
        let mut x: u16 = 0;
        for _ in 0..198 {
            cells.push((x, "a", 1));
            x += 1;
        }
        for _ in 0..4 {
            cells.push((x, "“ ", 2)); // paint.rs filler form: glyph + pad, ONE cell
            x += 2; // the cell reserves 2 columns
        }
        cells.push((x, "有", 2)); // wide glyph at col 206
        assert_eq!(x, 206);
        let hits = check_row(40, 211, &cells);
        assert!(
            hits.is_empty(),
            "row fits 211 columns (true span 208) — got false hit: {hits:?}"
        );
    }
}
