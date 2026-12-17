//! The turn bookkeeping every runner writes after a turn: the per-turn
//! event log (`turn_NNN.jsonl`), the window snapshot (`messages.jsonl`).
//!
//! The TUI's turn runner ([`super::agent_loop`]) and the headless runner
//! ([`super::headless`]) share these two writes — a single source keeps the
//! on-disk shape the same whichever way the session was driven.

use phi_agent::{
    PhiAgent, RuntimeEvent, SessionContext, SessionId, persist_window_messages, save_turn_log,
};

/// Write the turn's event log and the current window snapshot.
///
/// Best-effort: a failed write is logged and the run continues (matches the
/// TUI's long-standing behavior — persistence must never kill a live turn).
pub(crate) async fn persist_turn(
    agent: &PhiAgent,
    session: &SessionId,
    session_ctx: &SessionContext,
    turn_number: u32,
    events: &[RuntimeEvent],
    user_input: &str,
) {
    if let Err(e) = save_turn_log(session_ctx, turn_number, events, user_input) {
        tracing::warn!(error = %e, "failed to save turn log");
    }

    // Snapshot current window messages for resume support.
    if let Ok(msgs) = agent.runtime().get_messages(session).await
        && let Err(e) = persist_window_messages(&session_ctx.session_dir, &msgs)
    {
        tracing::warn!(error = %e, "failed to persist window messages");
    }
}
