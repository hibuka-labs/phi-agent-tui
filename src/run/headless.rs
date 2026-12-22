//! The non-interactive turn runner: one `run_turn` call, the same bookkeeping
//! the TUI's turn runner does, and no terminal.
//!
//! A headless consumer (a benchmark driver, CI, a scripted agent) hands in an
//! already-built `PhiAgent`, a session and its [`SessionContext`]. This module
//! runs the single user turn, maps the engine's [`RunOutcome`] onto the
//! product-facing `finish_reason` vocabulary, and performs the three writes
//! the TUI's turn runner performs after every turn — `turn_NNN.jsonl`
//! (`save_turn_log`), `messages.jsonl` (`persist_window_messages`) and
//! `session_metrics.json` (phi-telemetry).
//!
//! No TUI code runs here: no terminal, no event pump, no `session_boot` side
//! effects. The tool face, approval gate and context rotation all come from
//! the agent the caller built.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use phi_agent::{PhiAgent, RunOutcome, RuntimeEvent, SessionContext, SessionId};

use super::bookkeeping::persist_turn;

/// The headless `finish_reason` vocabulary — the contract benchmark drivers
/// already consume (`idle` is the only success value).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadlessFinish {
    /// The run ended on its own: a final assistant message with no tool calls.
    Idle,
    /// The engine's per-run turn cap (`execution_max_turns`) stopped the run.
    MaxTurns,
    /// The caller's wall-clock deadline fired; the run was cancelled.
    Timeout,
    /// The engine reported a failure (provider error, tool failure, …).
    Error,
    /// A guard stopped the run gracefully — neither completed nor failed.
    Stopped,
}

impl HeadlessFinish {
    /// The wire spelling (matches the TUI-independent `driver.py` contract).
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::MaxTurns => "max_turns",
            Self::Timeout => "timeout",
            Self::Error => "error",
            Self::Stopped => "stopped",
        }
    }
}

/// What one headless run produced. The product serializes this (its
/// `--output-json`), so every field is a plain value.
#[derive(Debug, Clone)]
pub struct HeadlessOutcome {
    /// Why the run ended.
    pub finish_reason: HeadlessFinish,
    /// Whether the wall-clock deadline fired.
    pub timed_out: bool,
    /// Wall-clock duration of the run, rounded to 0.1 s.
    pub duration_s: f64,
    /// The session directory (where the bookkeeping files landed).
    pub session_dir: std::path::PathBuf,
    /// Number of LLM turn iterations the telemetry observer counted.
    pub turns: u32,
    /// Token/tool totals from the session metrics (single source — the same
    /// numbers in `session_metrics.json`).
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub thinking_tokens: u64,
    pub tool_calls: u32,
    /// A failure description when `finish_reason` is `error`.
    pub error: Option<String>,
}

/// Map the engine's [`RunOutcome`] (or error) onto the headless vocabulary.
///
/// `timed_out` is the caller's wall-clock flag: a `Cancelled` outcome is only
/// a timeout when that flag fired — a bare cancel is an error.
pub fn classify_finish(
    result: &phi_agent::AgentResult<RunOutcome>,
    timed_out: bool,
) -> HeadlessFinish {
    match result {
        Ok(RunOutcome::Completed) | Ok(RunOutcome::Continuing) => HeadlessFinish::Idle,
        Ok(RunOutcome::MaxTurnsExceeded { .. }) => HeadlessFinish::MaxTurns,
        Ok(RunOutcome::Cancelled) if timed_out => HeadlessFinish::Timeout,
        Ok(RunOutcome::Cancelled) => HeadlessFinish::Error,
        Ok(RunOutcome::Failed { .. }) => HeadlessFinish::Error,
        Ok(RunOutcome::Stopped { .. }) => HeadlessFinish::Stopped,
        Err(e) if timed_out && e.is_cancelled() => HeadlessFinish::Timeout,
        Err(_) => HeadlessFinish::Error,
    }
}

fn error_message(
    result: &phi_agent::AgentResult<RunOutcome>,
    finish: HeadlessFinish,
) -> Option<String> {
    if finish == HeadlessFinish::Timeout {
        return None;
    }
    match result {
        Ok(RunOutcome::Failed { error }) => Some(error.clone()),
        Ok(RunOutcome::Cancelled) => Some("cancelled".to_string()),
        Ok(RunOutcome::Stopped { reason }) => Some(reason.clone()),
        Err(e) => Some(e.to_string()),
        _ => None,
    }
}

