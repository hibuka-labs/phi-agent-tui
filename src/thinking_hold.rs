//! The boxed thinking panel's hold-open rule (design §19): a settled thought
//! does NOT fold away at settle. The box stays on screen, holding the full
//! text, until the next **visible** row arrives — hidden process rows are not
//! a handoff, so an invisible read stretch never opens a gap between the
//! thought and what it led to. Turn end (or the next user message, which is
//! itself a visible row) forces the fold.
//!
//! While held, the fold's summary row stands down: the box IS the thought's
//! face. The renderer skips the summary exactly when the panel fits; on a
//! terminal too small for the panel the summary draws as usual — the thought
//! is never lost, only its face changes.

use phi_tui::lines::{LineDetail, LineKind, OutputLine};

use crate::app::{AgentStatus, App, SubAgentStatus};
use crate::task_focus::FocusTarget;
use crate::task_panel::TaskRow;
use crate::theme::ShellToken;
use crate::thinking_panel::ThinkingPanelState;

/// The fold the panel is holding open this frame.
pub(crate) struct HeldThoughtFold {
    /// Transcript index of the fold row (the renderer stands its summary down).
    pub(crate) index: usize,
    pub(crate) raw: String,
    pub(crate) char_count: usize,
    pub(crate) duration_secs: Option<u64>,
}

impl App {
    /// The held fold for the focused agent, if the boxed panel should still
    /// be showing it. Conditions (all of design §19):
    /// - boxed mode (Ctrl+O loose draws folds expanded — no box exists);
    /// - the turn is live (`Running` — root, or the child when focused);
    /// - the fold is the last row the view DRAWS. Hidden process rows don't
    ///   count in the default view, everything counts in the audit view, so
    ///   the audit view hands off early at the first hidden row.
    pub(crate) fn held_thought_fold(&self) -> Option<HeldThoughtFold> {
        if self.show_thoughts {
            return None;
        }
        let (rows, turn_live, prose_pending): (&[OutputLine<ShellToken>], bool, bool) =
            match &self.task_panel.focus {
                FocusTarget::Input => (
                    self.transcript.output.as_slice(),
                    matches!(self.status, AgentStatus::Running { .. }),
                    self.stream.has_pending_text(),
                ),
                FocusTarget::TaskList(id) => {
                    let TaskRow::SubAgent(agent) = self
                        .task_rows()
                        .into_iter()
                        .find(|r| r.id() == id.as_str())?
                    else {
                        return None;
                    };
                    let rows = self.sub_agent_transcripts.get(&agent)?.as_slice();
                    let live = matches!(
                        self.sub_agents.get(&agent).map(|s| &s.status),
                        Some(SubAgentStatus::Running)
                    );
                    let prose = self
                        .child_streams
                        .get(&agent)
                        .is_some_and(|s| s.has_pending_text());
                    (rows, live, prose)
                }
            };
        // Live prose is the next visible point too (design §19: 模型文字
        // counts the moment it starts arriving, not only once it commits) —
        // session 20261128_d8acacf0: the box sat over a whole streaming
        // report because the words were still pending in the tail.
        if !turn_live || prose_pending {
            return None;
        }
        let (index, row) = rows
            .iter()
            .enumerate()
            .rev()
            .find(|(_, r)| !r.process || self.audit_view)?;
        if row.kind != LineKind::Thought {
            return None;
        }
        let Some(LineDetail::Folded {
            raw,
            char_count,
            duration_secs,
            ..
        }) = &row.detail
        else {
            return None;
        };
        Some(HeldThoughtFold {
            index,
            raw: raw.clone(),
            char_count: *char_count,
            duration_secs: *duration_secs,
        })
    }

