//! Resume history replay and the resume digest line.

use super::*;
use crate::handlers::runtime::{result_row_projection, tool_invocation_text};

/// The contiguous tool-row block the replay is currently inside — the same
/// verdict `settle_tool_call` reaches live: a result may drop its tool name
/// only when the block around its call is all one tool (a name repeated there
/// just echoes the rows above) and no prose separates the two. A mixed block
/// (parallel `Shell` + `Cell`) keeps the name on every result: it is the
/// only attribution the interleaved rows leave.
#[derive(Default)]
pub(super) enum Block {
    /// No tool rows yet, or prose/user text reset the block.
    #[default]
    Fresh,
    /// The block so far is all this one tool.
    Single(String),
    /// Mixed tools — every result keeps its attribution.
    Mixed,
}

impl Block {
    fn add(&mut self, name: &str) {
        match self {
            Block::Fresh => *self = Block::Single(name.to_string()),
            Block::Single(n) if n == name => {}
            _ => *self = Block::Mixed,
        }
    }

    fn same_as(&self, name: &str) -> bool {
        matches!(self, Block::Single(n) if n == name)
    }
}

/// One-line digest pushed after the replayed history. The resume viewport
/// lands on the tail of the conversation, so without this the user has no
/// signal that the full history is loaded (or that PgUp reaches it).
/// Digest of what a resume restored: archived windows + the live window.
///
/// Both slices count — a rotated session's history is split across them, and
/// a digest that only mentioned the live window would under-report the
/// conversation the user just scrolled into.
pub(super) fn resume_digest_line(
    archived: &[ChatMessage],
    current: &[ChatMessage],
    title: Option<String>,
) -> String {
    let messages: Vec<&ChatMessage> = archived.iter().chain(current.iter()).collect();
    let turns = messages
        .iter()
        .filter(|m| {
            matches!(
                m,
                ChatMessage::User {
                    ephemeral: false,
                    ..
                }
            )
        })
        .count();
    // Leading space so a titled digest reads `resumed session "foo"` and an
    // untitled one still reads `resumed session` with no dangling gap.
    let label = title.map(|t| format!(" \"{t}\"")).unwrap_or_default();
    let turn_word = if turns == 1 { "turn" } else { "turns" };
    let msg_word = if messages.len() == 1 {
        "message"
    } else {
        "messages"
    };
    format!(
        "↩ resumed session{label}: {turns} {turn_word}, {} {msg_word}. PgUp scrolls history, send a message to continue",
        messages.len()
    )
}

/// Drop the live-window head that already appears in the archive.
///
/// A restored window (or a rotation's user trail) sits in both slices — show
/// it once, from the archive, which is the fuller copy. Pure display de-dup
/// (the model still resumes from the live window as-is).
pub(super) fn drop_already_shown<'a>(
    archived: &[ChatMessage],
    live: &'a [ChatMessage],
) -> &'a [ChatMessage] {
    let seen: std::collections::HashSet<_> = archived.iter().filter_map(replay_key).collect();
    let mut start = 0;
    for msg in live {
        match replay_key(msg) {
            Some(key) if seen.contains(&key) => start += 1,
            _ => break,
        }
    }
    &live[start..]
}

/// Identity of a message for replay de-duplication.
pub(super) fn replay_key(msg: &ChatMessage) -> Option<(u8, String, String)> {
    match msg {
        ChatMessage::User { content, .. } => Some((0, String::new(), content.clone())),
        ChatMessage::Assistant {
            content: Some(c), ..
        } if !c.is_empty() => Some((1, String::new(), c.clone())),
        ChatMessage::Tool { name, content, .. } => {
            Some((2, name.clone().unwrap_or_default(), content.clone()))
        }
        _ => None,
    }
}

/// Replay historical `ChatMessage`s into the TUI transcript so the user sees
/// the previous conversation after `--resume`.
///
/// `archived` are the rotated-out windows from the history store and
/// `current` is the live window from `messages.jsonl`. Archived first, in
/// chronological order, with a divider between the two only when both are
/// present.
pub(super) fn replay_messages_to_transcript(
    app: &mut crate::app::App,
    archived: &[ChatMessage],
    current: &[ChatMessage],
) {
    if archived.is_empty() && current.is_empty() {
        return;
    }

    app.push_system("── resumed conversation ──");

    // One name map and one block state across both slices: the archive and
    // the live window are one conversation.
    let mut names = std::collections::HashMap::new();
    let mut block = Block::Fresh;
    for msg in archived {
        push_replayed_message(app, msg, &mut names, &mut block);
    }
    if !archived.is_empty() && !current.is_empty() {
        app.push_system("── current window ──");
        block = Block::Fresh;
    }
    for msg in current {
        push_replayed_message(app, msg, &mut names, &mut block);
    }

    app.push_system("── end of resumed conversation ──");
}

