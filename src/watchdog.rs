//! Side-effect wiring for the long-run watchdog (watchdog-focus §7) — the
//! `bg_wake` twin. The delivery policy (mode gating, wake-strict, merge,
//! hold) lives in `phi_agent::watchdog`; the eye's clock and cadence live in
//! `phi_kernel_tools::watchdog`. This module is the thin half that stayed
//! behind: one lazy pass maps App state to the eyes' tick and hands the
//! composed deliveries up; `run/pump.rs` executes the side effects (`⚙`
//! rows + the synthetic wake on the bg_wake seam).

use std::time::Instant;

use super::app::App;

/// The tick's watchdog deliveries: comment lines for the transcript and an
/// optional synthetic wake (notice + input), `bg_wake` shape.
#[derive(Debug, Default)]
pub(crate) struct WatchdogDeliveries {
    /// User-facing comment lines (rendered in the `⚙` row style).
    pub notes: Vec<String>,
    /// The due wake: `(transcript_notice, synthetic_input)`.
    pub wake: Option<(String, String)>,
}

impl App {
    /// Mount the watchdog dispatch (built by the product shell: judge +
    /// mode + registry).
    pub fn set_watchdog_service(&mut self, service: phi_agent::WatchdogService) {
        self.watchdog_service = Some(service);
    }

    /// One lazy watchdog pass (§4 "泵 tick 惰性查"): drive the eyes' clock,
    /// hand their events to the judge dispatch and drain the deliveries.
    /// Never blocks — judge calls run on spawned tasks — and never panics
    /// out of the pump (the dispatch contains its own).
    pub(crate) fn watchdog_pass(&mut self, now: Instant) -> WatchdogDeliveries {
        let Some(service) = self.watchdog_service.clone() else {
            return WatchdogDeliveries::default();
        };
        if let Some(registry) = self.background_registry.clone() {
            let events = registry.watchdog_tick(now);
            if !events.is_empty() {
                // The arm flip (shell -> monitor) must be visible this frame.
                let _ = self.reconcile_background_tasks();
                service.submit(events);
            }
        }
        // The wake holds mid-turn exactly like `bg_wake` (never injected
        // into a running turn) and merges its window's items.
        let turn_in_flight =
            self.running || matches!(self.status, super::app::AgentStatus::Running { .. });
        WatchdogDeliveries {
            notes: service.take_notes(),
            wake: service.take_wake(turn_in_flight),
        }
    }
}
