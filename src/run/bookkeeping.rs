//! The turn bookkeeping every runner writes after a turn: the per-turn
//! event log (`turn_NNN.jsonl`), the window snapshot (`messages.jsonl`).
//!
//! The TUI's turn runner ([`super::agent_loop()`]) and the headless runner
//! ([`super::headless`]) share these two writes — a single source keeps the
//! on-disk shape the same whichever way the session was driven.

use phi_agent::{PhiAgent, RuntimeEvent, SessionContext, SessionId, save_turn_log};

/// Capture in-flight sub-agents before shutdown (design: notes/design/
/// child-exit-loss.md). Children die with the process — this record is what
/// the next resume discloses, so nobody waits on a report that can never
/// arrive. Best-effort and non-blocking: a failed write degrades to the old
/// silent-loss behavior and is traced, never a reason to skip the exit.
/// Returns how many children were recorded (P2's exit line reads it).
pub(crate) fn capture_lost_children(app: &crate::app::App, session_dir: &std::path::Path) -> usize {
    use crate::task_layout::SubAgentStatus;
    let lost: Vec<phi_agent::session::lost_children::LostChild> = app
        .sub_agents
        .iter()
        .filter(|(_, state)| matches!(state.status, SubAgentStatus::Running))
        .map(
            |(path, state)| phi_agent::session::lost_children::LostChild {
                name: path.clone(),
                status: "running".to_string(),
                tool_calls: state.events.len(),
                residual: residual_of(state),
            },
        )
        .collect();
    if lost.is_empty() {
        return 0;
    }
    let count = lost.len();
    match phi_agent::session::lost_children::write_lost_children(session_dir, &lost) {
        Ok(()) => {
            tracing::info!(count, "lost-children record written before shutdown");
        }
        Err(e) => {
            tracing::warn!(error = %e, "lost-children record failed at shutdown");
        }
    }
    count
}

/// P1 residual (design notes/design/child-exit-loss.md §3.1): the child's
/// work trail as the parent observed it — its last tool events, bounded at
/// the framework's per-child budget. The turn-cap path nudges a graceful
/// wrap-up while alive; at exit this trail is the only work record left.
fn residual_of(state: &crate::app::SubAgentState) -> Option<String> {
    use phi_agent::session::lost_children::RESIDUAL_MAX_CHARS;
    if state.events.is_empty() {
        return None;
    }
    let mut lines: Vec<String> = Vec::new();
    let mut used = 0usize;
    for event in state.events.iter().rev().take(8).rev() {
        let mut summary: String = event.summary.chars().take(160).collect();
        if event.summary.chars().count() > 160 {
            summary.push('…');
        }
        let line = format!("{}: {}", event.tool_name, summary);
        used += line.chars().count() + 1;
        if used > RESIDUAL_MAX_CHARS {
            break;
        }
        lines.push(line);
    }
    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    }
}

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
    // Data, not logs — the writes ride the async journal so the agent loop
    // never blocks on fsync. Integrity discards (rare) keep the sync path:
    // their evidence artifact has side effects the journal cannot carry.
    let integrity = events
        .iter()
        .any(|e| matches!(e, RuntimeEvent::IntegrityDiscard { .. }));
    if integrity {
        if let Err(e) = save_turn_log(session_ctx, turn_number, events, user_input) {
            tracing::warn!(error = %e, "failed to save turn log");
        }
    } else {
        let body = phi_agent::event_log::turn_log_body(turn_number, events, user_input);
        let path = session_ctx.turn_path(turn_number as usize);
        phi_agent::journal::global().append(&path.display().to_string(), body);
    }

    // Snapshot current window messages for resume support.
    if let Ok(msgs) = agent.runtime().get_messages(session).await {
        match phi_agent::session::messages_jsonl_body(&msgs) {
            Ok(body) => {
                let path = session_ctx.session_dir.join("messages.jsonl");
                phi_agent::journal::global().snapshot(&path.display().to_string(), body);
            }
            Err(e) => tracing::warn!(error = %e, "failed to serialize window messages"),
        }
    }
}
