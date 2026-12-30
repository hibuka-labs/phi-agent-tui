//! Tests for [`super`] — the input pump and the mid-turn command lane
//! (split out of `input.rs` to keep every source file under the
//! 1000-line rule; `#[path]` keeps private-item access).

use super::*;
use crate::shell::CommandAction;
use std::sync::Mutex;

fn spec(name: &str, mid_turn: bool, action: CommandAction) -> CommandSpec {
    CommandSpec {
        name: name.to_string(),
        trigger: crate::shell::CommandTrigger::Slash,
        help: String::new(),
        in_picker: false,
        action,
        mid_turn,
    }
}

fn answer_action(answer: &str) -> CommandAction {
    let answer = answer.to_string();
    Arc::new(move |_| Box::pin(std::future::ready(ShellFlow::Answer(answer.clone()))))
}

/// protects: a bang row (`!cmd`) rides the mid-turn lane like any flagged
/// command — it runs NOW while the turn streams and answers through the
/// non-settling system line. fails_when: the bang line waits for the turn
/// to settle, or its answer settles the streaming turn.
/// no_claim: the action's own copy.
#[tokio::test]
async fn a_bang_command_runs_in_the_mid_turn_lane() {
    let mut app = App::new();
    let (event_tx, mut event_rx) = mpsc::unbounded_channel();
    let mut bang = spec("", true, answer_action("hi"));
    bang.trigger = crate::shell::CommandTrigger::Bang;
    let commands = vec![bang];
    assert!(try_mid_turn_command(
        &mut app,
        "!echo hi",
        &commands,
        &event_tx,
        &crate::run::test_llm::stub_agent()
    ));
    let ev = event_rx.recv().await.expect("the action answers");
    assert!(
        matches!(&ev, TuiEvent::SystemLine(s) if s == "hi"),
        "answered via SystemLine, got {ev:?}"
    );
}

/// protects: `AnswerAndRecord` on the mid-turn lane — the record rides
/// the engine's steer queue (a user message at the next step boundary,
/// never a mid-fragment splice) while the user sees only the display
/// half. fails_when: the record is dropped, shown to the user, or its
/// answer settles the streaming turn. no_claim: the display copy.
#[tokio::test]
async fn a_mid_turn_record_rides_the_steer_queue() {
    let agent = crate::run::test_llm::stub_agent();
    let mut app = App::new();
    let (event_tx, mut event_rx) = mpsc::unbounded_channel();
    let action: CommandAction = {
        Arc::new(|_: String| {
            Box::pin(std::future::ready(ShellFlow::AnswerAndRecord {
                display: "shown".to_string(),
                record: "$ ls\nhi".to_string(),
            }))
        })
    };
    let mut bang = spec("", true, action);
    bang.trigger = crate::shell::CommandTrigger::Bang;
    let commands = vec![bang];
    assert!(try_mid_turn_command(
        &mut app, "!ls", &commands, &event_tx, &agent
    ));
    let ev = event_rx.recv().await.expect("the action answers");
    assert!(
        matches!(&ev, TuiEvent::SystemLine(s) if s == "shown"),
        "the display half settles as a system line, got {ev:?}"
    );
    let queued: Vec<String> = agent
        .runtime()
        .steering_snapshot()
        .into_iter()
        .map(|m| m.text)
        .collect();
    assert_eq!(queued, vec!["$ ls\nhi".to_string()]);
}