    /// Panel state for the held box: the fold's full text (the `[{agent}] `
    /// attribution stripped — the panel title names the author), grown by any
    /// new segment streaming into the same box (design §19: 新思考长进同一个框).
    /// Supersedes the pending-thought panel state whenever a fold is held.
    pub(crate) fn held_panel_state(&self) -> Option<ThinkingPanelState> {
        let held = self.held_thought_fold()?;
        let (agent, pending_raw): (Option<String>, Option<String>) = match &self.task_panel.focus {
            FocusTarget::Input => (None, self.stream_pending_thought()),
            FocusTarget::TaskList(id) => {
                let TaskRow::SubAgent(agent) = self
                    .task_rows()
                    .into_iter()
                    .find(|r| r.id() == id.as_str())?
                else {
                    return None;
                };
                let pending = self
                    .child_streams
                    .get(&agent)
                    .and_then(|s| {
                        s.has_pending_thought()
                            .then(|| s.tail_raw().map(|(r, _)| r.to_string()))
                    })
                    .flatten();
                (Some(agent), pending)
            }
        };
        let mut body = held.raw;
        if let Some(id) = &agent {
            let prefix = format!("[{id}] ");
            if let Some(stripped) = body.strip_prefix(&prefix) {
                body = stripped.to_string();
            }
        }
        let mut chars = held.char_count;
        if let Some(p) = &pending_raw {
            if !body.is_empty() {
                body.push_str("\n\n");
            }
            body.push_str(p);
            chars += p.chars().count();
        }
        Some(ThinkingPanelState {
            // Logical lines (hard breaks only): the panel wraps at its own
            // body width — width-pre-wrapping here left seam remnants rows.
            lines: body.split('\n').map(str::to_string).collect(),
            agent,
            chars,
            // A ticking clock only while a segment streams; once the box is
            // purely holding, the title freezes on the thought's own duration.
            elapsed_secs: if pending_raw.is_some() {
                None
            } else {
                Some(held.duration_secs.unwrap_or(0) + 1)
            },
        })
    }

    /// The root stream's pending thought text, if one is streaming.
    fn stream_pending_thought(&self) -> Option<String> {
        self.stream
            .has_pending_thought()
            .then(|| self.stream.tail_raw().map(|(r, _)| r.to_string()))
            .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fold_row(raw: &str) -> OutputLine<ShellToken> {
        OutputLine {
            spans: None,
            original: None,
            detail: Some(LineDetail::Folded {
                raw: raw.to_string(),
                line_count: raw.lines().count(),
                char_count: raw.chars().count(),
                duration_secs: Some(3),
                meta_head: phi_tui::lines::MetaHead::None,
            }),
            text: raw.lines().next().unwrap_or("").to_string(),
            kind: LineKind::Thought,
            tool_state: None,
            process: false,
        }
    }

    fn hidden_row(text: &str) -> OutputLine<ShellToken> {
        OutputLine {
            text: text.to_string(),
            kind: LineKind::Tool,
            process: true,
            ..Default::default()
        }
    }

    /// protects: the hold rides the drawn-row rule — hidden rows never hand
    /// off, a visible row does, and an idle turn never holds. fails_when:
    /// the box hangs after the turn, or folds away over a hidden stretch.
    #[test]
    fn the_hold_follows_the_drawn_row_rule() {
        let mut app = App::new();
        app.transcript.push(fold_row("widen the search first"));
        app.transcript.push(hidden_row("* Read  a.rs"));
        app.status = AgentStatus::Running {
            phase: crate::app::Phase::Thinking,
        };
        let held = app.held_thought_fold().expect("held while the turn runs");
        assert_eq!(held.index, 0);
        assert!(held.raw.contains("widen the search"));

        // A visible row is a handoff.
        app.transcript.push(OutputLine {
            text: "the next move".into(),
            kind: LineKind::Normal,
            process: false,
            ..Default::default()
        });
        assert!(app.held_thought_fold().is_none(), "visible row hands off");

        // Turn end is a forced fold even with nothing visible after.
        app.transcript.output.pop();
        assert!(app.held_thought_fold().is_some(), "back to held");
        app.status = AgentStatus::Idle;
        assert!(app.held_thought_fold().is_none(), "idle turn never holds");
    }

    /// protects: the audit view counts every row as drawn, so the box hands
    /// off at the first hidden row there. fails_when: the audit view shows a
    /// stale box over rows that follow the thought in time.
    #[test]
    fn the_audit_view_hands_off_early() {
        let mut app = App::new();
        app.transcript.push(fold_row("widen the search first"));
        app.transcript.push(hidden_row("* Read  a.rs"));
        app.status = AgentStatus::Running {
            phase: crate::app::Phase::Thinking,
        };
        assert!(app.held_thought_fold().is_some());
        app.audit_view = true;
        assert!(
            app.held_thought_fold().is_none(),
            "audit draws the hidden row"
        );
    }
}
