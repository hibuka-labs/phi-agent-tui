//! Steer queue submission, mirror sync, and the queued strip.

use super::super::*;
use phi_agent::SteerMessage;

/// A text-only engine-side steer snapshot entry.
fn snap(text: &str) -> SteerMessage {
    SteerMessage::text_only(text)
}

/// A pasted screenshot chip (a capture path + chip dimensions).
fn chip(name: &str) -> PendingImage {
    PendingImage {
        path: std::path::PathBuf::from(format!("captures/{name}.png")),
        width: 10,
        height: 20,
    }
}

// ── Queue steering: Enter while running ──────────────────────────────────

/// Collect the echoed user-message texts in the transcript.
fn user_echoes(app: &App) -> Vec<String> {
    app.transcript
        .output
        .iter()
        .filter(|l| l.kind == LineKind::User)
        .map(|l| l.text.clone())
        .collect()
}

#[test]
fn enter_while_running_queues_instead_of_dropping() {
    let mut app = App::new();
    app.running = true;
    app.composer.insert_str("hold that thought");
    let action = app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(
        action,
        Some(Action::Steer(QueuedSteer::text("hold that thought")))
    );
    assert!(
        app.composer.is_empty(),
        "the draft leaves the composer when queued"
    );
}

#[test]
fn enter_while_running_with_empty_composer_queues_nothing() {
    let mut app = App::new();
    app.running = true;
    assert_eq!(app.handle_key(KeyCode::Enter, KeyModifiers::NONE), None);
}

/// protects: a screenshot pasted into a running turn rides the steer —
/// session 20261207_3039458e, where the chips were silently left behind and
/// the model answered "I can't see the image". fails_when: the payload has
/// no chips or the row keeps them. no_claim: how the send renders them.
#[test]
fn enter_while_running_with_chips_only_queues_the_images() {
    let mut app = App::new();
    app.running = true;
    app.pending_images.push(chip("shot"));
    let action = app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
    let Some(Action::Steer(payload)) = action else {
        panic!("chips alone must queue a steer, got {action:?}");
    };
    assert_eq!(payload.text, "", "an image-only steer has no text");
    assert_eq!(
        payload.images,
        vec![chip("shot")],
        "the chip must ride the steer — session 20261207_3039458e"
    );
    assert!(
        app.pending_images.is_empty(),
        "the chip leaves the row with the send"
    );
}

/// protects: text and chips queue together — one message, one payload.
/// fails_when: the chips stay behind or the payload drops them.
#[test]
fn enter_while_running_takes_the_chips_with_the_draft() {
    let mut app = App::new();
    app.running = true;
    app.composer.insert_str("看下这个图");
    app.pending_images.push(chip("shot"));
    let action = app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
    let Some(Action::Steer(payload)) = action else {
        panic!("expected a steer, got {action:?}");
    };
    assert_eq!(payload.text, "看下这个图");
    assert_eq!(payload.images, vec![chip("shot")]);
    assert!(app.pending_images.is_empty());
}

/// protects: a `/` command cannot carry chips (the held-command lane has no
/// message to attach them to) — they stay on the row for the next message
/// instead of vanishing with the command. fails_when: the chips leave the
/// row with a command steer. no_claim: what the command does when it runs.
#[test]
fn enter_while_running_with_a_slash_command_keeps_the_chips() {
    let mut app = App::new();
    app.running = true;
    app.composer.insert_str("/model");
    app.pending_images.push(chip("shot"));
    let action = app.handle_key(KeyCode::Enter, KeyModifiers::NONE);
    let Some(Action::Steer(payload)) = action else {
        panic!("expected a steer, got {action:?}");
    };
    assert_eq!(payload.text, "/model");
    assert!(
        payload.images.is_empty(),
        "a command steer carries no chips"
    );
    assert_eq!(
        app.pending_images,
        vec![chip("shot")],
        "the chips stay on the row for the next message"
    );
}

#[test]
fn enter_while_idle_still_submits() {
    let mut app = App::new();
    app.composer.insert_str("hello");
    assert_eq!(
        app.handle_key(KeyCode::Enter, KeyModifiers::NONE),
        Some(Action::Submit("hello".to_string()))
    );
}

