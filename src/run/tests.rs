//! Tests for the run loop's helpers.

#[cfg(test)]
mod resume_digest_tests {
    use super::super::*;

    fn user(text: &str) -> ChatMessage {
        ChatMessage::user(text)
    }

    fn assistant(text: &str) -> ChatMessage {
        ChatMessage::Assistant {
            content: Some(text.into()),
            reasoning_content: None,
            thinking_signature: None,
            tool_calls: None,
        }
    }

    #[test]
    fn digest_counts_turns_and_messages_with_title() {
        let msgs = vec![
            user("你好"),
            assistant("你好！"),
            ChatMessage::Tool {
                tool_call_id: "tc1".into(),
                name: Some("read".into()),
                content: "x".into(),
                images: Vec::new(),
            },
            user("继续"),
            assistant("好的"),
        ];
        let line = resume_digest_line("20261208_0e2a6df7", &[], &msgs, Some("探究工程".into()));
        assert!(
            line.contains("resumed session 20261208_0e2a6df7 \"探究工程\""),
            "{line}"
        );
        assert!(line.contains("2 turns"), "{line}");
        assert!(line.contains("5 messages"), "{line}");
        assert!(line.contains("PgUp"), "{line}");
    }

    /// The digest names the session id outright: it is the one resume marker
    /// that survives BOTH entry paths (`--resume` boot and the in-session
    /// `/resume` switch — the boot hints are never replayed on a switch), so
    /// "which session am I in" must be answered here.
    #[test]
    fn digest_names_the_session_id_on_every_resume_path() {
        let line = resume_digest_line("20261208_0e2a6df7", &[], &[user("hi")], None);
        assert!(line.contains("resumed session 20261208_0e2a6df7"), "{line}");
    }

    #[test]
    fn digest_omits_title_when_absent() {
        let msgs = vec![user("hi"), assistant("hello")];
        let line = resume_digest_line("20261208_0e2a6df7", &[], &msgs, None);
        assert!(!line.contains('"'), "{line}");
        assert!(line.contains("1 turn, 2 messages"), "{line}");
    }

    /// Ephemeral user messages (skill bodies) never reach the persisted
    /// history, but if one ever did leak into a restored list it must not
    /// inflate the turn count the user is told about.
    #[test]
    fn digest_does_not_count_ephemeral_as_turn() {
        let msgs = vec![ChatMessage::user_ephemeral("skill body"), assistant("ok")];
        let line = resume_digest_line("20261208_0e2a6df7", &[], &msgs, None);
        assert!(line.contains("0 turns, 2 messages"), "{line}");
    }

    /// The exit diagnostic fires only for the full failure fingerprint in
    /// Apple Terminal: zero wheel events all run, and there was more history
    /// than one screen. Any wheel event, another terminal, or a short
    /// transcript keeps the exit output clean.
    #[test]
    fn wheel_dead_notice_needs_apple_terminal_zero_scroll_and_history() {
        let notice =
            wheel_dead_notice(Some("Apple_Terminal"), false, true).expect("notice expected");
        assert!(notice.contains("no wheel events were received"), "{notice}");
        assert!(notice.contains("Allow Mouse Reporting"), "{notice}");
        // Saw a wheel event: reporting works, stay quiet.
        assert_eq!(wheel_dead_notice(Some("Apple_Terminal"), true, true), None);
        // Nothing to scroll: the message would be noise.
        assert_eq!(
            wheel_dead_notice(Some("Apple_Terminal"), false, false),
            None
        );
        // Other terminals handle wheel natively or via their own settings.
        assert_eq!(wheel_dead_notice(Some("iTerm.app"), false, true), None);
        assert_eq!(wheel_dead_notice(None, false, true), None);
    }
}

/// Replay must follow the Normal-prose contract: one raw `OutputLine`, wrapped
/// at display time. Pre-wrapping froze the resume-time width into the
/// transcript — a later resize kept the stale breaks, because
/// `rewrap_output` deliberately leaves Normal lines whole.
#[cfg(test)]
mod replay_tests {
    use super::super::*;
    use crate::app::App;
    use phi_agent::llm_trait::message::ToolCallMessage;
    use phi_tui::lines::{LineKind, ToolState};

    fn assistant(text: &str) -> ChatMessage {
        ChatMessage::Assistant {
            content: Some(text.into()),
            reasoning_content: None,
            thinking_signature: None,
            tool_calls: None,
        }
    }

