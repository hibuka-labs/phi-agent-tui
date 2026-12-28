//! Live state for the boxed thinking panel of the focused agent.
//!
//! Split impl of `App` (methods live here, state stays on `App`), split out
//! of `task_panel` by responsibility: that module owns the task-row
//! lifecycle, this one owns the panel's live face — the tail lines, the
//! attribution and the token estimate.

use phi_tui::lines::LineKind;

use crate::app::App;
use crate::task_focus::FocusTarget;
use crate::task_panel::TaskRow;

/// Live state for the thinking panel of the focused agent: logical tail
/// lines (hard breaks only — the panel wraps at its own body width;
/// unprefixed, the panel title owns agent attribution), the agent id when a
/// child, and the pending thought's char count (token estimate).
pub(crate) struct ThinkingPanelState {
    pub(crate) lines: Vec<String>,
    pub(crate) agent: Option<String>,
    pub(crate) chars: usize,
    /// `None` = tick the live clock (`thinking_since`); `Some` = freeze the
    /// title on a settled duration (the held box, design §19).
    pub(crate) elapsed_secs: Option<u64>,
}

impl App {
    /// A child's live streaming tail for the focused view: `(text, kind)` with
    /// the `[<id>] ` first-line prefix already applied, matching the shape the
    /// eventual committed line will have (`StreamState::flush_text`). Owned
    /// copy — keeps `render_output`'s borrow graph simple at ~1 clone/frame.
    pub fn child_stream_tail_raw(&self, id: &str) -> Option<(String, LineKind)> {
        let (raw, kind) = self.child_streams.get(id)?.tail_raw()?;
        Some((format!("[{id}] {raw}"), kind))
    }

    /// A child's live tail as logical lines (hard breaks only — the consumer
    /// wraps at its own width), first line prefixed like the committed lines
    /// will be.
    pub fn child_stream_tail_lines(&self, id: &str) -> Option<(Vec<String>, LineKind)> {
        let (raw, kind) = self.child_streams.get(id)?.tail_raw()?;
        let mut lines: Vec<String> = raw.split('\n').map(str::to_string).collect();
        if let Some(first) = lines.first_mut() {
            *first = format!("[{id}] {first}");
        }
        Some((lines, kind))
    }

    /// Live state for the thinking panel of the **focused** agent. `None` when
    /// the focused stream has no pending THOUGHT — only thought tails panel;
    /// pending prose keeps streaming inline. Root looks at `stream`, a focused
    /// child at its `child_streams` entry. Body lines are UNPREFIXED: the panel
    /// title already names the agent (`thinking - <id>`), and the `[<id>] `
    /// prefix is only for stream lines that land in the shared transcript.
    pub(crate) fn thinking_panel_state(&self) -> Option<ThinkingPanelState> {
        // Design §19: a settled thought stays BOXED (its fold row stands
        // down) until the next visible row — the held box is panel state too.
        if let Some(held) = self.held_panel_state() {
            return Some(held);
        }
        match &self.task_panel.focus {
            FocusTarget::Input => {
                if !self.stream.has_pending_thought() {
                    return None;
                }
                let (raw, _) = self.stream.tail_raw()?;
                // Logical lines (hard breaks only): the panel wraps at its own
                // body width, and width-pre-wrapped rows leave the seam
                // remnant alone on its row (2026-12-28: `pus|h?`, `ans|wer`).
                let lines = raw.split('\n').map(str::to_string).collect();
                let chars = raw.chars().count();
                Some(ThinkingPanelState {
                    lines,
                    agent: None,
                    chars,
                    elapsed_secs: None,
                })
            }
            FocusTarget::TaskList(id) => {
                // Background rows have no thought stream — only a sub-agent
                // row can be the focused "thinking" subject.
                let TaskRow::SubAgent(agent) = self
                    .task_rows()
                    .into_iter()
                    .find(|r| r.id() == id.as_str())?
                else {
                    return None;
                };
                let stream = self.child_streams.get(&agent)?;
                let (raw, kind) = stream.tail_raw()?;
                if kind != LineKind::Thought {
                    return None;
                }
                let lines = raw.split('\n').map(str::to_string).collect();
                let chars = raw.chars().count();
                Some(ThinkingPanelState {
                    lines,
                    agent: Some(agent),
                    chars,
                    elapsed_secs: None,
                })
            }
        }
    }

    /// Whether the boxed (folded) thinking panel is *wanted* for the focused
    /// agent — the exact predicate `render_output` uses to choose the
    /// placeholder rows. Terminal/output-fit guards are the caller's job
    /// (they need frame geometry). Shared by the renderer so the process
    /// status line can drop the redundant "thinking..." when the panel already
    /// reports it (Ctrl+O folded view).
    pub(crate) fn thinking_panel_wanted(&self) -> bool {
        !self.show_thoughts && self.thinking_panel_state().is_some()
    }
}