/// Run one headless turn on `session` and write the session's bookkeeping.
///
/// `timeout` is the wall-clock deadline for the whole turn (`None` = no
/// deadline). On expiry the run's cancel token is fired and the runner waits
/// for `run_turn` to unwind — the engine observes the token at the loop top,
/// inside the stream select and around tool execution — so a timed-out run
/// still lands its partial trajectory in `messages.jsonl`.
pub async fn run_headless(
    agent: Arc<PhiAgent>,
    session: SessionId,
    session_ctx: &SessionContext,
    product_name: &str,
    prompt: &str,
    timeout: Option<Duration>,
) -> HeadlessOutcome {
    let start = Instant::now();
    let turn_number = session_ctx.last_turn_number() + 1;

    // Per-turn token usage tracking: the same observer the TUI's turn runner
    // starts, so `session_metrics.json` has the same shape on either path.
    let mut telemetry = phi_telemetry::init_telemetry(
        agent.runtime(),
        session_ctx.session_id.clone(),
        product_name.to_string(),
        agent.config.model.clone(),
    );

    let events: Arc<Mutex<Vec<RuntimeEvent>>> = Arc::new(Mutex::new(Vec::new()));
    let events_cb = Arc::clone(&events);

    let timed_out = Arc::new(AtomicBool::new(false));
    let cancel_task = timeout.map(|deadline| {
        let flag = Arc::clone(&timed_out);
        let agent = Arc::clone(&agent);
        tokio::spawn(async move {
            tokio::time::sleep(deadline).await;
            flag.store(true, Ordering::SeqCst);
            agent.cancel();
        })
    });

    let result = agent
        .run_turn(session.clone(), prompt, move |ev| {
            events_cb.lock().unwrap().push(ev);
            Ok(())
        })
        .await;

    if let Some(task) = cancel_task {
        task.abort();
    }

    let was_timed_out = timed_out.load(Ordering::SeqCst);
    let finish = classify_finish(&result, was_timed_out);
    let error = error_message(&result, finish);

    // The same two writes the TUI's turn runner makes after every turn — on
    // every exit path, so a timeout still lands its partial trajectory.
    let turn_events = events.lock().unwrap().clone();
    persist_turn(
        &agent,
        &session,
        session_ctx,
        turn_number,
        &turn_events,
        prompt,
    )
    .await;

    // Data, not logs: drain the async journal before the run's verdict is
    // written — the result JSON must never outlive its own evidence.
    phi_agent::journal::global().flush();

    // Finalize and persist the session metrics.
    telemetry.shutdown().await;
    let metrics_outcome = match &result {
        Ok(outcome) => phi_telemetry::types::run_outcome_to_session_outcome(outcome),
        Err(e) if e.is_cancelled() => phi_telemetry::SessionOutcome::Cancelled,
        Err(_) => phi_telemetry::SessionOutcome::Failed,
    };
    let (turns, input_tokens, output_tokens, thinking_tokens, tool_calls) = {
        let mut metrics = telemetry.session.read().await.clone();
        metrics.finalize(metrics_outcome);
        let _ = phi_telemetry::save_metrics(&metrics, &session_ctx.session_dir);
        (
            metrics.total_turns,
            metrics.total_input_tokens,
            metrics.total_output_tokens,
            metrics.total_thinking_tokens,
            metrics.total_tool_calls,
        )
    };

    let duration_s = (start.elapsed().as_secs_f64() * 10.0).round() / 10.0;

    HeadlessOutcome {
        finish_reason: finish,
        timed_out: was_timed_out,
        duration_s,
        session_dir: session_ctx.session_dir.clone(),
        turns,
        input_tokens,
        output_tokens,
        thinking_tokens,
        tool_calls,
        error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(outcome: RunOutcome) -> phi_agent::AgentResult<RunOutcome> {
        Ok(outcome)
    }

    #[test]
    fn completed_and_continuing_are_idle() {
        assert_eq!(
            classify_finish(&ok(RunOutcome::Completed), false),
            HeadlessFinish::Idle
        );
        assert_eq!(
            classify_finish(&ok(RunOutcome::Continuing), false),
            HeadlessFinish::Idle
        );
    }

    #[test]
    fn max_turns_maps_to_max_turns() {
        assert_eq!(
            classify_finish(&ok(RunOutcome::MaxTurnsExceeded { turns: 3 }), false),
            HeadlessFinish::MaxTurns
        );
        assert_eq!(HeadlessFinish::MaxTurns.as_str(), "max_turns");
    }

    /// protects: a wall-clock timeout is reported as `timeout`, while a bare
    /// cancel (no deadline fired) is an error — the two `Cancelled` faces
    /// must not be conflated. fails_when: `Cancelled` always maps to one of
    /// them regardless of the flag.
    #[test]
    fn cancelled_is_timeout_only_when_the_deadline_fired() {
        assert_eq!(
            classify_finish(&ok(RunOutcome::Cancelled), true),
            HeadlessFinish::Timeout
        );
        assert_eq!(
            classify_finish(&ok(RunOutcome::Cancelled), false),
            HeadlessFinish::Error
        );
        let cancelled_err: phi_agent::AgentResult<RunOutcome> =
            Err(phi_agent::AgentError::Cancelled);
        assert_eq!(
            classify_finish(&cancelled_err, true),
            HeadlessFinish::Timeout
        );
        assert_eq!(
            classify_finish(&cancelled_err, false),
            HeadlessFinish::Error
        );
    }

    #[test]
    fn failed_and_errors_are_error() {
        assert_eq!(
            classify_finish(
                &ok(RunOutcome::Failed {
                    error: "boom".into()
                }),
                false
            ),
            HeadlessFinish::Error
        );
        let llm_err: phi_agent::AgentResult<RunOutcome> =
            Err(phi_agent::AgentError::Llm("down".into()));
        assert_eq!(classify_finish(&llm_err, false), HeadlessFinish::Error);
        assert_eq!(HeadlessFinish::Error.as_str(), "error");
    }

    #[test]
    fn timeout_outcome_carries_no_error_string() {
        let r = ok(RunOutcome::Cancelled);
        assert_eq!(error_message(&r, HeadlessFinish::Timeout), None);
        assert_eq!(
            error_message(&r, HeadlessFinish::Error).as_deref(),
            Some("cancelled")
        );
        assert_eq!(
            error_message(
                &ok(RunOutcome::Failed {
                    error: "boom".into()
                }),
                HeadlessFinish::Error
            )
            .as_deref(),
            Some("boom")
        );
    }
}
