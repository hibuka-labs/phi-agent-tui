//! Mouse-report fragment suppression (report-as-keys guard).
//!
//! Some terminal stacks deliver mouse reports to the application as a
//! stream of bare character key events once the report's leading ESC byte
//! gets consumed (observed 2026-12-15: the composer filled itself with
//! `[<35;x;yM` motion-report fragments while the mouse moved over the TUI —
//! the same `CSI < Cb;Cx;Cy M` residue shape the 2026-11-17 capture note in
//! `run/notices.rs` describes). crossterm's Windows event source reads raw
//! INPUT_RECORDs with no ANSI reassembly, so each fragment character
//! arrives as its own `KeyCode::Char` and lands in the composer.
//!
//! The guard drops what the terminal meant as a report, not as text: whole
//! `ESC? [ < Pb ; Px ; Py (M|m)` (SGR) and `ESC? [ Pb ; Px ; Py (M|m)`
//! (urxvt/1015) shapes inside one drained batch are dropped wherever they
//! sit in the batch, and a trailing strong SGR prefix (`[<` plus at least
//! one digit) is held across batches until it completes, breaks shape, or
//! expires after [`CARRY_TAIL`]. Ordinary typing is never held hostage:
//! keystrokes arrive one batch at a time, so a lone `[`, `[<`, or `[3` is
//! released immediately.

use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use std::time::{Duration, Instant};

/// How long a held partial fragment keeps waiting for its tail before it is
/// committed as ordinary input. Mouse motion reports arrive far faster than
/// this even when a slow PTY shim drips them byte by byte; typed text is
/// never delayed longer than this.
pub(crate) const CARRY_TAIL: Duration = Duration::from_millis(300);

/// Drops mouse-report fragments from a drained crossterm batch.
/// Always on — the shapes it removes are machine-generated reports, never
/// plausible keystrokes.
#[derive(Default)]
pub(crate) struct MouseReportGuard {
    /// Key events held back while they might still complete a report. These
    /// are the oldest events, so when they are finally committed they must
    /// dispatch before the batch they ride in front of.
    carry: Vec<Event>,
    /// When the current hold started. Kept across re-detection (each drain
    /// re-sees the same partial) so a partial can never hold itself hostage.
    carry_at: Option<Instant>,
}

impl MouseReportGuard {
    /// Strip report-shaped key events from `batch`. Events that are not bare
    /// chars (or a bare Esc) pass through untouched and never break the
    /// stream; an expired carry is committed to the front of the batch
    /// before anything else is considered.
    pub(crate) fn filter(&mut self, batch: &mut Vec<Event>, now: Instant) {
        // Stale carry: a partial the user stopped typing (or a drip that
        // stopped) must reach the composer — commit it unconditionally so it
        // can neither be re-carried nor dropped.
        let mut committed = Vec::new();
        if self
            .carry_at
            .is_some_and(|t| now.saturating_duration_since(t) > CARRY_TAIL)
        {
            committed.append(&mut self.carry);
            self.carry_at = None;
        }
        // A fresh carry (if any) leads the working stream, so a report split
        // across two drains still completes and is dropped whole.
        let prev_len = self.carry.len();
        let mut evs = std::mem::take(&mut self.carry);
        evs.append(batch);

        // The char stream: bare Press/Repeat chars plus bare Esc standing in
        // for the report's ESC byte, mapped back to their `evs` positions.
        let mut chars: Vec<char> = Vec::new();
        let mut evs_idx: Vec<usize> = Vec::new();
        for (i, event) in evs.iter().enumerate() {
            if let Some(c) = stream_char(event) {
                chars.push(c);
                evs_idx.push(i);
            }
        }

        // Whole reports: greedy left-to-right, drop exactly the matched
        // events. Even embedded between typed chars this is the right call —
        // the report shape is what typed text cannot be.
        let mut dropped = vec![false; evs.len()];
        let mut held = vec![false; evs.len()];
        let mut i = 0;
        let mut tail_start = 0;
        while i < chars.len() {
            if let Some(len) = try_report(&chars[i..]) {
                for p in &evs_idx[i..i + len] {
                    dropped[*p] = true;
                }
                i += len;
                tail_start = i;
            } else {
                i += 1;
            }
        }

        // Trailing partial: the unclaimed tail after the last report, held
        // only when it is a strong SGR prefix (`[<` plus at least one digit).
        // A bare `[`, `[<`, or urxvt-looking `[3` dispatches at once so
        // ordinary typing never waits on the guard.
        for k in tail_start..chars.len() {
            if is_partial(&chars[k..]) {
                for p in &evs_idx[k..] {
                    held[*p] = true;
                }
                // If the hold still covers events from the previous carry
                // the original clock keeps ticking; a hold built purely from
                // new events starts a fresh one.
                if evs_idx[k] >= prev_len {
                    self.carry_at = Some(now);
                }
                break;
            }
        }

        let mut survivors = committed;
        let mut carry = Vec::new();
        for (i, event) in evs.into_iter().enumerate() {
            if dropped[i] {
                continue;
            }
            if held[i] {
                carry.push(event);
            } else {
                survivors.push(event);
            }
        }
        self.carry = carry;
        *batch = survivors;
    }
}

