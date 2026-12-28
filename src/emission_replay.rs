//! Emission replay: reconstruct the grid the renderer's emit bytes draw, and
//! convict or clear the app.
//!
//! The composer-band garble is a *terminal* symptom of an app that paints a
//! clean buffer. Two causes fit: the diff renderer emitting a grid-shifter (an
//! over-wide run that autowraps, a raw `\r` that rewinds), or the terminal/IME
//! displacing the grid under a faithful emit. The reconstructed grid settles
//! it: replay [`crate::emission`]'s byte tail through VT semantics and compare
//! to the intended screen. Divergence = the app mis-emitted; a faithful match
//! means the terminal moved the grid on its own.
//!
//! Only the sequences ratatui/crossterm actually emit are handled — absolute
//! cursor placement (`CSI r;c H`), style (`CSI .. m`, ignored), erase, plain
//! text with wide/combining cells, and the deferred-wrap rule. Column advance
//! is **strict `unicode-width`**, the same measure `buffer_to_text` uses to
//! render the intended screen, so the two sides place glyphs identically.

/// One reconstructed cell: the glyph and whether the emit ever wrote it. The
/// written mask is what lets a diff stream be compared against the intended
/// screen — cells the emit never touched are not evidence. `cont` marks the
/// trailing half of a wide glyph's span (never compared on its own).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Cell {
    ch: char,
    written: bool,
    cont: bool,
}

/// A reconstructed terminal grid, replayed from emit bytes.
pub struct Replay {
    cols: usize,
    rows: usize,
    cells: Vec<Cell>,
    cx: usize,
    cy: usize,
    /// A glyph that landed flush on the last column leaves the cursor past the
    /// edge; the next printable wraps first (xterm deferred wrap). Without
    /// this the replay zigzags where the terminal did not.
    wrap_pending: bool,
}

impl Replay {
    pub fn new(cols: usize, rows: usize) -> Self {
        let blank = Cell {
            ch: ' ',
            written: false,
            cont: false,
        };
        Self {
            cols,
            rows,
            cells: vec![blank; cols.saturating_mul(rows)],
            cx: 0,
            cy: 0,
            wrap_pending: false,
        }
    }

    fn at(&self, x: usize, y: usize) -> usize {
        y * self.cols + x
    }

    /// The reconstructed text of one row, rendered the way `buffer_to_text`
    /// renders the intended screen: a wide glyph prints once and advances past
    /// its continuation, trailing blanks trimmed.
    pub fn row_text(&self, y: usize) -> String {
        if y >= self.rows {
            return String::new();
        }
        let mut s = String::new();
        let mut x = 0;
        while x < self.cols {
            let ch = self.cells[self.at(x, y)].ch;
            s.push(ch);
            x += advance(ch);
        }
        s.trim_end().to_string()
    }

    /// First `(col, row)` where a glyph the emit *wrote* differs from the
    /// intended screen.
    ///
    /// Only written glyphs are evidence: a diff stream is sparse, so cells it
    /// never touched are blank here but real in the intended — counting those
    /// would flag every replay. Continuations ride along with their home glyph.
    /// A faithful emit that rewrites the intended reports no divergence; a
    /// mis-emit (a wrong glyph, a misplaced run, a wide glyph that autowrapped
    /// and shifted the tail) convicts at the first cell it landed wrong.
    pub fn first_written_divergence(&self, intended: &[&str]) -> Option<(usize, usize)> {
        for y in 0..self.rows {
            let want = intended.get(y).copied().unwrap_or("");
            for x in 0..self.cols {
                let cell = self.cells[self.at(x, y)];
                if !cell.written || cell.cont {
                    continue;
                }
                // Past the row's content the intended cell is a blank — the
                // dump trims trailing padding while the emit legitimately
                // paints (or pads with) blanks there. A written blank is then
                // agreement; only a written glyph past the row convicts.
                let want_ch = match char_covering(want, x) {
                    '\0' => ' ',
                    ch => ch,
                };
                if cell.ch != want_ch {
                    return Some((x, y));
                }
            }
        }
        None
    }