/// Push one historical message into the transcript as display lines — the
/// LIVE rows in skeleton form.
///
/// The call row is the live invocation row (tool name + readable arguments,
/// settled glyph) and the result row wears the live label chain
/// (`result_row_projection`): what each step *did* is the bright row a
/// resumed conversation keeps. The Ctrl+O fold — the tool's raw output — is
/// deliberately not resumed: it lives in `session.log` / `windows/NNN.jsonl`,
/// and `raw` on the model side is untouched.
pub(super) fn push_replayed_message(
    app: &mut crate::app::App,
    msg: &ChatMessage,
    names: &mut std::collections::HashMap<String, String>,
    block: &mut Block,
) {
    use phi_tui::lines::{LineKind, OutputLine, ToolState};

    match msg {
        ChatMessage::User { content, .. } => {
            app.transcript.push_user(content);
            *block = Block::Fresh;
        }
        ChatMessage::Assistant {
            content,
            tool_calls,
            ..
        } => {
            // Push text content (if any).
            // ONE raw OutputLine for the whole message: Normal prose is
            // wrapped at display time (markdown + `wrap_line`), and
            // `rewrap_output` keeps Normal lines whole for exactly that
            // reason. Pre-wrapping here froze the resume-time width into
            // the transcript, so a resized terminal kept stale breaks.
            if let Some(text) = content
                && !text.is_empty()
            {
                let text = text.clone();
                app.transcript.push(OutputLine {
                    original: Some(text.clone()),
                    text,
                    kind: LineKind::Normal,
                    spans: None,
                    detail: None,
                    tool_state: None,
                    process: false,
                });
                *block = Block::Fresh;
            }
            // Push tool call rows in the live invocation projection. The
            // name map feeds the result rows below: a persisted `Tool`
            // message carries no name (the engine's `ChatMessage::tool`
            // constructor drops it), so the calling Assistant is the only
            // attribution a parallel block has.
            if let Some(tcs) = tool_calls {
                for tc in tcs {
                    names.insert(tc.id.clone(), tc.name.clone());
                    let body = tool_invocation_text(
                        &tc.name,
                        &tc.arguments,
                        "",
                        app.transcript.wrap_width(),
                        &app.workspace_root,
                    );
                    block.add(&tc.name);
                    app.transcript.push(OutputLine {
                        text: format!("* {body}"),
                        kind: LineKind::Tool,
                        spans: None,
                        original: None,
                        // No fold: the argument block is Ctrl+O history.
                        detail: None,
                        // Settled: the replay only ever shows calls that ran
                        // (an interrupted one is closed by the synthesized
                        // result the loader patches in).
                        tool_state: Some(ToolState::Done),
                        process: app.tool_display.hides_call(&tc.name),
                    });
                }
            }
        }
        ChatMessage::Tool {
            tool_call_id,
            name,
            content,
            ..
        } => {
            let name = name
                .clone()
                .or_else(|| names.get(tool_call_id).cloned())
                .unwrap_or_else(|| "tool".to_string());
            let max_cols = app.transcript.wrap_width().saturating_sub(20).max(40);
            let same_block = block.same_as(&name);
            // The shared projection decides the row body (conclusion label /
            // head line, name kept or dropped); its fold is display-only
            // history and is deliberately not resumed.
            let (body, _fold) = result_row_projection(&name, content, same_block, max_cols);
            let text = if body.is_empty() {
                "  <".to_string()
            } else {
                format!("  < {body}")
            };
            block.add(&name);
            app.transcript.push(OutputLine {
                text,
                kind: LineKind::ToolResult,
                spans: None,
                original: None,
                detail: None,
                tool_state: None,
                process: app.tool_display.hides_result(&name),
            });
        }
        _ => {} // System / Custom — machine context, not conversation; skip.
    }
}
