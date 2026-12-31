//! Terminal-emission capture: a faithful tee on the renderer's writer.
//!
//! The composer-band garble family (spec-screen-integrity.md) is a *terminal*
//! symptom of an app that paints a clean buffer: the intended screen is clean,
//! the user sees a torn composer, and `Ctrl+L` heals it. Two causes fit that
//! shape — the diff renderer emitting a wrong cursor advance (a stray control
//! byte, a mis-parked cell), or the terminal/IME displacing the grid under an
//! emit that is otherwise faithful. Neither can be told apart from the buffer
//! alone, and the real-screen read-back (`forensics.rs`, Terminal.app via
//! osascript) is unreliable — it lost the evidence on 20261226_d7fc5a74.
//!
//! So we keep the bytes the app actually writes. [`TeeOut`] is a pass-through
//! on the draw writer — rendering is byte-identical; the copy is free — and
//! [`dump`] writes the tail of that stream beside the incident, so the emit can
//! be replayed through xterm semantics and convicted or cleared. This is the
//! app-controlled witness the read-back cannot be.
//!
//! The ledger's invariant: **every byte that reaches the terminal is in the
//! ring.** The renderer writes through [`TeeOut`], other pens through
//! [`tty_write`] or [`note_wire_bytes`], and one pen's multi-write sequence
//! holds [`lock_sequence`]. The ledger-vs-wire diff is therefore a knife — a
//! byte on the wire outside the ledger is a second pen, named by definition
//! (2026-01-01: the width-calibration scratch and 3743 DSR queries were
//! exactly that, and every verdict had to re-argue the gap first).

use std::io::{self, Write};
use std::path::Path;
use std::sync::Mutex;

use serde::Serialize;

/// Bytes kept for replay. One draw is a few KiB of cursor moves and cells; a
/// few dozen draws cover the run-up to a desync without unbounded growth.
const RING_CAP: usize = 1 << 22; // 4 MiB — must reach back past the crime window (20261231_6c77118a: 256 KiB held ~4 min; the incident sat 12 min before the heal capture)
/// Trim slack: the ring may overshoot the cap by this much before the front is
/// drained. The renderer writes per span — thousands of `write` calls per
/// scrolled frame — and the front trim is an O(cap) copy, so trimming on every
/// write made each frame's cost proportional to `writes × cap`. With slack the
/// trim runs once per SLACK bytes pushed instead.
const RING_SLACK: usize = 1 << 18; // 256 KiB — same trim-amortization ratio at 4 MiB

/// The ring is a plain tail buffer: push, then trim the front past cap + slack.
/// The trim is an O(cap) front copy, so it is amortized over `RING_SLACK` bytes
/// of pushes rather than paid per `write`.
#[derive(Default)]
struct Ring {
    buf: Vec<u8>,
}

impl Ring {
    fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
        if self.buf.len() > RING_CAP + RING_SLACK {
            let drop = self.buf.len() - RING_CAP;
            self.buf.drain(..drop);
        }
    }
}

static RING: Mutex<Ring> = Mutex::new(Ring { buf: Vec::new() });

/// The renderer's writer: byte-identical pass-through to `inner`, with a copy
/// retained for forensics. Never alters, reorders, or drops a byte — the tee
/// must be invisible to the terminal.
pub struct TeeOut<W: Write> {
    inner: W,
}

impl<W: Write> TeeOut<W> {
    pub fn new(inner: W) -> Self {
        Self { inner }
    }
}