    fn assistant_calls(calls: Vec<(&str, &str, &str)>) -> ChatMessage {
        ChatMessage::Assistant {
            content: None,
            reasoning_content: None,
            thinking_signature: None,
            tool_calls: Some(
                calls
                    .into_iter()
                    .map(|(id, name, arguments)| ToolCallMessage {
                        id: id.into(),
                        name: name.into(),
                        arguments: arguments.into(),
                    })
                    .collect(),
            ),
        }
    }

    fn tool(id: &str, name: Option<&str>, content: &str) -> ChatMessage {
        ChatMessage::Tool {
            tool_call_id: id.into(),
            name: name.map(String::from),
            content: content.into(),
            images: Vec::new(),
        }
    }

    fn first_row(
        app: &App,
        kind: LineKind,
    ) -> &phi_tui::lines::OutputLine<crate::theme::ShellToken> {
        app.transcript
            .output
            .iter()
            .find(|l| l.kind == kind)
            .expect("row of that kind")
    }

    /// The replay skeleton's call row is the LIVE invocation row — tool name
    /// plus readable arguments, wearing the settled glyph — not a bare
    /// `⚙ name` marker. "What did this call do" is the bright row a resumed
    /// conversation must keep.
    #[test]
    fn replay_call_row_shows_tool_name_and_arguments() {
        let mut app = App::new();
        let msgs = vec![assistant_calls(vec![(
            "tc1",
            "Shell",
            r#"{"command":"mkdir foo"}"#,
        )])];
        replay_messages_to_transcript(&mut app, &[], &msgs, 0);
        let call = first_row(&app, LineKind::Tool);
        assert!(call.text.starts_with("* "), "{}", call.text);
        assert!(call.text.contains("Shell"), "{}", call.text);
        assert!(call.text.contains("mkdir foo"), "{}", call.text);
        assert_eq!(call.tool_state, Some(ToolState::Done));
    }