/// protects: the mid-turn lane runs a flagged command while the turn
/// streams — it echoes now and answers through a non-settling system
/// line, holding its claim until the answer lands. fails_when: the
/// command waits for the turn, or its answer settles the turn.
/// no_claim: the action's own copy.
#[tokio::test]
async fn the_mid_turn_lane_runs_a_flagged_command_now() {
    let mut app = App::new();
    let (event_tx, mut event_rx) = mpsc::unbounded_channel();
    let commands = vec![spec("model", true, answer_action("pick popped"))];
    assert!(try_mid_turn_command(
        &mut app,
        "/model",
        &commands,
        &event_tx,
        &crate::run::test_llm::stub_agent()
    ));
    assert!(
        app.transcript
            .output
            .iter()
            .any(|l| l.kind == phi_tui::lines::LineKind::User && l.text.contains("/model")),
        "the command echoes now, not at some later send site"
    );
    assert!(
        app.mid_commands.lock().unwrap().contains("/model"),
        "the claim is held while the action runs"
    );
    let ev = event_rx.recv().await.expect("the action answers");
    assert!(
        matches!(&ev, TuiEvent::SystemLine(s) if s == "pick popped"),
        "answered via SystemLine, got {ev:?}"
    );
    assert!(
        !app.mid_commands.lock().unwrap().contains("/model"),
        "the claim is released when the action answers"
    );
}

/// protects: a command without the flag stays in the classic lane — the
/// caller holds it for the post-turn flush instead. fails_when: every
/// command spawns mid-turn. no_claim: the queue's own behavior.
#[tokio::test]
async fn an_unflagged_command_stays_in_the_classic_lane() {
    let mut app = App::new();
    let (event_tx, mut event_rx) = mpsc::unbounded_channel();
    let commands = vec![spec("plugin", false, answer_action("late"))];
    assert!(!try_mid_turn_command(
        &mut app,
        "/plugin",
        &commands,
        &event_tx,
        &crate::run::test_llm::stub_agent()
    ));
    assert!(event_rx.try_recv().is_err(), "nothing was spawned");
}

/// protects: the same command already executing in the lane is refused,
/// not duplicated — a hammered Enter is one pick, not two. fails_when:
/// the repeat spawns a second action. no_claim: the notice wording.
#[tokio::test]
async fn a_running_mid_command_is_refused_not_duplicated() {
    let mut app = App::new();
    assert!(app.claim_mid_command("/model"));
    let (event_tx, mut event_rx) = mpsc::unbounded_channel();
    let commands = vec![spec("model", true, answer_action("second pick"))];
    assert!(try_mid_turn_command(
        &mut app,
        "/model",
        &commands,
        &event_tx,
        &crate::run::test_llm::stub_agent()
    ));
    assert!(event_rx.try_recv().is_err(), "the duplicate spawns nothing");
}

/// protects: an action that declines the input cannot fall through to a
/// model turn mid-turn — it degrades to a system line naming the
/// command. fails_when: a decline starts a second turn while one
/// streams. no_claim: the decline wording.
#[tokio::test]
async fn a_declined_mid_command_answers_with_a_decline_line() {
    let mut app = App::new();
    let (event_tx, mut event_rx) = mpsc::unbounded_channel();
    let commands = vec![spec(
        "model",
        true,
        Arc::new(|_| Box::pin(std::future::ready(ShellFlow::Unhandled))),
    )];
    assert!(try_mid_turn_command(
        &mut app,
        "/model",
        &commands,
        &event_tx,
        &crate::run::test_llm::stub_agent()
    ));
    let ev = event_rx.recv().await.expect("the decline still answers");
    assert!(
        matches!(&ev, TuiEvent::SystemLine(s) if s == "/model declined the input"),
        "got {ev:?}"
    );
}

// ── observability: every mid-turn outcome leaves one trace line ──

/// A field recorder for `tui: mid-turn command` events: keeps each event
/// as `"outcome|command|answer_head"`.
#[derive(Clone, Default)]
struct MidTurnLogProbe {
    seen: Arc<Mutex<Vec<String>>>,
}