/// A key event that joins the report stream: a bare Press/Repeat char, or a
/// bare Esc standing in for the report's ESC byte. Chords are real editing
/// keys and never join.
fn stream_char(event: &Event) -> Option<char> {
    let key = match event {
        Event::Key(k) => k,
        _ => return None,
    };
    if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
        return None;
    }
    if key
        .modifiers
        .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
    {
        return None;
    }
    match key.code {
        KeyCode::Char(c) => Some(c),
        KeyCode::Esc => Some('\x1b'),
        _ => None,
    }
}

/// Match one whole report at the head of `s`: `ESC? '[' '<'? d+ ';' d+ ';'
/// d+ ('M'|'m')`. Returns its length in chars, or `None` when the head is
/// not a report — a report is never a proper prefix of another.
fn try_report(s: &[char]) -> Option<usize> {
    let mut i = 0;
    if s.first() == Some(&'\x1b') {
        i += 1;
    }
    if s.get(i) != Some(&'[') {
        return None;
    }
    i += 1;
    if s.get(i) == Some(&'<') {
        i += 1;
    }
    i = take_digits(s, i)?;
    for _ in 0..2 {
        if s.get(i) != Some(&';') {
            return None;
        }
        i = take_digits(s, i + 1)?;
    }
    match s.get(i) {
        Some('M') | Some('m') => Some(i + 1),
        _ => None,
    }
}

fn take_digits(s: &[char], i: usize) -> Option<usize> {
    let start = i;
    let mut i = i;
    while matches!(s.get(i), Some(c) if c.is_ascii_digit()) {
        i += 1;
    }
    if i == start { None } else { Some(i) }
}

/// True when the whole of `s` is a viable report prefix worth holding: the
/// SGR root `[<` with at least one digit started. The bare `[`, the `[<`
/// without digits, and the urxvt root `[d…` are deliberately not held —
/// they are ordinary typed text far more often than report fragments.
fn is_partial(s: &[char]) -> bool {
    let mut i = 0;
    if s.first() == Some(&'\x1b') {
        i += 1;
    }
    if s.get(i) != Some(&'[') || s.get(i + 1) != Some(&'<') {
        return false;
    }
    i += 2;
    let n1 = count_digits(s, i);
    if n1 == 0 {
        return false;
    }
    i += n1;
    if i == s.len() {
        return true;
    }
    if s.get(i) != Some(&';') {
        return false;
    }
    i += 1;
    let n2 = count_digits(s, i);
    i += n2;
    if i == s.len() {
        return true;
    }
    // A second `;` closes field two, so field two must already be non-empty.
    if n2 == 0 || s.get(i) != Some(&';') {
        return false;
    }
    i += 1;
    i += count_digits(s, i);
    i == s.len()
}