    /// Every written-cell divergence, not just the first: a forensics sweep
    /// needs to see whether the hits cluster on one innocent race (the
    /// spinner glyph) or scatter across real content. `(col, row, got, want)`.
    pub fn written_divergences(&self, intended: &[&str]) -> Vec<(usize, usize, char, char)> {
        let mut hits = Vec::new();
        for y in 0..self.rows {
            let want = intended.get(y).copied().unwrap_or("");
            for x in 0..self.cols {
                let cell = self.cells[self.at(x, y)];
                if !cell.written || cell.cont {
                    continue;
                }
                let want_ch = match char_covering(want, x) {
                    '\0' => ' ',
                    ch => ch,
                };
                if cell.ch != want_ch {
                    hits.push((x, y, cell.ch, want_ch));
                }
            }
        }
        hits
    }

    /// Feed emit bytes through VT semantics.
    pub fn feed(&mut self, bytes: &[u8]) {
        let mut i = 0;
        while i < bytes.len() {
            match bytes[i] {
                0x1b => i = self.feed_escape(bytes, i),
                b'\r' => {
                    self.cx = 0;
                    self.wrap_pending = false;
                    i += 1;
                }
                b'\n' => {
                    self.newline();
                    i += 1;
                }
                0x08 => {
                    self.cx = self.cx.saturating_sub(1);
                    self.wrap_pending = false;
                    i += 1;
                }
                _ => i = self.feed_printable(bytes, i),
            }
        }
    }

    fn newline(&mut self) {
        self.cx = 0;
        self.wrap_pending = false;
        if self.cy + 1 < self.rows {
            self.cy += 1;
        }
    }

    /// Print one UTF-8 char at the cursor, honoring wide advance + deferred
    /// wrap. Returns the next byte index.
    fn feed_printable(&mut self, bytes: &[u8], i: usize) -> usize {
        let (ch, len) = match decode_char(bytes, i) {
            Some(v) => v,
            None => return i + 1,
        };
        let w = advance(ch);
        if self.wrap_pending || self.cx + w > self.cols {
            self.newline();
        }
        if self.rows == 0 || self.cols == 0 {
            return i + len;
        }
        let y = self.cy.min(self.rows - 1);
        let home = self.at(self.cx, y);
        self.cells[home] = Cell {
            ch,
            written: true,
            cont: false,
        };
        for k in 1..w {
            if self.cx + k < self.cols {
                let ci = self.at(self.cx + k, y);
                self.cells[ci] = Cell {
                    ch: ' ',
                    written: true,
                    cont: true,
                };
            }
        }
        self.cx += w;
        if self.cx >= self.cols {
            self.cx = self.cols;
            self.wrap_pending = true;
        }
        i + len
    }

    /// Parse a CSI/OSC escape starting at `bytes[i] == ESC`. Returns the index
    /// after the sequence. Unknown sequences are consumed (SGR and friends do
    /// not move the grid).
    fn feed_escape(&mut self, bytes: &[u8], i: usize) -> usize {
        if i + 1 >= bytes.len() {
            return i + 1;
        }
        match bytes[i + 1] {
            b'[' => self.feed_csi(bytes, i + 2),
            b']' => {
                let mut j = i + 2;
                while j < bytes.len() {
                    if bytes[j] == 0x07 {
                        return j + 1;
                    }
                    if bytes[j] == 0x1b && j + 1 < bytes.len() && bytes[j + 1] == b'\\' {
                        return j + 2;
                    }
                    j += 1;
                }
                bytes.len()
            }
            _ => i + 2,
        }
    }