impl<W: Write> Write for TeeOut<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        // Keep only the bytes the sink actually accepted, so the copy is what
        // reached the terminal, not what was offered.
        if n > 0
            && let Ok(mut ring) = RING.lock()
        {
            ring.push(&buf[..n]);
        }
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Snapshot of the emission tail kept so far (for a test / a caller that wants
/// the raw bytes rather than a file).
pub fn capture_recent() -> Vec<u8> {
    RING.lock().map(|r| r.buf.clone()).unwrap_or_default()
}

/// Write bytes to the terminal and keep them in the ledger — the accounted
/// write path for pens that are not the renderer (the OSC 52 clipboard
/// sequence). One `write_all`, so the terminal never sees a partial escape
/// sequence, and the copy lands in the ring exactly as offered.
pub fn tty_write(bytes: &[u8]) -> io::Result<()> {
    let mut out = io::stdout();
    out.write_all(bytes)?;
    out.flush()?;
    if let Ok(mut ring) = RING.lock() {
        ring.push(bytes);
    }
    Ok(())
}

/// Bytes that reached the terminal through a writer this module does not
/// wrap. `crossterm::cursor::position()` flushes `ESC 6 n` to `io::stdout()`
/// on its own — the same buffer as [`TeeOut`], but invisible to the tee.
/// Noting them keeps the ledger equal to the wire: the ledger-vs-wire diff is
/// the forensics' clean/convicted knife (2026-01-01: 3743 queries on the
/// wire, zero in the ledger — every verdict had to re-argue that gap first).
pub fn note_wire_bytes(bytes: &[u8]) {
    if let Ok(mut ring) = RING.lock() {
        ring.push(bytes);
    }
}

/// One pen's multi-write sequence at a time.
///
/// A frame's diff is thousands of `write` calls (cursor moves, spans,
/// erases), and a calibration run interleaves scratch writes with DSR
/// round-trips; a second pen landing mid-sequence tears the bytes apart —
/// the `47H` shape, where a CUP's tail painted as text because its head went
/// missing (20261231). The renderer, the calibration and the clipboard hold
/// this guard around each sequence; same-thread it never contends,
/// cross-thread it serializes. A poisoned lock is taken anyway: a panic
/// mid-paint must not wedge the next paint out.
static SEQUENCE: Mutex<()> = Mutex::new(());

/// Held for the duration of one write sequence (see [`SEQUENCE`]).
pub struct SequenceGuard {
    /// Held, never read: the guard IS the hold.
    _hold: std::sync::MutexGuard<'static, ()>,
}

/// Take the terminal's write sequence. Hold across every write of one
/// logical paint and release before the next.
pub fn lock_sequence() -> SequenceGuard {
    SequenceGuard {
        _hold: SEQUENCE.lock().unwrap_or_else(|e| e.into_inner()),
    }
}

/// What the app knew when the emission tail was cut — the context the replay
/// needs to be readable months later.
#[derive(Debug, Clone, Serialize)]
pub struct EmissionMeta {
    /// What asked for the dump: `band-shift`, `heal`, `painted-diverge`, …
    pub trigger: String,
    pub cols: u16,
    pub rows: u16,
    /// The composer draft at capture time, escaped for safe JSON/log travel.
    pub draft: String,
    /// The composer draft as raw bytes, hex — the garble carrier seen byte-wise.
    pub draft_hex: String,
    /// Where the app last parked the cursor vs where the terminal reported it.
    pub caret_expected: Option<(u16, u16)>,
    pub caret_actual: Option<(u16, u16)>,
    /// Bytes retained for replay.
    pub emission_bytes: usize,
}

/// Hex-encode a byte slice (lowercase, no separators) for a compact witness.
pub fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

/// Build the context and dump the emission tail for a cursor-drift verdict.
///
/// Band-shifts arrive in storms (a typing burst can log dozens), and most are
/// the IME/DSR race, not the real displacement. Dumping 64 KiB per event would
/// bury the forensics dir, so this path throttles: the first few land in full,
/// then every `DRIFT_DUMP_EVERY`th — a repeating offender is one case file,
/// not a flood. The heal path (a rare, deliberate crime-scene press) calls
/// [`dump`] directly and is never throttled.
pub fn dump_drift(
    session_dir: &Path,
    trigger: &str,
    draft: &str,
    expected: Option<(u16, u16)>,
    actual: Option<(u16, u16)>,
    cols: u16,
    rows: u16,
) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEEN: AtomicU64 = AtomicU64::new(0);
    let n = SEEN.fetch_add(1, Ordering::Relaxed);
    if !(n < DRIFT_DUMP_HEAD || n.is_multiple_of(DRIFT_DUMP_EVERY)) {
        return;
    }
    let meta = EmissionMeta {
        trigger: trigger.to_string(),
        cols,
        rows,
        draft: draft.chars().take(200).collect(),
        draft_hex: hex(draft.as_bytes()),
        caret_expected: expected,
        caret_actual: actual,
        emission_bytes: capture_recent().len(),
    };
    dump(session_dir, &meta);
}