fn count_digits(s: &[char], start: usize) -> usize {
    let mut i = start;
    while matches!(s.get(i), Some(c) if c.is_ascii_digit()) {
        i += 1;
    }
    i - start
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyEvent, MouseEvent, MouseEventKind};

    fn ch(c: char) -> Event {
        Event::Key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE))
    }

    fn esc() -> Event {
        Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE))
    }

    fn chars(s: &str) -> Vec<Event> {
        s.chars().map(ch).collect()
    }

    fn mouse() -> Event {
        Event::Mouse(MouseEvent {
            kind: MouseEventKind::Moved,
            column: 0,
            row: 0,
            modifiers: KeyModifiers::NONE,
        })
    }

    fn text(events: &[Event]) -> String {
        events
            .iter()
            .filter_map(|e| match e {
                Event::Key(k) => match k.code {
                    KeyCode::Char(c) => Some(c),
                    KeyCode::Esc => Some('\x1b'),
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    /// protects: the observed leak — a motion-report burst reaches the batch
    /// as bare chars and must vanish without touching the composer.
    /// fails_when: only reports at the batch edges are recognized.
    /// no_claim: which terminal stack split the reports into key events.
    #[test]
    fn a_motion_report_burst_is_stripped_from_the_batch() {
        let mut g = MouseReportGuard::default();
        let mut batch = chars("[<35;72;30M[<35;73;31M[<35;76;35M");
        g.filter(&mut batch, Instant::now());
        assert!(batch.is_empty(), "leaked: {}", text(&batch));
    }

    /// protects: the urxvt/1015 report shape (`[ Pb ; Px ; Py M`, no `<`)
    /// leaks the same way and is stripped too.
    /// fails_when: only the SGR `<` form is matched.
    /// no_claim: which form a given terminal negotiates.
    #[test]
    fn the_urxvt_report_shape_is_stripped_too() {
        let mut g = MouseReportGuard::default();
        let mut batch = chars("[35;105;44M");
        g.filter(&mut batch, Instant::now());
        assert!(batch.is_empty(), "leaked: {}", text(&batch));
    }

    /// protects: a leak path that also delivers the report's ESC byte as its
    /// own key event — the Esc must be eaten with its report, never as a key.
    /// fails_when: the Esc survives and cancels whatever the user was doing.
    /// no_claim: leak paths where the ESC is consumed by the terminal (the
    /// observed case).
    #[test]
    fn the_leading_escape_byte_is_eaten_with_the_report() {
        let mut g = MouseReportGuard::default();
        let mut batch = vec![esc()];
        batch.extend(chars("[<0;5;5m"));
        g.filter(&mut batch, Instant::now());
        assert!(batch.is_empty(), "leaked: {}", text(&batch));
    }

    /// protects: ordinary bracket typing is released at once — a lone `[`,
    /// the bare `[<`, and the urxvt-looking `[3` are not held, so typing
    /// never waits on the guard.
    /// fails_when: weak prefixes are held too and add latency to typing.
    /// no_claim: what the composer does with the released characters.
    #[test]
    fn weak_prefixes_pass_without_holding() {
        for typed in ["[", "[<", "[3", "x[", "a"] {
            let mut g = MouseReportGuard::default();
            let mut batch = chars(typed);
            g.filter(&mut batch, Instant::now());
            assert_eq!(text(&batch), typed, "held typed text: {typed}");
        }
    }

    /// protects: a report split across two drains — the strong partial is
    /// held, then completed and dropped whole on the next batch.
    /// fails_when: matching stops at drain boundaries and one fragment
    /// half leaks. no_claim: terminals that never split reports.
    #[test]
    fn a_split_report_completes_across_drains_and_disappears() {
        let mut g = MouseReportGuard::default();
        let t0 = Instant::now();
        let mut first = chars("[<35;7");
        g.filter(&mut first, t0);
        assert!(first.is_empty(), "partial leaked: {}", text(&first));
        let mut second = chars("2;30M");
        g.filter(&mut second, t0 + Duration::from_millis(50));
        assert!(
            second.is_empty(),
            "completed report leaked: {}",
            text(&second)
        );
    }

    /// protects: a held partial whose shape breaks becomes ordinary text
    /// again — the held characters ride out with the breaking one.
    /// fails_when: a broken partial is dropped (silent data loss) or keeps
    /// waiting. no_claim: the order the composer sees for late completions.
    #[test]
    fn a_held_partial_releases_as_text_when_the_shape_breaks() {
        let mut g = MouseReportGuard::default();
        let t0 = Instant::now();
        let mut first = chars("[<35;7");
        g.filter(&mut first, t0);
        assert!(first.is_empty());
        let mut second = chars("x");
        g.filter(&mut second, t0 + Duration::from_millis(50));
        assert_eq!(text(&second), "[<35;7x");
    }

    /// protects: a partial that never completes is committed as typed text
    /// once CARRY_TAIL expires — the guard holds, never confiscates.
    /// fails_when: the hold runs forever and the typed text never appears.
    /// no_claim: leak drips slower than CARRY_TAIL between fragments.
    #[test]
    fn a_held_partial_is_committed_after_the_tail_expires() {
        let mut g = MouseReportGuard::default();
        let t0 = Instant::now();
        let mut first = chars("[<35;7");
        g.filter(&mut first, t0);
        assert!(first.is_empty());
        let mut empty = Vec::new();
        g.filter(&mut empty, t0 + CARRY_TAIL + Duration::from_millis(1));
        assert_eq!(text(&empty), "[<35;7");
    }

    /// protects: the hold clock keeps ticking while the same partial is
    /// re-seen on quiet drains — re-detection never resets the timer.
    /// fails_when: each re-check restarts the clock and the hold is forever.
    /// no_claim: drain cadence.
    #[test]
    fn an_untouched_hold_expires_even_when_re_checked_every_tick() {
        let mut g = MouseReportGuard::default();
        let t0 = Instant::now();
        let mut first = chars("[<3");
        g.filter(&mut first, t0);
        assert!(first.is_empty());
        for tick in 1..4 {
            let mut empty = Vec::new();
            g.filter(&mut empty, t0 + CARRY_TAIL * tick / 4);
            assert!(empty.is_empty(), "released early at tick {tick}");
        }
        let mut empty = Vec::new();
        g.filter(&mut empty, t0 + CARRY_TAIL + Duration::from_millis(1));
        assert_eq!(text(&empty), "[<3");
    }

    /// protects: typing while the mouse jiggles — a report sandwiched
    /// between real characters is still stripped, and the real characters
    /// on both sides survive.
    /// fails_when: reports are only recognized at batch edges.
    /// no_claim: typed text that spells out a report shape character by
    /// character (each keystroke is its own batch and is never matched).
    #[test]
    fn a_report_embedded_between_typed_chars_is_stripped() {
        let mut g = MouseReportGuard::default();
        let mut batch = chars("x[<35;72;30My");
        g.filter(&mut batch, Instant::now());
        assert_eq!(text(&batch), "xy");
    }

    /// protects: non-key events neither join nor break the stream — a
    /// report split by a wheel/resize record is still dropped whole.
    /// fails_when: any interleaved event resets the matcher.
    /// no_claim: the interleaved event's own dispatch.
    #[test]
    fn a_report_split_by_a_mouse_event_is_still_stripped() {
        let mut g = MouseReportGuard::default();
        let mut batch = chars("[<35;72;3");
        batch.push(mouse());
        batch.extend(chars("0M"));
        g.filter(&mut batch, Instant::now());
        assert_eq!(batch.len(), 1, "leaked: {:?}", text(&batch));
        assert!(matches!(batch[0], Event::Mouse(_)));
    }

    /// protects: a chord is a real editing key and never joins the report
    /// stream — Ctrl/Meta chars can neither complete nor hide a fragment.
    /// fails_when: chord chars are treated as report text.
    /// no_claim: what the chord does at the composer.
    #[test]
    fn chords_never_join_the_stream() {
        let mut g = MouseReportGuard::default();
        let mut batch = vec![Event::Key(KeyEvent::new(
            KeyCode::Char('['),
            KeyModifiers::CONTROL,
        ))];
        batch.extend(chars("<35;72;30M"));
        g.filter(&mut batch, Instant::now());
        // The chord is untouched; the fragment tail without its `[` root is
        // not a report and passes as text.
        assert!(matches!(&batch[0], Event::Key(k) if k.modifiers == KeyModifiers::CONTROL));
        assert_eq!(text(&batch[1..]), "<35;72;30M");
    }
}