#[test]
fn ctrl_enter_force_sends_the_draft() {
    let mut app = App::new();
    app.running = true;
    app.composer.insert_str("stop and answer");
    assert_eq!(
        app.handle_key(KeyCode::Enter, KeyModifiers::CONTROL),
        Some(Action::ForceSend(QueuedSteer::text("stop and answer")))
    );
}

/// protects: Ctrl+Enter with chips alone force-sends the pictures — the
/// interrupt face of the same never-a-silent-drop rule. fails_when: the key
/// queues nothing while chips wait.
#[test]
fn ctrl_enter_with_chips_only_queues_the_pictures() {
    let mut app = App::new();
    app.running = true;
    app.pending_images.push(chip("shot"));
    let action = app.handle_key(KeyCode::Enter, KeyModifiers::CONTROL);
    let Some(Action::ForceSend(payload)) = action else {
        panic!("chips alone must force-send, got {action:?}");
    };
    assert_eq!(payload.images, vec![chip("shot")]);
    assert!(app.pending_images.is_empty());
}

#[test]
fn ctrl_enter_with_empty_composer_flushes_the_queue() {
    let mut app = App::new();
    app.running = true;
    app.queued_steer.push(QueuedSteer::text("one"));
    assert_eq!(
        app.handle_key(KeyCode::Enter, KeyModifiers::CONTROL),
        Some(Action::ForceSend(QueuedSteer::text("")))
    );
    // Nothing queued and nothing drafted: a no-op, never an accidental submit.
    app.queued_steer.clear();
    assert_eq!(app.handle_key(KeyCode::Enter, KeyModifiers::CONTROL), None);
}

#[test]
fn up_takes_back_queued_messages_from_the_first_line() {
    let mut app = App::new();
    app.queued_steer = vec![QueuedSteer::text("one"), QueuedSteer::text("two")];
    assert_eq!(
        app.handle_key(KeyCode::Up, KeyModifiers::NONE),
        Some(Action::TakeBackQueued)
    );
}

#[test]
fn up_moves_the_cursor_first_when_not_on_the_first_line() {
    let mut app = App::new();
    app.queued_steer = vec![QueuedSteer::text("one")];
    app.composer.insert_str("a\nb"); // cursor rests on row 1
    assert_eq!(app.composer.cursor().0, 1);
    assert_eq!(app.handle_key(KeyCode::Up, KeyModifiers::NONE), None);
    assert_eq!(app.composer.cursor().0, 0, "first Up moves the cursor");
    // Now on the first line: the next Up takes the queue back.
    assert_eq!(
        app.handle_key(KeyCode::Up, KeyModifiers::NONE),
        Some(Action::TakeBackQueued)
    );
}

// ── Queue steering: mirror sync + take-back + strip ──────────────────────

#[test]
fn sync_steer_queue_echoes_delivered_messages_exactly_once() {
    let mut app = App::new();
    app.queued_steer = vec![QueuedSteer::text("one"), QueuedSteer::text("two")];
    // The engine drained "one" at a tool boundary: it is now delivered.
    assert!(app.sync_steer_queue(vec![snap("two")]));
    assert_eq!(app.queued_steer, vec![QueuedSteer::text("two")]);
    let echoes = user_echoes(&app);
    assert!(
        echoes.iter().any(|e| e.contains("one")),
        "delivered message echoed: {echoes:?}"
    );
    assert!(
        !echoes.iter().any(|e| e.contains("two")),
        "pending message not echoed yet: {echoes:?}"
    );
    // A second sync with the same snapshot is a no-op — never a double echo.
    assert!(!app.sync_steer_queue(vec![snap("two")]));
    assert_eq!(user_echoes(&app).len(), echoes.len());
}

/// protects: the delivery echo shows the pictures with the text — the same
/// `📷 image WxH` face as a submit, so the transcript never claims a message
/// the user can see had no screenshots. fails_when: the echo drops the chip
/// lines. no_claim: pixel content.
#[test]
fn sync_steer_queue_echoes_delivered_messages_with_their_pictures() {
    let mut app = App::new();
    app.queued_steer = vec![QueuedSteer {
        text: "看图".to_string(),
        images: vec![chip("shot")],
    }];
    assert!(app.sync_steer_queue(vec![]), "the message was delivered");
    let echoes = user_echoes(&app);
    assert!(
        echoes.iter().any(|e| e.contains("📷 image 10x20")),
        "the delivered echo must show the chip: {echoes:?}"
    );
}

