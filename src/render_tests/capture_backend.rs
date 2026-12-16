//! Replay the real byte stream a frame emits through a terminal-grid model.
//!
//! `snapshot_text` reads ratatui's *intended* buffer. A terminal instead sees
//! the byte stream and applies its own grid rules (autowrap at the last
//! column, line feed, scrolling). When those two disagree, the app thinks the
//! screen is fine while the user's screen is shifted — the "composer band
//! vanished, Ctrl+L fixes it" incident family (20261210_52e9fd86: a composer
//! row observed at 411 columns = 211 input row + 200 rule chars wrapped into
//! one physical line).
//!
//! This module drives the real `draw` through a capturing backend, then runs
//! the captured bytes through a small grid model, so a test can assert what an
//! external observer would actually see.

use std::io;

use ratatui::{
    backend::{Backend, ClearType, WindowSize},
    buffer::Cell,
    layout::{Position, Size},
};

/// An in-memory backend that records every byte `draw` queues, while keeping
/// ratatui's own buffer bookkeeping honest (autoresize needs a size).
pub struct CaptureBackend {
    buf: Vec<u8>,
    size: Size,
}

impl CaptureBackend {
    pub fn new(size: Size) -> Self {
        Self {
            buf: Vec::new(),
            size,
        }
    }

    /// Take the recorded bytes (the exact stream the real backend would send).
    pub fn take_bytes(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.buf)
    }
}

impl Backend for CaptureBackend {
    type Error = io::Error;

    fn draw<'a, I>(&mut self, content: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        // Mirror the real crossterm backend: move when the run is broken,
        // then escape the symbols. Styles are irrelevant to grid geometry, so
        // only the cursor moves and the glyph bytes are kept.
        let mut last: Option<Position> = None;
        for (x, y, cell) in content {
            if !matches!(last, Some(p) if x == p.x + 1 && y == p.y) {
                self.buf
                    .extend_from_slice(format!("\x1b[{};{}H", y + 1, x + 1).as_bytes());
            }
            last = Some(Position { x, y });
            self.buf.extend_from_slice(cell.symbol().as_bytes());
        }
        Ok(())
    }

    fn hide_cursor(&mut self) -> io::Result<()> {
        self.buf.extend_from_slice(b"\x1b[?25l");
        Ok(())
    }

    fn show_cursor(&mut self) -> io::Result<()> {
        self.buf.extend_from_slice(b"\x1b[?25h");
        Ok(())
    }

    fn get_cursor_position(&mut self) -> io::Result<Position> {
        // ratatui reads this only to restore the cursor around `clear`; a
        // device-status query is no-op'd by the model, so report the origin.
        Ok(Position { x: 0, y: 0 })
    }

    fn set_cursor_position<P: Into<Position>>(&mut self, position: P) -> io::Result<()> {
        let Position { x, y } = position.into();
        self.buf
            .extend_from_slice(format!("\x1b[{};{}H", y + 1, x + 1).as_bytes());
        Ok(())
    }

    fn clear(&mut self) -> io::Result<()> {
        self.buf.extend_from_slice(b"\x1b[2J");
        Ok(())
    }

    fn clear_region(&mut self, clear_type: ClearType) -> io::Result<()> {
        match clear_type {
            ClearType::All => self.buf.extend_from_slice(b"\x1b[2J"),
            ClearType::AfterCursor => self.buf.extend_from_slice(b"\x1b[0J"),
            _ => {}
        }
        Ok(())
    }

    fn size(&self) -> io::Result<Size> {
        Ok(self.size)
    }

    fn window_size(&mut self) -> io::Result<WindowSize> {
        Ok(WindowSize {
            columns_rows: self.size,
            pixels: Size {
                width: 0,
                height: 0,
            },
        })
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// One physical screen row as the terminal would show it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenRow {
    pub text: String,
}

impl ScreenRow {
    /// Number of columns the row occupies, CJK counted as two.
    pub fn columns(&self) -> usize {
        self.text
            .chars()
            .map(|c| unicode_width::UnicodeWidthChar::width(c).unwrap_or(0))
            .sum()
    }
}

/// The emulated screen: physical rows, top to bottom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmulatedScreen {
    pub rows: Vec<ScreenRow>,
    pub cols: usize,
}

impl EmulatedScreen {
    /// Count rows whose column width exceeds the terminal width — the exact
    /// signature of an autowrap shift (20261210_52e9fd86: a 411-column row in
    /// a 211-column terminal).
    pub fn oversize_rows(&self) -> Vec<usize> {
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.columns() > self.cols)
            .map(|(i, _)| i)
            .collect()
    }

    /// Rows that are a horizontal rule (all box-drawing `─`/`-`, wide).
    pub fn rule_rows(&self) -> Vec<usize> {
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                let t = r.text.trim();
                t.len() >= 50 && t.chars().all(|c| c == '─' || c == '-')
            })
            .map(|(i, _)| i)
            .collect()
    }
}

