//! Screen-integrity forensics: capture the *real* terminal screen next to
//! the app's intended one, at the moment the user reaches for the repair.
//!
//! The incident family (spec-screen-integrity.md): the composer band loses a
//! row or a rule, `Ctrl+L` heals it, and the damage *persists until the heal*.
//! That persistence is the opportunity — the heal press is the user pointing
//! at the crime scene, so the heal path captures the real screen (Terminal
//! contents by tty) and the intended screen (ratatui's snapshot) as a pair
//! before the repaint wipes the evidence. The pair's divergence is the case.
//!
//! Out-of-band readback goes through `osascript` (Terminal.app answers no
//! cell-checksum protocol). The process is spawned with piped stdio — the
//! family contract is that no child paints the tty (see the stderr-paint
//! incident notes) — and is abandoned, never killed, so an automation
//! permission prompt can still be answered and the capture lands late rather
//! than never.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
// `Instant` only serves the macOS-only Terminal-bridge paths below; on the
// other platforms those functions compile out and the import would be dead
// (clippy's unused-imports is a CI gate on Linux).
#[cfg(target_os = "macos")]
use std::time::Instant;

use serde::Serialize;

/// What the app knew at capture time — the context the pair needs to be
/// readable months later.
#[derive(Debug, Clone, Serialize)]
pub struct CaptureMeta {
    /// The tty device the app is drawing on (`/dev/ttys006`).
    pub tty: String,
    /// What triggered the capture: `heal` (Ctrl+L), `recipe` (the known
    /// trigger recipe went active), …
    pub trigger: String,
    pub cols: u16,
    pub rows: u16,
    /// The composer draft at capture time — the garble's prime suspect
    /// carrier (CR fingerprints, long runs).
    pub draft: String,
    /// Whether the real screen arrived before the repaint (fast path) or
    /// after it (the capture outlived the heal wait).
    pub captured_before_repaint: bool,
}

/// Where a capture landed on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturePaths {
    pub intended: PathBuf,
    pub real: Option<PathBuf>,
    pub meta: PathBuf,
}

/// The AppleScript that reads a terminal's contents. It must match the tab by
/// its **tty device** — matching by window index drifts as windows open and
/// close (2026-12-14 forensics recipe), so the device name is the only safe
/// key.
pub fn capture_script(tty: &str) -> String {
    format!(
        "tell application \"Terminal\"\n\
         \x20   set out to \"\"\n\
         \x20   repeat with w in windows\n\
         \x20       repeat with t in tabs of w\n\
         \x20           if (tty of t as text) is \"{tty}\" then\n\
         \x20               set out to out & (contents of t as text)\n\
         \x20           end if\n\
         \x20       end repeat\n\
         \x20   end repeat\n\
         \x20   return out\n\
         end tell"
    )
}

/// First row where the intended and real screens disagree (0-based), if any.
/// One number that says whether the pair is a clean witness or two identical
/// screens.
pub fn first_divergence(intended: &str, real: &str) -> Option<usize> {
    let mut ri = real.lines();
    for (i, want) in intended.lines().enumerate() {
        match ri.next() {
            Some(got) if got == want => continue,
            _ => return Some(i),
        }
    }
    if ri.next().is_some() {
        return Some(intended.lines().count());
    }
    None
}

/// Write the intended/real pair plus the meta record under
/// `<session_dir>/forensics/`. The real side is optional: a failed or
/// unsupported capture must never cost us the intended screen.
pub fn write_pair(
    session_dir: &Path,
    stamp: &str,
    intended: &str,
    real: Option<&str>,
    meta: &CaptureMeta,
) -> io::Result<CapturePaths> {
    let dir = session_dir.join("forensics");
    std::fs::create_dir_all(&dir)?;
    let intended_path = dir.join(format!("{stamp}-{}-intended.txt", meta.trigger));
    std::fs::write(&intended_path, intended)?;
    let real_path = real.map(|r| {
        let p = dir.join(format!("{stamp}-{}-real.txt", meta.trigger));
        let _ = std::fs::write(&p, r);
        p
    });
    let meta_path = dir.join(format!("{stamp}-{}-meta.json", meta.trigger));
    std::fs::write(
        &meta_path,
        serde_json::to_vec_pretty(meta).unwrap_or_default(),
    )?;
    Ok(CapturePaths {
        intended: intended_path,
        real: real_path,
        meta: meta_path,
    })
}