#[test]
fn sync_steer_queue_adopts_engine_order() {
    let mut app = App::new();
    app.queued_steer = vec![QueuedSteer::text("one")];
    // Nothing delivered; the engine queue is the source of truth.
    assert!(app.sync_steer_queue(vec![snap("one"), snap("two")]));
    assert_eq!(
        app.queued_steer,
        vec![QueuedSteer::text("one"), QueuedSteer::text("two")]
    );
    assert!(
        user_echoes(&app).is_empty(),
        "nothing delivered, nothing echoed"
    );
}

#[test]
fn take_back_into_composer_restores_above_the_draft() {
    let mut app = App::new();
    app.composer.insert_str("draft");
    app.take_back_into_composer(vec!["one".to_string(), "two".to_string()]);
    assert_eq!(app.composer.text(), "one\ntwo\ndraft");
    assert!(
        app.queued_steer.is_empty(),
        "the mirror empties with the queue"
    );
    assert!(user_echoes(&app).is_empty(), "take-back never echoes");
}

/// protects: a take-back restores the whole draft — the queued texts above
/// the composer and the chips that rode them back on the row. A text-only
/// restore would leave the screenshots in limbo (the same silent-drop family
/// as session 20261207_3039458e). fails_when: the chips do not return or
/// the texts land in the wrong order. no_claim: the engine-side drain.
#[test]
fn take_back_queued_restores_text_and_chips() {
    let mut app = App::new();
    app.composer.insert_str("draft");
    app.pending_images.push(chip("since"));
    app.queued_steer = vec![
        QueuedSteer::text("one"),
        QueuedSteer {
            text: "two".to_string(),
            images: vec![chip("shot")],
        },
    ];
    app.take_back_queued();
    assert_eq!(app.composer.text(), "one\ntwo\ndraft");
    assert_eq!(
        app.pending_images,
        vec![chip("shot"), chip("since")],
        "the chips return ahead of anything pasted since"
    );
    assert!(
        app.queued_steer.is_empty(),
        "the mirror empties with the queue"
    );
    assert!(user_echoes(&app).is_empty(), "take-back never echoes");
}

#[test]
fn queued_strip_lines_bound_rows_and_mark_the_rest() {
    let mut app = App::new();
    app.queued_steer = (0..3).map(|i| QueuedSteer::text(format!("m{i}"))).collect();
    app.queued_cmds.push("/review".to_string());
    let rows = app.queued_strip_lines();
    assert_eq!(rows.len(), 3, "capped at three rows");
    assert!(rows[0].contains("queued -> m0"), "row: {}", rows[0]);
    assert!(rows[1].contains("queued -> m1"), "row: {}", rows[1]);
    assert!(rows[2].contains("+2 more"), "tail row: {}", rows[2]);
}

/// protects: the queued strip shows which queue items carry screenshots —
/// a chip count next to the text, so a queued picture is never invisible.
/// fails_when: the row shows the text alone. no_claim: the marker's glyphs.
#[test]
fn queued_strip_lines_mark_the_pictures() {
    let mut app = App::new();
    app.queued_steer = vec![QueuedSteer {
        text: "看图".to_string(),
        images: vec![chip("a"), chip("b")],
    }];
    let rows = app.queued_strip_lines();
    assert_eq!(rows.len(), 1);
    assert!(
        rows[0].contains("📷"),
        "the row must mark the two chips: {}",
        rows[0]
    );
}

#[test]
fn queued_strip_lines_mark_held_commands() {
    let mut app = App::new();
    app.queued_cmds.push("/review".to_string());
    let rows = app.queued_strip_lines();
    assert_eq!(rows.len(), 1);
    assert!(
        rows[0].contains("queued after turn -> /review"),
        "row: {}",
        rows[0]
    );
}