/// Feed a byte stream through a minimal terminal model (CUP, LF, CR, SGR pass,
/// ED/EL, autowrap) and return the resulting grid.
///
/// The model intentionally does the ONE thing that matters for this bug:
/// **autowrap** — writing past the last column moves to the next row. It does
/// not model scroll regions, alternate buffers, or scrollback; the TUI draws
/// within the visible area, and a shift inside it is what we are hunting.
pub fn emulate(bytes: &[u8], cols: usize, rows: usize) -> EmulatedScreen {
    let mut screen = EmulatedScreen {
        rows: vec![
            ScreenRow {
                text: " ".repeat(cols)
            };
            rows
        ],
        cols,
    };
    apply_bytes(&mut screen, bytes);
    screen
}

/// Apply one frame's byte stream ON TOP of an existing screen — the faithful
/// model of a live session, where each frame is ratatui's *diff* against the
/// screen the previous frame left behind. A one-time shift (an autowrap, a
/// scroll) persists across frames because the diff only resends changed cells.
pub fn apply_bytes(screen: &mut EmulatedScreen, bytes: &[u8]) {
    let cols = screen.cols;
    let rows = screen.rows.len();
    let mut grid: Vec<Vec<String>> = screen
        .rows
        .iter()
        .map(|r| {
            let mut cells: Vec<String> = r.text.chars().map(|c| c.to_string()).collect();
            cells.resize(cols, " ".to_string());
            cells.truncate(cols);
            cells
        })
        .collect();
    let (mut cx, mut cy) = (0usize, 0usize);
    let mut i = 0usize;

    fn scroll(grid: &mut Vec<Vec<String>>, cols: usize) {
        grid.remove(0);
        grid.push(vec![" ".to_string(); cols]);
    }

    while i < bytes.len() {
        let b = bytes[i];
        if b == 0x1b {
            // ESC [ ... final  — or ESC ] ... BEL (OSC) — skip OSC politely.
            if i + 1 < bytes.len() && bytes[i + 1] == b'[' {
                let mut j = i + 2;
                let mut params = String::new();
                while j < bytes.len() && !(0x40..=0x7e).contains(&bytes[j]) {
                    params.push(bytes[j] as char);
                    j += 1;
                }
                let cmd = if j < bytes.len() { bytes[j] } else { b' ' };
                i = j + 1;
                let ps: Vec<usize> = params.split(';').map(|p| p.parse().unwrap_or(0)).collect();
                match cmd {
                    b'H' | b'f' => {
                        let r = ps.first().copied().unwrap_or(1).max(1) - 1;
                        let c = ps.get(1).copied().unwrap_or(1).max(1) - 1;
                        cy = r.min(rows - 1);
                        cx = c.min(cols - 1);
                    }
                    b'J' => {
                        if ps.first().copied().unwrap_or(0) == 2 {
                            grid = vec![vec![" ".to_string(); cols]; rows];
                            cx = 0;
                            cy = 0;
                        }
                    }
                    b'K' => {
                        if cy < rows {
                            for cell in grid[cy].iter_mut().skip(cx) {
                                *cell = " ".to_string();
                            }
                        }
                    }
                    b'A' => cy = cy.saturating_sub(ps.first().copied().unwrap_or(1).max(1)),
                    b'B' => {
                        cy = (cy + ps.first().copied().unwrap_or(1).max(1)).min(rows - 1);
                    }
                    b'C' => {
                        cx = (cx + ps.first().copied().unwrap_or(1).max(1)).min(cols - 1);
                    }
                    b'D' => cx = cx.saturating_sub(ps.first().copied().unwrap_or(1).max(1)),
                    _ => {}
                }
            } else if i + 1 < bytes.len() && bytes[i + 1] == b']' {
                // OSC … BEL or ST — skip the whole sequence.
                i += 2;
                while i < bytes.len() && bytes[i] != 0x07 {
                    i += 1;
                }
                i += 1;
            } else {
                i += 2;
            }
        } else if b == 0x0d {
            cx = 0;
            i += 1;
        } else if b == 0x0a {
            cy += 1;
            if cy >= rows {
                scroll(&mut grid, cols);
                cy = rows - 1;
            }
            i += 1;
        } else if b == 0x07 {
            i += 1;
        } else {
            let len = if b >= 0xf0 {
                4
            } else if b >= 0xe0 {
                3
            } else if b >= 0xc0 {
                2
            } else {
                1
            };
            if i + len > bytes.len() {
                break;
            }
            let s = std::str::from_utf8(&bytes[i..i + len])
                .ok()
                .and_then(|s| s.chars().next())
                .unwrap_or('?');
            i += len;
            if cx >= cols {
                cx = 0;
                cy += 1;
                if cy >= rows {
                    scroll(&mut grid, cols);
                    cy = rows - 1;
                }
            }
            if cy < rows && cx < cols {
                // A wide glyph occupies its cell plus a spacer continuation.
                grid[cy][cx] = s.to_string();
                let w = unicode_width::UnicodeWidthChar::width(s).unwrap_or(1);
                if w >= 2 && cx + 1 < cols {
                    grid[cy][cx + 1] = String::new();
                }
                cx += w.max(1);
            }
        }
    }

    screen.rows = grid
        .into_iter()
        .map(|r| ScreenRow { text: r.concat() })
        .collect();
}