/// Drift dumps kept in full at the head of a session, before throttling.
const DRIFT_DUMP_HEAD: u64 = 4;
/// After the head, one drift dump per this many verdicts.
const DRIFT_DUMP_EVERY: u64 = 200;

/// Session dir for guard-triggered dumps — armed once at startup so the
/// render-side guards can capture the crime scene without plumbing the path
/// through every layer (`20261231_6c77118a`: the shifter struck inside a
/// window no dump covered).
static FORENSICS_DIR: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

/// Arm the session dir for [`dump_on_hit`]. Called at startup and on session
/// switch (the run loop re-enters per session).
pub fn arm_forensics_dir(session_dir: &Path) {
    *FORENSICS_DIR.lock().unwrap_or_else(|e| e.into_inner()) = Some(session_dir.to_path_buf());
}

/// Dump the emission tail beside a guard hit (screen-watch oversize,
/// visible-slice divergence). Throttled like [`dump_drift`]: the first few
/// land in full, then one per [`DRIFT_DUMP_EVERY`] — a storm is one case
/// file, not a flood. Callers may also gate; double throttling is fine.
pub fn dump_on_hit(trigger: &str) {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEEN: AtomicU64 = AtomicU64::new(0);
    let dir = FORENSICS_DIR
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let Some(dir) = dir else {
        return;
    };
    let n = SEEN.fetch_add(1, Ordering::Relaxed);
    if !(n < DRIFT_DUMP_HEAD || n.is_multiple_of(DRIFT_DUMP_EVERY)) {
        return;
    }
    let (cols, rows) = crossterm::terminal::size().unwrap_or((0, 0));
    let meta = EmissionMeta {
        trigger: trigger.to_string(),
        cols,
        rows,
        draft: String::new(),
        draft_hex: String::new(),
        caret_expected: None,
        caret_actual: None,
        emission_bytes: capture_recent().len(),
    };
    dump(&dir, &meta);
}