    fn feed_csi(&mut self, bytes: &[u8], mut i: usize) -> usize {
        let start = i;
        // CSI grammar: parameter bytes (0x30..=0x3F — digits, `;`, and the
        // private prefixes `<=>?`) then intermediate bytes (0x20..=0x2F), then
        // the final byte. Consuming only digits/`;` would stop at `?` and leave
        // `25h` from `CSI ?25h` to print as text — a phantom glyph that
        // convicts a faithful emit.
        while i < bytes.len() && (0x30..=0x3F).contains(&bytes[i]) {
            i += 1;
        }
        while i < bytes.len() && (0x20..=0x2F).contains(&bytes[i]) {
            i += 1;
        }
        if i >= bytes.len() {
            return i;
        }
        let final_byte = bytes[i];
        let params = std::str::from_utf8(&bytes[start..i]).unwrap_or("");
        i += 1;
        let args: Vec<usize> = params
            .split(';')
            .map(|p| p.parse::<usize>().unwrap_or(0))
            .collect();
        match final_byte {
            b'H' | b'f' => {
                let row = args.first().copied().unwrap_or(1).max(1);
                let col = args.get(1).copied().unwrap_or(1).max(1);
                self.cy = (row - 1).min(self.rows.saturating_sub(1));
                self.cx = (col - 1).min(self.cols);
                self.wrap_pending = false;
            }
            b'A' => {
                self.cy = self
                    .cy
                    .saturating_sub(args.first().copied().unwrap_or(1).max(1))
            }
            b'B' => {
                self.cy = (self.cy + args.first().copied().unwrap_or(1).max(1))
                    .min(self.rows.saturating_sub(1))
            }
            b'C' => self.cx = (self.cx + args.first().copied().unwrap_or(1).max(1)).min(self.cols),
            b'D' => {
                self.cx = self
                    .cx
                    .saturating_sub(args.first().copied().unwrap_or(1).max(1))
            }
            b'J' => self.erase_display(args.first().copied().unwrap_or(0)),
            b'K' => self.erase_line(args.first().copied().unwrap_or(0)),
            _ => {}
        }
        i
    }

    fn erase_display(&mut self, mode: usize) {
        let blank = Cell {
            ch: ' ',
            written: false,
            cont: false,
        };
        match mode {
            2 | 3 => {
                self.cells.fill(blank);
            }
            0 => {
                for y in self.cy..self.rows {
                    let start = if y == self.cy { self.cx } else { 0 };
                    for x in start..self.cols {
                        let k = self.at(x, y);
                        self.cells[k] = blank;
                    }
                }
            }
            _ => {}
        }
    }

    fn erase_line(&mut self, mode: usize) {
        // A degenerate geometry (rows/cols 0) has no cells to index — return
        // rather than panic; a forensics replay must survive any `.bin`.
        if self.rows == 0 || self.cols == 0 {
            return;
        }
        let y = self.cy.min(self.rows.saturating_sub(1));
        let (start, end) = match mode {
            1 => (0, self.cx.saturating_add(1).min(self.cols)),
            2 => (0, self.cols),
            _ => (self.cx, self.cols),
        };
        let blank = Cell {
            ch: ' ',
            written: false,
            cont: false,
        };
        for x in start..end {
            let k = self.at(x, y);
            self.cells[k] = blank;
        }
    }
}

/// Columns a char advances the cursor — `buffer_to_text`'s measure (strict
/// `unicode-width`, zero-width clamped to 1) so the replay and the intended
/// screen place glyphs on the same columns.
fn advance(ch: char) -> usize {
    use unicode_width::UnicodeWidthStr;
    ch.to_string().width().max(1)
}

/// The intended glyph covering column `x` in a `buffer_to_text` row: walk the
/// chars by their column advance; the one whose span covers `x` is the answer.
/// Returns the NUL for columns past the row's content.
fn char_covering(row: &str, x: usize) -> char {
    use unicode_width::UnicodeWidthStr;
    let mut col = 0;
    for ch in row.chars() {
        let w = ch.to_string().width().max(1);
        if x < col + w {
            return ch;
        }
        col += w;
    }
    '\0'
}

/// Decode one UTF-8 char at `bytes[i]`. Returns (char, byte-len).
fn decode_char(bytes: &[u8], i: usize) -> Option<(char, usize)> {
    let b = bytes[i];
    let len = if b < 0x80 {
        1
    } else if b >> 5 == 0b110 {
        2
    } else if b >> 4 == 0b1110 {
        3
    } else if b >> 3 == 0b11110 {
        4
    } else {
        1
    };
    let end = (i + len).min(bytes.len());
    std::str::from_utf8(&bytes[i..end])
        .ok()
        .and_then(|s| s.chars().next())
        .map(|c| (c, len))
}

