use super::{
    LineDetail, build_tool_detail, rewritten_shell_invocation, strip_rtk_note, tool_invocation_text,
};

/// protects: the trailing `[rtk] original -> rewritten` note is split off
/// the result body. fails_when: the note survives in the body, or the
/// rewritten side is wrong.
#[test]
fn a_trailing_note_is_split_off() {
    let (rewritten, body) = strip_rtk_note(
        "out\n[rtk] cat log.txt -> rtk read log.txt",
        r#"{"command":"cat log.txt"}"#,
    )
    .expect("note");
    assert_eq!(rewritten, "rtk read log.txt");
    assert_eq!(body, "out");
}

/// protects: the split anchors on the call's own command, so an original
/// containing ` -> ` (which `rtk` does not prefix-copy — `cat` became
/// `read`) is not mis-split. fails_when: a naive left/right arrow scan.
#[test]
fn an_arrow_in_the_original_does_not_confuse_the_split() {
    let (rewritten, _) = strip_rtk_note(
        "body\n[rtk] echo a -> b -> rtk echo a -> b",
        r#"{"command":"echo a -> b"}"#,
    )
    .expect("note");
    assert_eq!(rewritten, "rtk echo a -> b");
}

/// protects: a note that is the whole result leaves an empty body.
#[test]
fn a_lone_note_leaves_an_empty_body() {
    let (rewritten, body) = strip_rtk_note(
        "[rtk] cat log.txt -> rtk read log.txt",
        r#"{"command":"cat log.txt"}"#,
    )
    .expect("note");
    assert_eq!(rewritten, "rtk read log.txt");
    assert_eq!(body, "");
}

/// protects: a result with no note is untouched — the common case where
/// rtk did not rewrite. fails_when: ordinary output is mistaken for a note.
#[test]
fn a_plain_result_has_no_note() {
    let args = r#"{"command":"cat log.txt"}"#;
    assert!(strip_rtk_note("just some output\nmore output", args).is_none());
    assert!(strip_rtk_note("[rtk] no arrow here", args).is_none());
    // A note for a different command (not this call's) is not taken.
    assert!(strip_rtk_note("[rtk] other cmd -> rtk other cmd", args).is_none());
}

/// protects: the invocation row is redrawn from the rewritten command,
/// keeping the `* Shell  …` shape the call start produced.
/// fails_when: the row keeps the original command or loses the tool name.
#[test]
fn the_row_shows_the_rewritten_command() {
    let (text, _detail) = rewritten_shell_invocation(
        r#"{"command":"cat log.txt"}"#,
        "rtk read log.txt",
        "", // root agent: `agent_prefix(None)`
        80,
        std::path::Path::new("/tmp"),
    )
    .expect("redrawn");
    assert_eq!(text, "* Shell  rtk read log.txt");
}

/// protects: a non-shell payload is not redrawn. fails_when: a missing
/// `command` is treated as a rewriteable call.
#[test]
fn a_payload_without_a_command_is_not_redrawn() {
    assert!(
        rewritten_shell_invocation(
            r#"{"path":"/a/b"}"#,
            "rtk ls",
            "",
            80,
            std::path::Path::new("/tmp"),
        )
        .is_none()
    );
}

/// protects: the merged `Agent` spawn keeps the compact row and the
/// folded task brief the old `SpawnAgent` had — and on 2026-12-25 gained
/// the Shell row's two courtesies: the head rides WHOLE (the row face
/// elides to the row budget, no 56-col pre-cap) and the purpose lands as
/// the `  purpose …` tail the caption row splits off. fails_when=`Agent`
/// falls through to the generic JSON dump, or the row shows a bare
/// 56-col gist with the purpose dropped.
#[test]
fn agent_spawn_rides_the_shell_row_budget_and_purpose_caption() {
    let long_head = "Investigate module boundaries across every crate in the workspace and report the seams you find";
    let args = format!(
        r#"{{"action":"spawn","purpose":"probe the seams","task_name":"slice_1","task":"{long_head}\nand report"}}"#
    );
    let text = tool_invocation_text("Agent", &args, "", 120, std::path::Path::new("/tmp"));
    assert!(
        text.starts_with("Agent  slice_1 - Investigate module boundaries"),
        "{text}"
    );
    // Shell-like length: the head is not pre-cut at the old 56-col gist.
    assert!(
        text.contains("the seams you find"),
        "the head rides whole past 56 cols: {text}"
    );
    // The purpose rides the tail contract (split_purpose_tail's shape).
    assert!(
        text.contains("  purpose probe the seams"),
        "the purpose must ride the tail: {text}"
    );
    let detail = build_tool_detail("Agent", &args, &text).expect("folded brief");
    assert!(matches!(detail, LineDetail::Folded { .. }), "{detail:?}");

    // A non-spawn Agent action keeps the generic rendering (no brief fold).
    let list = r#"{"action":"list"}"#;
    assert!(build_tool_detail("Agent", list, "Agent list").is_none());
}