#[test]
fn queued_strip_lines_elide_long_first_lines() {
    let mut app = App::new();
    let long = "x".repeat(200);
    app.queued_steer.push(QueuedSteer::text(long));
    let rows = app.queued_strip_lines();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].ends_with("..."), "row: {}", rows[0]);
    assert!(rows[0].chars().count() <= 60 + " queued -> ".chars().count() + 3);
}

#[test]
fn queued_strip_is_empty_without_a_queue() {
    let app = App::new();
    assert!(app.queued_strip_lines().is_empty());
}

// ── Held commands: dedupe and one-run-per-flush ──────────────────────────

/// protects: a hammered `/` command is held once. Each held command replays
/// as its own turn at the end of the current one — an interactive one like
/// `/model` replays its whole pick + persisted switch — so a duplicate hold
/// would fire a second pick right after the first and flip-flop the switch
/// back. fails_when: the same command queued twice runs twice, or a
/// distinct command is refused. no_claim: what any command does when run.
#[test]
fn holding_the_same_command_twice_queues_it_once() {
    let mut app = App::new();
    assert!(
        app.hold_command("/model".to_string()),
        "the first hold lands"
    );
    assert!(
        !app.hold_command("/model".to_string()),
        "the impatient repeat is refused"
    );
    assert!(
        app.hold_command("/help".to_string()),
        "a different command still queues"
    );
    assert_eq!(
        app.queued_cmds,
        vec!["/model".to_string(), "/help".to_string()]
    );
}

/// protects: the idle-frame flush fires exactly one run per pass —
/// undelivered steering first (merged as one run), then the oldest held
/// command — and the rest stay queued for later idle frames. Firing the
/// whole held queue in one burst is what stacked two pick modals
/// back-to-back and double-wrote the model switch. fails_when: one call
/// drains the queue, order is wrong, or an empty queue reports a run.
/// no_claim: when the pump chooses to call again.
#[test]
fn take_next_queued_run_fires_one_ride_per_call_in_order() {
    let mut app = App::new();
    assert_eq!(
        app.take_next_queued_run(vec![]),
        None,
        "empty queue, no run"
    );
    app.hold_command("/model".to_string());
    app.hold_command("/review".to_string());
    assert_eq!(
        app.take_next_queued_run(vec![snap("hint one"), snap("hint two")]),
        Some(("hint one\nhint two".to_string(), vec![])),
        "undelivered steering rides first, merged as one run"
    );
    assert_eq!(
        app.take_next_queued_run(vec![]),
        Some(("/model".to_string(), vec![]))
    );
    assert_eq!(
        app.take_next_queued_run(vec![]),
        Some(("/review".to_string(), vec![])),
        "the second command waits its own pass"
    );
    assert_eq!(
        app.take_next_queued_run(vec![]),
        None,
        "the queue is drained"
    );
}

/// protects: the turn-end flush carries the queued screenshots into the run
/// it fires — a flush that sent text alone repeated the session
/// 20261207_3039458e bug one step later. fails_when: the merged run's image
/// list is empty or out of order. no_claim: the run's own send.
#[test]
fn take_next_queued_run_merges_the_queued_pictures() {
    let mut app = App::new();
    app.queued_steer = vec![
        QueuedSteer {
            text: "one".to_string(),
            images: vec![chip("a")],
        },
        QueuedSteer {
            text: "two".to_string(),
            images: vec![chip("b"), chip("c")],
        },
    ];
    let Some((text, images)) = app.take_next_queued_run(vec![snap("one"), snap("two")]) else {
        panic!("the queued steer must ride the flush");
    };
    assert_eq!(text, "one\ntwo");
    assert_eq!(
        images,
        vec![chip("a"), chip("b"), chip("c")],
        "every queued chip rides the flush run"
    );
    assert!(app.queued_steer.is_empty());
}

/// protects: the mid-turn lane claims one copy of a command input — a
/// hammered Enter must not spawn a second pick. fails_when: the repeat
/// claims a second slot. no_claim: what the lane does with the claim.
#[test]
fn the_mid_turn_lane_claims_one_copy_of_a_command() {
    let app = App::new();
    assert!(app.claim_mid_command("/model"), "first press claims");
    assert!(!app.claim_mid_command("/model"), "the repeat is refused");
    assert!(
        app.claim_mid_command("/lite"),
        "a different command is free"
    );
}
