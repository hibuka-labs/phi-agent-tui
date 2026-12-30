//! Side-effect wiring for the background-task auto-wake.
//!
//! The delivery policy — hold gates / quiet window / batch composition /
//! reported-once — is framework code now: it lives in `phi_agent::bg_wake`
//! (the bg sibling of the child fan-in router, same seam) and is unit-tested
//! there, headless consumer included. This module is the thin half that
//! stayed behind: it maps App state to the router's gates and hands the
//! composed wake up; `run/pump.rs` executes the side effects (`push_system` /
//! `Cmd::Run`). The issue #29/#30/#35 lessons live with the policy.

use std::time::Instant;

use phi_agent::BgWakeGates;

use super::app::App;

impl App {
    /// Consume the background-task wake, if one is due.
    ///
    /// Reconciles the panel map first (display freshness) and delegates the
    /// delivery decision to [`phi_agent::BgWakeRouter::take_wake`], which
    /// re-observes the registry itself — the decision always runs on fresh
    /// state (issue #29). Returns `Some((transcript_notice, synthetic_input))`
    /// when a wake is due; the caller executes the side effects. `now` is the
    /// decision clock, so tests pin the quiet window without sleeping.
    pub(crate) fn take_bg_wake(&mut self, now: Instant) -> Option<(String, String)> {
        let registry = self.background_registry.clone();
        let _ = self.reconcile_background_tasks();
        let snapshots = registry.map(|r| r.snapshot_all()).unwrap_or_default();
        // Hold while a root turn is queued or running — including synthetic
        // turns (the status machine counts, issue #29). Sub-agent runs no
        // longer hold (smoke 20261230_3556ac12). The router owns the rest.
        let gates = BgWakeGates {
            turn_in_flight: self.running
                || matches!(self.status, super::app::AgentStatus::Running { .. }),
        };
        self.bg_wake
            .take_wake(now, &snapshots, gates)
            .map(|w| (w.notice, w.input))
    }

    /// Consume the one-line notes for agent-attributed stops (the agent's own
    /// kill command stopped these). Unlike [`Self::take_bg_wake`] this has no
    /// gates and no turn: the note is a transcript row and nothing else.
    pub(crate) fn take_bg_stop_notes(&mut self) -> Vec<String> {
        let registry = self.background_registry.clone();
        let _ = self.reconcile_background_tasks();
        let snapshots = registry.map(|r| r.snapshot_all()).unwrap_or_default();
        self.bg_wake.take_stop_notes(&snapshots)
    }
}

/// Test-only seam: build a panel entry directly (the registry path needs a
/// live `BackgroundTaskRegistry` + tokio runtime). `timeout_ms == 0` builds a
/// daemon entry; anything else is a bounded job. `finished_at` is left `None`
/// (undated → treated as past the quiet window, i.e. immediately due); tests
/// that exercise window behavior stamp it explicitly.
#[cfg(test)]
pub(crate) fn mock_bg_entry(
    id: &str,
    command: &str,
    status: phi_kernel_tools::background_shell::BackgroundTaskStatus,
    timeout_ms: u64,
) -> super::app::BackgroundTaskEntry {
    super::app::BackgroundTaskEntry {
        id: id.to_string(),
        command: command.to_string(),
        timeout_ms,
        status,
        started_at: std::time::Instant::now(),
        finished_at: None,
        output_tail: String::new(),
        consumed: false,
        watchdog: Default::default(),
    }
}

/// Test-only: mirror a panel entry into the wake router's tracked state (the
/// delivery bookkeeping — report debt, captured tail — lives in the router,
/// `phi_agent::bg_wake`).
#[cfg(test)]
pub(crate) fn track_bg(app: &mut App, entry: &super::app::BackgroundTaskEntry) {
    let snap = phi_kernel_tools::background_shell::BackgroundTaskSnapshot {
        id: entry.id.clone(),
        command: entry.command.clone(),
        working_dir: None,
        timeout_ms: entry.timeout_ms,
        status: entry.status.clone(),
        started_at: entry.started_at,
        finished_at: entry.finished_at,
        stdout: entry.output_tail.clone(),
        stderr: String::new(),
        exit_code: None,
        consumed: entry.consumed,
        pty: false,
        waiting_input: None,
        stopped_by_agent: false,
        stopped_by: None,
        output_spill: None,
        watchdog: Default::default(),
    };
    app.bg_wake.observe(std::slice::from_ref(&snap));
}

/// Test-only: mirror an agent-attributed stop (the registry verdict) into
/// the router's tracked state.
#[cfg(test)]
pub(crate) fn track_bg_stopped(app: &mut App, id: &str, command: &str, kill: &str) {
    let mut snap = phi_kernel_tools::background_shell::BackgroundTaskSnapshot {
        id: id.to_string(),
        command: command.to_string(),
        working_dir: None,
        timeout_ms: 0,
        status: phi_kernel_tools::background_shell::BackgroundTaskStatus::Done,
        started_at: std::time::Instant::now(),
        finished_at: Some(std::time::Instant::now()),
        stdout: String::new(),
        stderr: String::new(),
        exit_code: None,
        consumed: false,
        pty: false,
        waiting_input: None,
        stopped_by_agent: true,
        stopped_by: Some(kill.to_string()),
        output_spill: None,
        watchdog: Default::default(),
    };
    let _ = &mut snap;
    app.bg_wake.observe(std::slice::from_ref(&snap));
}

/// Test-only: settle the wake debt — drives the real report path (the router
/// marks an outcome reported only by reporting it, and that invariant is the
/// one under test). The composed wake is discarded.
#[cfg(test)]
pub(crate) fn settle_wake(app: &mut App) {
    let _ = app.take_bg_wake(Instant::now() + phi_agent::bg_wake::BG_WAKE_QUIET);
}

#[cfg(test)]
#[path = "bg_wake_tests.rs"]
mod bg_wake_tests;