/// Write the emission tail plus the context under `<session_dir>/forensics/`.
/// Two files land: a raw `.bin` for byte-exact replay, and a `.json` sidecar
/// with the context (draft hex, caret pair, trigger). A capture failure must
/// never be louder than the incident it documents — logs, never panics.
pub fn dump(session_dir: &Path, meta: &EmissionMeta) {
    let dir = session_dir.join("forensics");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        tracing::warn!(error = %e, "emission: cannot create forensics dir");
        return;
    }
    let stamp = crate::forensics::stamp_now();
    let bin_path = dir.join(format!("{stamp}-emission-{}.bin", meta.trigger));
    let json_path = dir.join(format!("{stamp}-emission-{}.json", meta.trigger));
    let bytes = capture_recent();
    if let Err(e) = std::fs::write(&bin_path, &bytes) {
        tracing::warn!(error = %e, "emission: cannot write the byte tail");
    }
    let json = serde_json::to_vec_pretty(meta).unwrap_or_default();
    if let Err(e) = std::fs::write(&json_path, json) {
        tracing::warn!(error = %e, "emission: cannot write the context");
    }
    tracing::info!(
        trigger = %meta.trigger,
        emission_bytes = meta.emission_bytes,
        bin = %bin_path.display(),
        json = %json_path.display(),
        "emission: byte tail captured for replay"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ring is a process-global capture, so the tests that read or mutate
    /// it serialize on one lock — a parallel delta check would be flaky.
    static SERIAL: Mutex<()> = Mutex::new(());
    fn serial() -> std::sync::MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A sink that records what the tee handed it, standing in for stdout.
    struct Rec(Vec<u8>);
    impl Write for Rec {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn the_tee_is_a_faithful_pass_through() {
        let _g = serial();
        let mut tee = TeeOut::new(Rec(Vec::new()));
        let n = tee.write(b"\x1b[2Jhello").unwrap();
        assert_eq!(n, 9, "must report the full accepted count");
        assert_eq!(
            tee.inner.0, b"\x1b[2Jhello",
            "bytes must reach the sink unchanged"
        );
    }

    #[test]
    fn a_partial_accept_keeps_only_what_landed() {
        // A sink that accepts half: the copy must be the accepted half, so the
        // replay shows what the terminal got, not what was offered.
        struct Half;
        impl Write for Half {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                Ok(buf.len() / 2)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let _g = serial();
        let before = capture_recent().len();
        let mut tee = TeeOut::new(Half);
        let accepted = tee.write(b"abcdef").unwrap();
        assert_eq!(accepted, 3, "the sink accepted half");
        let after = capture_recent();
        let added = after.len() - before;
        assert_eq!(added, 3, "only the accepted half is retained: {added}");
    }

    #[test]
    fn hex_encodes_bytes_compactly() {
        assert_eq!(hex(&[0x00, 0x1b, 0xff]), "001bff");
        assert_eq!(hex(b"AB"), "4142");
    }

    #[test]
    fn the_dump_writes_a_byte_tail_and_a_context_sidecar() {
        let _g = serial();
        let dir = std::env::temp_dir().join(format!("phi-emission-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let meta = EmissionMeta {
            trigger: "band-shift".to_string(),
            cols: 211,
            rows: 58,
            draft: "你现在".to_string(),
            draft_hex: hex("你现在".as_bytes()),
            caret_expected: Some((2, 55)),
            caret_actual: Some((2, 54)),
            emission_bytes: capture_recent().len(),
        };
        dump(&dir, &meta);
        let forensics = dir.join("forensics");
        let bins: Vec<_> = std::fs::read_dir(&forensics)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "bin"))
            .collect();
        assert_eq!(bins.len(), 1, "one byte tail: {bins:?}");
        let jsons: Vec<_> = std::fs::read_dir(&forensics)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        assert_eq!(jsons.len(), 1, "one context sidecar: {jsons:?}");
        let sidecar = std::fs::read_to_string(&jsons[0]).unwrap();
        assert!(sidecar.contains("band-shift"), "{sidecar}");
        assert!(sidecar.contains("draft_hex"), "{sidecar}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The ledger's invariant: every pen's bytes are in the ring — the
    /// renderer's tee, an owned pen ([`tty_write`]), and a foreign pen
    /// ([`note_wire_bytes`]). The ledger-vs-wire knife is only a knife while
    /// this holds (2026-01-01: the calibration scratch and 3743 DSR queries
    /// on the wire, zero in the ledger).
    #[test]
    fn every_pen_lands_in_the_ledger() {
        use std::io::Write as _;
        let marker = b"ledger-parity-marker";
        // The renderer's pen: through the tee, byte-identical pass-through.
        let mut tee = TeeOut::new(Vec::new());
        tee.write_all(marker).unwrap();
        // An owned pen (the clipboard shape).
        tty_write(marker).unwrap();
        // A foreign pen (the DSR-query shape).
        note_wire_bytes(marker);
        let ledger = capture_recent();
        let hits = ledger
            .windows(marker.len())
            .filter(|w| *w == marker)
            .count();
        assert_eq!(hits, 3, "each pen recorded exactly once");
    }

    /// One pen's sequence at a time: a second holder waits until the first
    /// releases. Cross-thread this is the tear-proofing; same-thread it
    /// never contends.
    #[test]
    fn a_sequence_guard_excludes_the_next_holder() {
        let guard = lock_sequence();
        let started = std::time::Instant::now();
        let handle = std::thread::spawn(move || {
            let _g = lock_sequence();
            std::time::Instant::now()
        });
        std::thread::sleep(std::time::Duration::from_millis(50));
        drop(guard);
        let acquired_at = handle.join().unwrap();
        assert!(
            acquired_at.duration_since(started) >= std::time::Duration::from_millis(40),
            "the second holder took the guard while the first held it"
        );
    }
}