/// Run the real-screen capture and write the pair. `capture` is injectable so
/// the pairing logic is testable without Terminal.app.
pub fn capture_with<F>(
    session_dir: &Path,
    stamp: &str,
    intended: &str,
    meta: &CaptureMeta,
    capture: F,
) -> Option<CapturePaths>
where
    F: FnOnce(&str) -> io::Result<String>,
{
    let real = capture(&meta.tty).ok();
    if real.is_none() {
        tracing::warn!(
            trigger = %meta.trigger,
            tty = %meta.tty,
            "forensics: real-screen capture failed; keeping the intended screen only"
        );
    }
    let paths = match write_pair(session_dir, stamp, intended, real.as_deref(), meta) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(error = %e, "forensics: cannot write the capture pair");
            return None;
        }
    };
    tracing::info!(
        trigger = %meta.trigger,
        tty = %meta.tty,
        first_divergence = ?real.as_deref().and_then(|r| first_divergence(intended, r)),
        intended = %paths.intended.display(),
        real = ?paths.real.as_ref().map(|p| p.display().to_string()),
        "forensics: screen pair captured"
    );
    Some(paths)
}

/// How long the heal path waits for the real screen before repainting. The
/// repaint must not outrun a capture that is about to land, but the escape
/// hatch stays an escape hatch — after this the repaint happens regardless.
pub const HEAL_WAIT: Duration = Duration::from_millis(600);

