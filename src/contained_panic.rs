//! Contained-panic bookkeeping: a panic the loop survives must not restore
//! the terminal.
//!
//! Two containment shapes (T12): the draw loop wraps every frame in
//! `catch_unwind`, and product hooks run under [`crate::shell::hook_guard`].
//! A panic in either is reported and the TUI keeps running. The process-wide
//! panic hook cannot see that distinction on its own — it fires on every
//! `panic!` — so scopes that contain their panics announce it here (a
//! thread-local flag, set on the panicking thread before the panic fires).
//!
//! Failure shape this exists for (session 20261202_e83f6cd8): a render-path
//! panic panicked every frame; the hook restored the terminal on each one
//! (raw mode off, alternate screen left), the 1 Hz term guard fought the
//! restore every second, and the screen was destroyed for as long as the
//! storm ran — 758 caught panics, each one a full terminal teardown.

use std::cell::Cell;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

thread_local! {
    static CONTAINED: Cell<bool> = const { Cell::new(false) };
}

/// RAII: this scope contains its panics (a `catch_unwind` about to run).
/// Nests; the panic hook reads the flag on the panicking thread before any
/// `Drop` runs during unwinding.
pub(crate) struct ContainedGuard {
    prev: bool,
}

impl ContainedGuard {
    pub(crate) fn enter() -> Self {
        let prev = CONTAINED.with(|c| c.get());
        CONTAINED.with(|c| c.set(true));
        Self { prev }
    }
}

impl Drop for ContainedGuard {
    fn drop(&mut self) {
        CONTAINED.with(|c| c.set(self.prev));
    }
}

/// Is the panicking thread inside a containing scope right now?
pub(crate) fn is_contained() -> bool {
    CONTAINED.with(|c| c.get())
}

/// A future whose every poll is a containing scope: a panic inside a
/// supervised task (spawned under [`crate::run`] supervision) unwinds only
/// that task, so the hook must leave the terminal alone there too. The guard
/// is re-entered per poll — a task may migrate between worker threads across
/// awaits, and the flag is thread-local.
pub(crate) struct Contained<F>(F);

impl<F> Contained<F> {
    pub(crate) fn new(f: F) -> Self {
        Self(f)
    }
}

impl<F: Future> Future for Contained<F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let _guard = ContainedGuard::enter();
        // SAFETY: structural pin projection — `self.0` is pinned whenever
        // `Self` is (the wrapper never moves it).
        unsafe { self.map_unchecked_mut(|s| &mut s.0) }.poll(cx)
    }
}

/// The hook's restore policy. Pure so the rule is pin-able in unit tests.
///
/// - `panic = "abort"`: every panic kills the process and no unwind ever
///   reaches [`crate::run::notices`]' guard — the hook's restore is the only
///   one that runs, so it always restores.
/// - `panic = "unwind"`: a contained panic leaves the process and the TUI
///   alive; restoring there yanks the drawing screen out from under the loop.
///   Report through the log instead and keep the terminal armed.
pub(crate) fn should_restore(contained: bool) -> bool {
    #[cfg(panic = "abort")]
    {
        let _ = contained;
        true
    }
    #[cfg(panic = "unwind")]
    {
        !contained
    }
}

/// Report a contained panic where it belongs: the log, never the screen.
/// The old behavior printed to stderr mid-frame (raw mode, alternate screen)
/// and smeared panic dumps across the TUI once per frame — and left no
/// payload in `session.log` at all, which is why the storm's cause took a
/// forensics session to find. Backtrace only when `RUST_BACKTRACE` asks.
pub(crate) fn report_contained(info: &std::panic::PanicHookInfo<'_>) {
    let payload = info.payload();
    let msg = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("non-string panic payload");
    let at = info
        .location()
        .map(|l| format!("{}:{}", l.file(), l.line()))
        .unwrap_or_else(|| "?".to_string());
    let backtrace = std::backtrace::Backtrace::capture();
    tracing::error!(
        panic = msg,
        at = %at,
        %backtrace,
        "contained panic; the loop survives, terminal left armed"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// protects: the restore policy — a contained panic keeps the terminal
    /// armed; an uncontained one restores. fails_when: the hook restores on
    /// every panic (the storm amplifier) or never restores (a real abort
    /// strands the user in raw mode). negative-probe partner: flipping
    /// `should_restore` to a constant fails both halves.
    #[test]
    fn contained_panics_keep_the_terminal_armed() {
        assert!(
            !should_restore(true),
            "a contained panic must NOT restore the terminal"
        );
        assert!(
            should_restore(false),
            "an uncontained panic restores (abort/stray thread)"
        );
    }

    #[test]
    fn the_guard_nests_and_clears() {
        assert!(!is_contained());
        {
            let _outer = ContainedGuard::enter();
            assert!(is_contained());
            {
                let _inner = ContainedGuard::enter();
                assert!(is_contained());
            }
            assert!(is_contained(), "the outer scope still contains");
        }
        assert!(!is_contained(), "the flag clears with the scope");
    }
}