    /// The result row wears the conclusion label (live design §4), not the
    /// machine head of the raw output — and the raw body is nowhere on the
    /// row: Ctrl+O history is deliberately not resumed. The fixture pins
    /// `ListFiles`: it is a dispatch key the wire-rename sweep leaves alone,
    /// so the assertion reads the same before and after that sweep lands.
    #[test]
    fn replay_result_row_wears_the_conclusion_not_the_raw_head() {
        let mut app = App::new();
        let msgs = vec![
            assistant_calls(vec![("tc1", "ListFiles", r#"{"path":"."}"#)]),
            tool(
                "tc1",
                Some("ListFiles"),
                "Listing '.' (19 files, 20 dirs):\n  .git/\n  src/",
            ),
        ];
        replay_messages_to_transcript(&mut app, &[], &msgs, 0);
        let result = first_row(&app, LineKind::ToolResult);
        assert!(result.text.contains("listed 19 files"), "{}", result.text);
        assert!(!result.text.contains("Listing"), "{}", result.text);
        assert!(
            result.detail.is_none(),
            "Ctrl+O history must not be resumed: {:?}",
            result.detail
        );
    }

    /// A persisted Tool message carries no name (the engine's
    /// `ChatMessage::tool` constructor drops it) — the replay recovers it
    /// from the calling Assistant's tool_calls. Parallel calls make the name
    /// load-bearing: a mixed block keeps attribution on every result row.
    #[test]
    fn replay_recovers_missing_result_names_in_a_mixed_block() {
        let mut app = App::new();
        let msgs = vec![
            assistant_calls(vec![
                ("tc1", "Shell", r#"{"command":"ls"}"#),
                ("tc2", "Cell", r#"{"code":"1+1"}"#),
            ]),
            tool("tc1", None, "file.txt"),
            tool("tc2", None, "2"),
        ];
        replay_messages_to_transcript(&mut app, &[], &msgs, 0);
        let results: Vec<_> = app
            .transcript
            .output
            .iter()
            .filter(|l| l.kind == LineKind::ToolResult)
            .collect();
        assert_eq!(results.len(), 2);
        assert!(results[0].text.contains("Shell"), "{}", results[0].text);
        assert!(results[1].text.contains("Cell"), "{}", results[1].text);
    }

    /// Inside a single-tool block the result drops the redundant name (the
    /// live `settle_tool_call` rule) — the call row above is the attribution.
    #[test]
    fn replay_result_drops_the_redundant_name_in_a_single_tool_block() {
        let mut app = App::new();
        let msgs = vec![
            assistant_calls(vec![("tc1", "Shell", r#"{"command":"mkdir foo"}"#)]),
            tool("tc1", None, "done"),
        ];
        replay_messages_to_transcript(&mut app, &[], &msgs, 0);
        let result = first_row(&app, LineKind::ToolResult);
        assert_eq!(result.text, "  < done");
    }

    #[test]
    fn replay_keeps_prose_as_one_raw_line() {
        let mut app = App::new();
        let long = "The policy lives in the wake module and batches completions behind a quiet window so a burst of finished tasks costs one notification turn, not ten of them.";
        let msgs = vec![assistant(long)];
        replay_messages_to_transcript(&mut app, &[], &msgs, 0);
        let normals: Vec<_> = app
            .transcript
            .output
            .iter()
            .filter(|l| l.kind == LineKind::Normal)
            .collect();
        assert_eq!(normals.len(), 1, "prose must stay one logical line");
        assert_eq!(normals[0].text, long);
        assert_eq!(normals[0].original.as_deref(), Some(long));
    }

    /// The tool preview used to be a raw byte slice at 120, which panics
    /// mid-UTF-8 on non-ASCII output (any CJK repo) during resume.
    #[test]
    fn replay_tool_preview_never_panics_on_multibyte() {
        let mut app = App::new();
        let msgs = vec![ChatMessage::Tool {
            tool_call_id: "tc1".into(),
            name: Some("bash".into()),
            content: "中".repeat(200), // 600 bytes — past the old cut
            images: Vec::new(),
        }];
        replay_messages_to_transcript(&mut app, &[], &msgs, 0);
        let preview = app
            .transcript
            .output
            .iter()
            .find(|l| l.kind == LineKind::ToolResult)
            .expect("tool result line");
        assert!(preview.text.contains("bash"), "{}", preview.text);
        assert!(preview.text.len() < 300, "preview elided: {}", preview.text);
    }

    /// A rotated session splits its history across the archive and the live
    /// window. Resume used to replay only the live window, so the past was
    /// invisible — which from the outside is "resume shows no history".
    #[test]
    fn replay_shows_archived_windows_before_the_live_window() {
        let mut app = App::new();
        let archived = vec![ChatMessage::user("from the archived window")];
        let current = vec![assistant("from the live window")];
        replay_messages_to_transcript(&mut app, &archived, &current, 0);

        let text: Vec<&str> = app
            .transcript
            .output
            .iter()
            .map(|l| l.text.as_str())
            .collect();
        let archived_at = text
            .iter()
            .position(|t| t.contains("from the archived window"))
            .expect("archived line");
        let current_at = text
            .iter()
            .position(|t| t.contains("from the live window"))
            .expect("live line");
        assert!(
            archived_at < current_at,
            "archive is older, so it must render first"
        );
        assert!(
            text.iter().any(|t| t.contains("current window")),
            "a divider must separate the two when both are present: {text:?}"
        );
    }

    #[test]
    fn replay_omits_divider_when_only_one_source_has_content() {
        let mut app = App::new();
        replay_messages_to_transcript(&mut app, &[], &[assistant("only the live window")], 0);
        let text: Vec<&str> = app
            .transcript
            .output
            .iter()
            .map(|l| l.text.as_str())
            .collect();
        assert!(
            !text.iter().any(|t| t.contains("current window")),
            "{text:?}"
        );
    }

    #[test]
    fn resume_digest_counts_archived_and_live_messages() {
        let archived = vec![
            ChatMessage::user("older question"),
            assistant("older answer"),
        ];
        let current = vec![ChatMessage::user("latest question")];
        let line = resume_digest_line("20261208_0e2a6df7", &archived, &current, None);
        assert!(line.contains("2 turns"), "{line}");
        assert!(line.contains("3 messages"), "{line}");
    }

    /// Head + tail with a middle marker: the replay keeps the first N and the
    /// last N messages and one quiet grey row states how many the middle
    /// hides. The marker borrows the fold caption's look (`... +N ...
    /// hidden`) but is NOT a fold — nothing expands behind it.
    #[test]
    fn replay_keeps_head_and_tail_and_marks_the_hidden_middle() {
        let mut app = App::new();
        let msgs: Vec<ChatMessage> = (0..10)
            .map(|i| ChatMessage::user(format!("m{i}")))
            .collect();
        replay_messages_to_transcript(&mut app, &[], &msgs, 2);
        let text: Vec<&str> = app
            .transcript
            .output
            .iter()
            .map(|l| l.text.as_str())
            .collect();
        let shown = |s: &str| text.iter().any(|t| t.contains(s));
        assert!(shown("m0") && shown("m1"), "head kept: {text:?}");
        assert!(shown("m8") && shown("m9"), "tail kept: {text:?}");
        assert!(!shown("m5"), "middle hidden: {text:?}");
        let marker = text
            .iter()
            .find(|t| t.contains("messages hidden"))
            .expect("middle marker");
        assert!(marker.contains("+6"), "{marker}");
    }

    #[test]
    fn replay_under_the_limit_shows_everything_without_a_marker() {
        let mut app = App::new();
        let msgs = vec![ChatMessage::user("a"), ChatMessage::user("b")];
        replay_messages_to_transcript(&mut app, &[], &msgs, 2);
        let text: Vec<&str> = app
            .transcript
            .output
            .iter()
            .map(|l| l.text.as_str())
            .collect();
        assert!(text.iter().any(|t| t.contains("a")), "{text:?}");
        assert!(text.iter().any(|t| t.contains("b")), "{text:?}");
        assert!(!text.iter().any(|t| t.contains("hidden")), "{text:?}");
    }

    /// The escape hatch: a zero limit replays everything — a monster session
    /// can still be shown whole on purpose.
    #[test]
    fn replay_limit_zero_replays_everything() {
        let mut app = App::new();
        let msgs: Vec<ChatMessage> = (0..10)
            .map(|i| ChatMessage::user(format!("m{i}")))
            .collect();
        replay_messages_to_transcript(&mut app, &[], &msgs, 0);
        let text: Vec<&str> = app
            .transcript
            .output
            .iter()
            .map(|l| l.text.as_str())
            .collect();
        assert!(text.iter().any(|t| t.contains("m5")), "{text:?}");
        assert!(!text.iter().any(|t| t.contains("hidden")), "{text:?}");
    }
}

#[cfg(test)]
mod session_slot_tests {
    use super::super::*;
    use crate::shell::SessionIo;
    use std::sync::Arc;

    fn session_io(help: &str) -> SessionIo {
        SessionIo {
            enumerate: Arc::new(|_, _| Vec::new()),
            archived: Arc::new(|_, _| Vec::new()),
            restore: Arc::new(|_, _, _| true),
            resume_help: help.to_string(),
        }
    }

    #[test]
    fn resume_row_follows_the_session_slot() {
        // O6 (T13): 不填即关 — no session slot, no /resume row; the slot's
        // help text is product copy that rides the row.
        assert!(resume_row(&None).is_none());
        let row = resume_row(&Some(session_io("Switch to another session")));
        assert_eq!(
            row,
            Some((
                "resume".to_string(),
                "Switch to another session".to_string()
            ))
        );
    }
}

#[cfg(test)]
mod turn_end_event_tests {
    use super::super::*;
    use phi_agent::AgentError;

    /// A user cancel is not an error and never a plain done: both engine
    /// cancel shapes settle as `TurnCancelled`, stamping the verdict with the
    /// settle itself — the `RunCancelled` bus hop is not load-bearing for the
    /// summary word.
    #[test]
    fn a_user_cancel_settles_as_cancelled_not_an_error() {
        let err: AgentResult<RunOutcome> = Err(AgentError::Cancelled);
        assert!(matches!(turn_end_event(err), TuiEvent::TurnCancelled));
        assert!(matches!(
            turn_end_event(Ok(RunOutcome::Cancelled)),
            TuiEvent::TurnCancelled
        ));
    }

    #[test]
    fn real_failures_stay_errors() {
        assert!(matches!(
            turn_end_event(Ok(RunOutcome::Failed { error: "boom".into() })),
            TuiEvent::TurnError(e) if e == "boom"
        ));
        assert!(matches!(
            turn_end_event(Ok(RunOutcome::MaxTurnsExceeded { turns: 7 })),
            TuiEvent::TurnError(e) if e == "max turns (7) exceeded"
        ));
        let err: AgentResult<RunOutcome> = Err(AgentError::Internal("io broke".into()));
        assert!(matches!(
            turn_end_event(err),
            TuiEvent::TurnError(e) if e.contains("io broke")
        ));
    }

    #[test]
    fn completed_and_continuing_settle_as_done() {
        assert!(matches!(
            turn_end_event(Ok(RunOutcome::Completed)),
            TuiEvent::TurnDone
        ));
        assert!(matches!(
            turn_end_event(Ok(RunOutcome::Continuing)),
            TuiEvent::TurnDone
        ));
    }
}

#[cfg(test)]
mod steer_wire_tests {
    use super::super::*;
    use crate::app::{PendingImage, QueuedSteer};

    /// A capture file with just enough PNG magic for `sniff_mime`.
    fn capture(dir: &std::path::Path, name: &str) -> PendingImage {
        let path = dir.join(name);
        std::fs::write(&path, b"\x89PNG\r\n\x1a\nstub").expect("write capture");
        PendingImage {
            path,
            width: 1,
            height: 1,
        }
    }

    /// protects: the steer send reads the chips into the same wire shape as
    /// a submit — attachments on the vision channel, capture-path labels
    /// above the text. Session 20261207_3039458e: the steer sent text alone
    /// and the model answered it could not see the image. fails_when: the
    /// attachments are empty or the body lacks the label lines. no_claim:
    /// pixel content or the LLM's own eyes.
    #[test]
    fn steer_wire_parts_read_the_chips_into_the_wire_send() {
        let dir = std::env::temp_dir().join(format!("phi-steer-wire-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp capture dir");
        let img = capture(&dir, "shot.png");
        let entry = QueuedSteer {
            text: "看图".to_string(),
            images: vec![img.clone()],
        };

        let (body, attachments, warnings) = steer_wire_parts(&entry);

        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        assert_eq!(
            attachments.len(),
            1,
            "the chip must become a vision-channel attachment"
        );
        assert!(
            body.starts_with("<image name=1"),
            "the label rides above the text: {body}"
        );
        assert!(body.contains("看图"), "the draft rides the body: {body}");
        assert!(
            body.contains(&img.path.display().to_string()),
            "the label carries the capture path for residue recovery: {body}"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}

// ── The `!cmd` local-exec lane (AnswerAndRecord) ────────────────────────────

#[cfg(test)]
mod command_dispatch_tests {
    use super::super::*;
    use crate::shell::{CommandAction, CommandFuture, CommandSpec, CommandTrigger, ShellFlow};

    fn record_action(display: &str, record: &str) -> CommandAction {
        let display = display.to_string();
        let record = record.to_string();
        Arc::new(move |_: String| {
            let display = display.clone();
            let record = record.clone();
            Box::pin(std::future::ready(ShellFlow::AnswerAndRecord {
                display,
                record,
            })) as CommandFuture
        })
    }

    /// protects: the classic lane's `AnswerAndRecord` — the record lands in
    /// the session history as a user message before the system answer
    /// settles, and the input never becomes a model turn (the stub panics on
    /// any model call). fails_when: the record is dropped, the dispatch
    /// falls through (returns false / runs a turn), or the answer misses the
    /// settle channel. no_claim: the display copy.
    #[tokio::test]
    async fn the_classic_lane_records_context_before_settling() {
        let agent = test_llm::stub_agent();
        let session = agent.create_session().await;
        let (event_tx, mut event_rx) = mpsc::unbounded_channel();
        let bang = CommandSpec {
            name: "!".to_string(),
            trigger: CommandTrigger::Bang,
            help: String::new(),
            in_picker: false,
            action: record_action("shown", "$ ls\nhi"),
            mid_turn: false,
        };
        assert!(dispatch_command("!ls", &agent, &session, &[bang], &event_tx).await);
        let ev = event_rx.recv().await.expect("the action answers");
        assert!(
            matches!(&ev, TuiEvent::SystemMessage(s) if s == "shown"),
            "got {ev:?}"
        );
        let msgs = agent
            .runtime()
            .get_messages(&session)
            .await
            .expect("history");
        match msgs.last().expect("the record was appended") {
            ChatMessage::User { content, .. } => {
                assert!(content.contains("$ ls\nhi"), "{content:?}");
            }
            other => panic!("the record must land as a user message, got {other:?}"),
        }
    }

    /// protects: an input the table does not claim falls through to the
    /// model-turn path (`false`) — the dispatch never swallows prose.
    /// fails_when: plain text settles as a command. no_claim: the
    /// fall-through's own behavior.
    #[tokio::test]
    async fn unclaimed_input_falls_through_to_a_turn() {
        let agent = test_llm::stub_agent();
        let session = agent.create_session().await;
        let (event_tx, _event_rx) = mpsc::unbounded_channel();
        assert!(!dispatch_command("please fix the bug", &agent, &session, &[], &event_tx).await);
    }
}