/// Ctrl+L path: capture the real screen (bounded wait), then let the caller
/// repaint. Returns when the pair is written or the wait budget is spent.
#[cfg(target_os = "macos")]
pub fn heal_capture(session_dir: &Path, intended: &str, meta: &CaptureMeta) {
    let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let session_dir = session_dir.to_path_buf();
    let intended = intended.to_string();
    let meta = meta.clone();
    let done_flag = std::sync::Arc::clone(&done);
    std::thread::spawn(move || {
        let started = Instant::now();
        let real = capture_real_screen(&meta.tty, Duration::from_secs(30));
        let mut meta = meta;
        meta.captured_before_repaint = started.elapsed() < HEAL_WAIT && real.is_ok();
        let _ = capture_with(&session_dir, &stamp_now(), &intended, &meta, |_| real);
        done_flag.store(true, std::sync::atomic::Ordering::SeqCst);
    });
    let deadline = Instant::now() + HEAL_WAIT;
    while Instant::now() < deadline && !done.load(std::sync::atomic::Ordering::SeqCst) {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Non-macOS: no Terminal contents channel — still keep the intended screen.
#[cfg(not(target_os = "macos"))]
pub fn heal_capture(session_dir: &Path, intended: &str, meta: &CaptureMeta) {
    let _ = capture_with(session_dir, &stamp_now(), intended, meta, |_| {
        Err(io::Error::other("real-screen capture is macOS-only"))
    });
}

/// Read the real screen through Terminal.app's AppleScript bridge. Piped
/// stdio always (a child that paints the tty is a family-contract breach);
/// abandoned after `deadline`, never killed, so an automation prompt that the
/// user answers later still lands its capture.
#[cfg(target_os = "macos")]
pub fn capture_real_screen(tty: &str, deadline: Duration) -> io::Result<String> {
    let mut child = Command::new("osascript")
        .arg("-e")
        .arg(capture_script(tty))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let started = Instant::now();
    loop {
        match child.try_wait()? {
            Some(status) if status.success() => {
                use std::io::Read;
                let mut out = String::new();
                if let Some(mut so) = child.stdout.take() {
                    so.read_to_string(&mut out)?;
                }
                return Ok(out);
            }
            Some(status) => {
                return Err(io::Error::other(format!("osascript exited with {status}")));
            }
            None => {
                if started.elapsed() >= deadline {
                    return Err(io::Error::other(
                        "osascript capture timed out (automation prompt?)",
                    ));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

/// The tty device this process draws on. `readlink /dev/fd/0` first (no
/// spawn); the `tty` command as the fallback.
pub fn tty_name() -> Option<String> {
    if let Ok(p) = std::fs::read_link("/dev/fd/0") {
        let s = p.to_string_lossy().into_owned();
        if s.starts_with("/dev/") {
            return Some(s);
        }
    }
    let out = Command::new("tty").stdin(Stdio::inherit()).output().ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!s.is_empty()).then_some(s)
}

/// A stamp safe for filenames, from the wall clock.
pub fn stamp_now() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| {
            let secs = d.as_secs();
            let (y, mo, da, h, mi, s) = civil_from_unix(secs);
            format!("{y:04}{mo:02}{da:02}T{h:02}{mi:02}{s:02}")
        })
        .unwrap_or_else(|_| "unknown".to_string())
}

/// Unix seconds → (year, month, day, hour, min, sec) in UTC. No date crate in
/// this crate's dependency set; the civil-from-days algorithm is short and
/// exact.
fn civil_from_unix(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (
        y,
        m as u32,
        d as u32,
        (rem / 3600) as u32,
        ((rem % 3600) / 60) as u32,
        (rem % 60) as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(tty: &str) -> CaptureMeta {
        CaptureMeta {
            tty: tty.to_string(),
            trigger: "heal".to_string(),
            cols: 211,
            rows: 58,
            draft: "已经开始了".to_string(),
            captured_before_repaint: true,
        }
    }

    #[test]
    fn the_capture_script_matches_the_tty_not_the_window() {
        let s = capture_script("/dev/ttys006");
        assert!(s.contains("\"/dev/ttys006\""), "must name the tty: {s}");
        assert!(s.contains("tty of t"), "must match the tab by tty: {s}");
        assert!(
            !s.contains("window 1"),
            "window-index matching drifts and must not appear: {s}"
        );
    }

    #[test]
    fn the_first_divergence_names_the_row_where_the_pair_sparts() {
        assert_eq!(
            first_divergence("a\nb\nc", "a\nb\nc"),
            None,
            "identical screens are not a witness"
        );
        assert_eq!(first_divergence("a\nb\nc", "a\nX\nc"), Some(1));
        assert_eq!(
            first_divergence("a\nb", "a\nb\nc"),
            Some(2),
            "extra real rows are a divergence too"
        );
    }

    #[test]
    fn a_failed_real_capture_still_keeps_the_intended_screen() {
        let dir = std::env::temp_dir().join(format!("phi-forensics-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = capture_with(
            &dir,
            "20261225T142602",
            "INTENDED",
            &meta("/dev/ttys006"),
            |_| Err(io::Error::other("no automation permission")),
        )
        .expect("the intended side must survive a failed capture");
        assert!(paths.real.is_none(), "no real side on failure");
        let got = std::fs::read_to_string(&paths.intended).unwrap();
        assert_eq!(got, "INTENDED");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_successful_capture_writes_both_sides_and_the_meta() {
        let dir = std::env::temp_dir().join(format!("phi-forensics-pair-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let paths = capture_with(
            &dir,
            "20261225T142602",
            "want\nrows",
            &meta("/dev/ttys006"),
            |_| Ok("want\nROWS".to_string()),
        )
        .expect("pair");
        let real = std::fs::read_to_string(paths.real.as_ref().unwrap()).unwrap();
        assert_eq!(real, "want\nROWS");
        let meta_json = std::fs::read_to_string(&paths.meta).unwrap();
        assert!(meta_json.contains("/dev/ttys006"), "{meta_json}");
        assert!(meta_json.contains("\"trigger\": \"heal\""), "{meta_json}");
        // Files land in the session's forensics dir.
        assert!(paths.intended.starts_with(dir.join("forensics")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_stamp_is_filename_safe() {
        let s = stamp_now();
        assert_eq!(s.len(), 15, "YYYYMMDDTHHMMSS, got {s:?}");
        assert!(s.chars().all(|c| c.is_ascii_digit() || c == 'T'), "{s}");
    }

    #[test]
    fn unix_times_civilize_correctly() {
        // 2026-12-25 14:26:02 UTC+8 = 06:26:02 UTC.
        let (y, mo, d, h, mi, s) = civil_from_unix(1_798_179_962);
        assert_eq!((y, mo, d, h, mi, s), (2026, 12, 25, 6, 26, 2));
    }
}