/// The verdict the replay exists to deliver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The emit reproduces the intended screen where it wrote — the app drew
    /// faithfully, so the terminal/IME displaced the grid on its own (the
    /// composer-band garble is not the renderer's doing).
    Faithful,
    /// The emit landed a glyph off the intended — the renderer mis-emitted
    /// (wrong glyph, misplaced run, or an over-wide run that autowrapped and
    /// shifted the tail). `(col, row)` is the first offending cell.
    MisEmitted { col: usize, row: usize },
}

/// Replay the emit tail against the intended screen and deliver the verdict.
///
/// `bytes` is the captured emission tail (`emission`'s `.bin`); `intended` is
/// the app's screen (`forensics`'s `*-intended.txt`) split into rows. `cols` /
/// `rows` are the terminal geometry at capture.
pub fn verdict(bytes: &[u8], intended: &[&str], cols: usize, rows: usize) -> Verdict {
    let mut r = Replay::new(cols, rows);
    r.feed(bytes);
    match r.first_written_divergence(intended) {
        None => Verdict::Faithful,
        Some((col, row)) => Verdict::MisEmitted { col, row },
    }
}

/// One-shot verdict from a captured incident: the emission tail (`emission`'s
/// `.bin`) beside the intended screen (`forensics`'s `*-intended.txt`). This is
/// the whole reason the two land together — read both, get the verdict.
pub fn verdict_from_files(
    bin: &std::path::Path,
    intended_txt: &std::path::Path,
    cols: usize,
    rows: usize,
) -> std::io::Result<Verdict> {
    let bytes = std::fs::read(bin)?;
    let text = std::fs::read_to_string(intended_txt)?;
    let intended: Vec<&str> = text.lines().collect();
    Ok(verdict(&bytes, &intended, cols, rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn replay(cols: usize, rows: usize, bytes: &[u8]) -> Replay {
        let mut r = Replay::new(cols, rows);
        r.feed(bytes);
        r
    }

    #[test]
    fn printable_text_lands_on_the_home_row() {
        let r = replay(10, 3, b"hi");
        assert_eq!(r.row_text(0), "hi");
    }

    #[test]
    fn cup_places_the_cursor_and_printable_follows() {
        // CSI 2;3 H -> row 2 (1-based), col 3 (1-based) = grid (row 1, col 2).
        let r = replay(10, 3, b"\x1b[2;3Hhi");
        assert_eq!(r.row_text(1), "  hi");
        assert_eq!(r.row_text(0), "");
    }

    #[test]
    fn private_mode_sequences_leave_no_phantom_text() {
        // CSI ?25h / ?25l (show/hide cursor) draw nothing. A parser that stops
        // at the `?` private prefix prints `25h` into the grid — a phantom
        // glyph that convicts a faithful emit (2026-12-28 composer incident).
        let r = replay(10, 2, b"\x1b[?25hhi\x1b[?25l");
        assert_eq!(r.row_text(0), "hi");
        assert_eq!(r.row_text(1), "");
    }

    #[test]
    fn private_mode_prefix_does_not_break_the_next_cup() {
        // The composer paint loop's shape: show-cursor, then place the caret.
        // The caret must land where the CUP says, not where a half-eaten
        // sequence left the cursor.
        let r = replay(10, 3, b"\x1b[?25h\x1b[3;2H>");
        assert_eq!(r.row_text(2), " >");
    }

    #[test]
    fn a_faithful_emit_that_rewrites_the_intended_reports_no_divergence() {
        let r = replay(10, 1, b"hi");
        let intended = ["hi"];
        assert_eq!(r.first_written_divergence(&intended), None);
    }

    #[test]
    fn a_wrong_glyph_diverges_at_its_cell() {
        let r = replay(10, 1, b"hX"); // the emit wrote X where intended has i
        let intended = ["hi"];
        assert_eq!(r.first_written_divergence(&intended), Some((1, 0)));
    }

    #[test]
    fn unwritten_cells_are_not_evidence() {
        // The diff stream only wrote "hi"; the intended carries more prose to
        // the right. Those untouched columns are a diff artifact, not a
        // mis-emit.
        let r = replay(12, 1, b"hi");
        let intended = ["hi and more"];
        assert_eq!(r.first_written_divergence(&intended), None);
    }

    #[test]
    fn a_written_blank_past_the_rows_text_is_not_divergence() {
        // The intended dump trims trailing padding while the emit pads rows
        // with blanks — a blank past the row's end is agreement (2026-12-28:
        // the phantom at content-end col convicted every faithful capture).
        let r = replay(12, 1, b"hi    ");
        let intended = ["hi"];
        assert_eq!(r.first_written_divergence(&intended), None);
    }

    #[test]
    fn a_glyph_past_the_rows_text_still_diverges() {
        // The real thing the blank case must not swallow: text landing past
        // the intended row's end (an over-wide run's tail) is still evidence.
        let r = replay(12, 1, b"hiX");
        let intended = ["hi"];
        assert_eq!(r.first_written_divergence(&intended), Some((2, 0)));
    }

    #[test]
    fn a_misplaced_run_diverges_where_it_landed() {
        // The emit wrote "hi" one column right of where the intended has it.
        let r = replay(6, 1, b"\x1b[1;2Hhi"); // h at col 1
        let intended = ["hi"];
        assert_eq!(r.first_written_divergence(&intended), Some((1, 0)));
    }

    #[test]
    fn a_wide_glyph_on_the_last_column_defers_the_wrap() {
        // 3 cols: "ab" fills 0-1; a 2-wide glyph at col 2 needs cols 2-3 and
        // autowraps to the next row — reproducing the exact shift that moves
        // the composer band.
        let r = replay(3, 2, b"ab\xe6\xb1\x89"); // ab + 汉
        assert_eq!(r.row_text(0), "ab");
        assert_eq!(r.row_text(1), "汉");
    }

    #[test]
    fn a_wide_glyph_that_fits_does_not_wrap() {
        let r = replay(4, 2, b"ab\xe6\xb1\x89"); // ab + 汉 fits in 4 cols
        assert_eq!(r.row_text(0), "ab汉");
        assert_eq!(r.row_text(1), "");
    }

    #[test]
    fn the_verdict_clears_a_faithful_emit() {
        // The emit redraws exactly what the app meant to show -> the app is
        // innocent; the terminal/IME moved the grid.
        assert_eq!(verdict(b"hello", &["hello"], 8, 1), Verdict::Faithful);
    }

    #[test]
    fn the_verdict_convicts_a_mis_emitted_run() {
        // The emit shifted the tail one column right -> the app mis-emitted.
        assert_eq!(
            verdict(b"\x1b[1;2Hhello", &["hello"], 8, 1),
            Verdict::MisEmitted { col: 1, row: 0 }
        );
    }

    #[test]
    fn an_erase_on_a_degenerate_grid_does_not_panic() {
        // A `.bin` carrying an erase sequence, replayed at rows=0, must not
        // index off the empty buffer (a forensics tool survives any input).
        let r = replay(0, 0, b"\x1b[2K\x1b[2J");
        assert_eq!(r.row_text(0), "");
        let r2 = replay(5, 0, b"\x1b[1;1H\x1b[2K");
        assert_eq!(r2.row_text(0), "");
    }

    #[test]
    fn the_verdict_reads_a_captured_incident_from_disk() {
        let dir = std::env::temp_dir().join(format!("phi-replay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("incident.bin");
        let intended = dir.join("incident-intended.txt");
        std::fs::write(&bin, b"\x1b[1;2Hhello").unwrap();
        std::fs::write(&intended, "hello\n").unwrap();
        assert_eq!(
            verdict_from_files(&bin, &intended, 8, 1).unwrap(),
            Verdict::MisEmitted { col: 1, row: 0 }
        );
        // A faithful emit clears.
        std::fs::write(&bin, b"hello").unwrap();
        assert_eq!(
            verdict_from_files(&bin, &intended, 8, 1).unwrap(),
            Verdict::Faithful
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