impl tracing::Subscriber for MidTurnLogProbe {
    fn enabled(&self, _meta: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn register_callsite(
        &self,
        _meta: &'static tracing::Metadata<'_>,
    ) -> tracing::subscriber::Interest {
        // Always: the probe never gates, so the cached callsite interest
        // stays deliverable however it gets combined.
        tracing::subscriber::Interest::always()
    }
    fn new_span(&self, _attrs: &tracing::span::Attributes<'_>) -> tracing::Id {
        tracing::Id::from_u64(1)
    }
    fn record(&self, _span: &tracing::Id, _values: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _span: &tracing::Id, _follows: &tracing::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        struct Grab(
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        );
        impl tracing::field::Visit for Grab {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                let rendered = format!("{value:?}").trim_matches('"').to_string();
                match field.name() {
                    "message" => self.0 = Some(rendered),
                    "outcome" => self.1 = Some(rendered),
                    "command" => self.2 = Some(rendered),
                    "answer_head" => self.3 = Some(rendered),
                    _ => {}
                }
            }
        }
        let mut grab = Grab(None, None, None, None);
        event.record(&mut grab);
        let (Some(message), Some(outcome), Some(command)) = (grab.0, grab.1, grab.2) else {
            return;
        };
        if !message.starts_with("tui: mid-turn command") {
            return;
        }
        self.seen.lock().expect("probe lock").push(format!(
            "{outcome}|{command}|{}",
            grab.3.unwrap_or_default()
        ));
    }
    fn enter(&self, _span: &tracing::Id) {}
    fn exit(&self, _span: &tracing::Id) {}
}

/// protects: a Steer-lane command leaves its text and its answer summary
/// in the session log — without these lines a mid-turn `/model` pick and
/// its `Main model set to: X (was Y)` confirm are invisible to session
/// forensics (the lane never reaches the `submit -> run` line).
/// fails_when: any outcome (ran, refused, answered) ships without its
/// line, or one outcome logs twice. no_claim: the notice wording.
#[tokio::test]
async fn every_mid_turn_outcome_leaves_one_trace_line() {
    let probe = MidTurnLogProbe::default();
    let seen = Arc::clone(&probe.seen);
    // Two registered dispatchers, both this probe (the paste probe's
    // JustOne workaround): with only one, a parallel test registering
    // its callsites under the no-op default poisons the global interest
    // cache to `never`; with two the interest combines over the registry
    // instead. The anchor stays live for the whole test.
    let _registry_anchor = tracing::Dispatch::new(probe.clone());
    let _guard = tracing::subscriber::set_default(probe.clone());
    tracing::callsite::rebuild_interest_cache();

    let mut app = App::new();
    let (event_tx, mut event_rx) = mpsc::unbounded_channel();
    // The gate parks the first action until the refused repeat has been
    // checked: on a multi-thread runtime a ready action could answer
    // before the second call and fake a second spawn.
    let gate = Arc::new(tokio::sync::Semaphore::new(0));
    let action: crate::shell::CommandAction = {
        let gate = Arc::clone(&gate);
        let answer =
            "Main model set to: gpt-4-turbo (was gpt-4)\n  saved to config.json".to_string();
        Arc::new(move |_: String| {
            let gate = Arc::clone(&gate);
            let answer = answer.clone();
            Box::pin(async move {
                let _permit = gate.acquire().await.expect("gate open");
                ShellFlow::Answer(answer)
            })
        })
    };
    let commands = vec![spec("model", true, action)];
    assert!(try_mid_turn_command(
        &mut app,
        "/model",
        &commands,
        &event_tx,
        &crate::run::test_llm::stub_agent()
    ));
    // No yield between the two calls: the claim is still held, so this
    // hammered repeat is refused rather than spawned.
    assert!(try_mid_turn_command(
        &mut app,
        "/model",
        &commands,
        &event_tx,
        &crate::run::test_llm::stub_agent()
    ));
    assert!(
        event_rx.try_recv().is_err(),
        "the refused repeat spawns nothing"
    );
    // The refusal is on the log now — let the parked action answer.
    gate.add_permits(1);
    let ev = event_rx.recv().await.expect("the first run answers");
    assert!(
        matches!(&ev, TuiEvent::SystemLine(s) if s.starts_with("Main model set to:")),
        "got {ev:?}"
    );

    assert_eq!(
        *seen.lock().expect("probe lock"),
        vec![
            "ran|/model|".to_string(),
            "refused|/model|".to_string(),
            "answered|/model|Main model set to: gpt-4-turbo (was gpt-4)".to_string(),
        ],
        "one line per outcome, in order, carrying the answer's first line"
    );
}
