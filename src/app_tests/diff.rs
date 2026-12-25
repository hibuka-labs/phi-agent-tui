//! Diff detail rendering for file tools.
//!
//! The wire face is `Edit` (mode: replace/write/patch) — the retired
//! `edit_file`/`write_file` pair folded into it. These tests pin the
//! dispatch against the face the model actually calls.

use super::super::*;
use super::common::*;
use phi_agent::SessionId;
use phi_tui::lines::{DiffLineKind, LineDetail, ToolState};

// ── Diff feature tests ──

/// protects: a targeted replace (`old_string`/`new_string`) attaches the
/// always-full diff block — an edit is a transformation and its evidence is
/// never previewed away. fails_when: the call renders as a bare row with no
/// hunk block (the 2026-12-25 regression: the dispatch still named the
/// retired `edit_file`).
#[test]
fn edit_replace_pair_produces_diff_detail() {
    let mut app = App::new();
    let args = serde_json::json!({
        "path": "src/main.rs",
        "mode": "replace",
        "old_string": "fn main() {\n    println!(\"hello\");\n}",
        "new_string": "fn main() {\n    println!(\"world\");\n}",
        "purpose": "greet the world",
    });
    app.handle_event(TuiEvent::Runtime(RuntimeEvent::ActionStarted {
        session_id: SessionId::new(1),
        tool_name: "Edit".to_string(),
        args_json: args.to_string(),
        agent_id: None,
        trace_id: None,
    }));

    // The tool line should have a Diff detail attached
    let tool_line = app.transcript.output.last().expect("tool line present");
    assert_eq!(tool_line.kind, LineKind::Tool);
    match &tool_line.detail {
        Some(LineDetail::Diff { path, hunks }) => {
            assert_eq!(path, "src/main.rs");
            assert!(!hunks.is_empty(), "should have diff hunks");
            // Should have a Del line and an Add line
            let all_lines: Vec<_> = hunks.iter().flat_map(|h| h.lines.iter()).collect();
            assert!(all_lines.iter().any(|l| l.kind == DiffLineKind::Del));
            assert!(all_lines.iter().any(|l| l.kind == DiffLineKind::Add));
        }
        other => panic!("expected LineDetail::Diff, got {other:?}"),
    }
}

/// protects: the batch `edits` shape (the same engine the tool's replace
/// mode accepts) tags each hunk with its `edit_index`, so the finish-side
/// renumbering can give every hunk its own real base line. fails_when:
/// hunks lose their index or collapse into one.
#[test]
fn edit_replace_batch_keeps_hunk_edit_indices() {
    let mut app = App::new();
    let args = serde_json::json!({
        "path": "src/lib.rs",
        "mode": "replace",
        "edits": [
            { "old_text": "old_fn()", "new_text": "new_fn()" },
            { "old_text": "old_const", "new_text": "new_const" }
        ]
    });
    app.handle_event(TuiEvent::Runtime(RuntimeEvent::ActionStarted {
        session_id: SessionId::new(1),
        tool_name: "Edit".to_string(),
        args_json: args.to_string(),
        agent_id: None,
        trace_id: None,
    }));

    let tool_line = app.transcript.output.last().expect("tool line present");
    match &tool_line.detail {
        Some(LineDetail::Diff { hunks, .. }) => {
            let indices: Vec<usize> = hunks.iter().map(|h| h.edit_index).collect();
            assert!(indices.contains(&0), "first edit tagged: {indices:?}");
            assert!(indices.contains(&1), "second edit tagged: {indices:?}");
        }
        other => panic!("expected LineDetail::Diff, got {other:?}"),
    }
}

/// protects: a create (`mode="write"`) folds the written content on the
/// preview ladder. It is NOT an all-Add diff — that rendering made a 10k-line
/// write a 10k-line wall of green `+`. fails_when: the create renders as a
/// diff wall or as no block at all.
#[test]
fn edit_write_create_folds_the_written_content() {
    let mut app = App::new();
    let args = serde_json::json!({
        "path": "src/new.rs",
        "mode": "write",
        "content": "fn hello() {\n    println!(\"hi\");\n}\n",
        "purpose": "add the new module",
    });
    app.handle_event(TuiEvent::Runtime(RuntimeEvent::ActionStarted {
        session_id: SessionId::new(1),
        tool_name: "Edit".to_string(),
        args_json: args.to_string(),
        agent_id: None,
        trace_id: None,
    }));

    let tool_line = app.transcript.output.last().expect("tool line present");
    match &tool_line.detail {
        Some(LineDetail::Folded {
            raw, line_count, ..
        }) => {
            assert_eq!(raw, "fn hello() {\n    println!(\"hi\");\n}\n");
            assert_eq!(*line_count, 3);
        }
        other => panic!("expected LineDetail::Folded, got {other:?}"),
    }
}

/// protects: an overwrite *is* a transformation, so once the tool reports
/// the old content the staged written-content block is swapped for a real
/// old→new diff — the same always-full evidence treatment a replace gets.
/// fails_when: the swap never fires, or the row loses its settled state.
#[test]
fn edit_write_overwrite_becomes_a_real_diff() {
    let mut app = App::new();
    let args = serde_json::json!({
        "path": "src/new.rs",
        "mode": "write",
        "content": "fn hello() {\n    println!(\"bye\");\n}\n",
        "purpose": "flip the greeting",
    });
    app.handle_event(TuiEvent::Runtime(RuntimeEvent::ActionStarted {
        session_id: SessionId::new(1),
        tool_name: "Edit".to_string(),
        args_json: args.to_string(),
        agent_id: None,
        trace_id: None,
    }));
    // Pre-swap: folded content.
    assert!(matches!(
        app.transcript.output.last().unwrap().detail,
        Some(LineDetail::Folded { .. })
    ));

    app.handle_event(TuiEvent::Runtime(RuntimeEvent::ActionFinished {
        session_id: SessionId::new(1),
        tool_name: "Edit".to_string(),
        summary: "Wrote src/new.rs (3 lines).".to_string(),
        agent_id: None,
        trace_id: None,
        denied: false,
        details: Some(serde_json::json!({
            "write_mode": "overwrite",
            "old_content": "fn hello() {\n    println!(\"hi\");\n}\n",
        })),
    }));

    let tool_line = app
        .transcript
        .output
        .iter()
        .find(|l| l.kind == LineKind::Tool)
        .expect("tool line present");
    match &tool_line.detail {
        Some(LineDetail::Diff { hunks, .. }) => {
            let all: Vec<_> = hunks.iter().flat_map(|h| h.lines.iter()).collect();
            assert!(all.iter().any(|l| l.kind == DiffLineKind::Del));
            assert!(all.iter().any(|l| l.kind == DiffLineKind::Add));
        }
        other => panic!("expected LineDetail::Diff after overwrite, got {other:?}"),
    }
    // Settled in place — the marker slot is redrawn from this.
    assert_eq!(tool_line.tool_state, Some(ToolState::Done));
}

/// protects: non-file tools stay payload-free. fails_when: a `Read` call
/// grows a structured block.
#[test]
fn non_file_tool_has_no_detail() {
    let mut app = App::new();
    app.handle_event(TuiEvent::Runtime(tool_started("Read")));
    let tool_line = app.transcript.output.last().expect("tool line present");
    assert!(
        tool_line.detail.is_none(),
        "non-file tools should have no detail"
    );
}

/// protects: the call row names the tool the model called (`Edit`), not a
/// retired face name. fails_when: the transcript spells `edit_file`.
#[test]
fn edit_call_row_names_the_tool() {
    let mut app = App::new();
    let args = serde_json::json!({
        "path": "src/lib.rs",
        "mode": "replace",
        "old_string": "old_fn()",
        "new_string": "new_fn()",
    });
    app.handle_event(TuiEvent::Runtime(RuntimeEvent::ActionStarted {
        session_id: SessionId::new(1),
        tool_name: "Edit".to_string(),
        args_json: args.to_string(),
        agent_id: None,
        trace_id: None,
    }));

    let texts: Vec<&str> = app
        .transcript
        .output
        .iter()
        .map(|l| l.text.as_str())
        .collect();
    assert!(texts[0].contains("Edit"));
}

/// protects: the finish-side swap replaces the snippet diff with a full-file
/// diff (context 3, true old/new numbers) when the tool reports both
/// contents — grey context rows land and the `edit_lines` offset hack stays
/// out of their way. fails_when: context rows are missing, numbers are
/// offset twice, or old/new diverge wrongly after a size-changing edit.
#[test]
fn replace_finish_swaps_in_the_full_file_diff_with_context() {
    let mut app = App::new();
    let args = serde_json::json!({
        "path": "x.py",
        "mode": "replace",
        "old_string": "c",
        "new_string": "C\nC2",
        "purpose": "expand c",
    });
    app.handle_event(TuiEvent::Runtime(RuntimeEvent::ActionStarted {
        session_id: SessionId::new(1),
        tool_name: "Edit".to_string(),
        args_json: args.to_string(),
        agent_id: None,
        trace_id: None,
    }));
    app.handle_event(TuiEvent::Runtime(RuntimeEvent::ActionFinished {
        session_id: SessionId::new(1),
        tool_name: "Edit".to_string(),
        summary: "Successfully applied 1 edit(s) to x.py.".to_string(),
        agent_id: None,
        trace_id: None,
        denied: false,
        details: Some(serde_json::json!({
            "edit_lines": [3],
            "old_content": "a\nb\nc\nd\ne\n",
            "new_content": "a\nb\nC\nC2\nd\ne\n",
        })),
    }));

    let tool_line = app
        .transcript
        .output
        .iter()
        .find(|l| l.kind == LineKind::Tool)
        .expect("tool line present");
    match &tool_line.detail {
        Some(LineDetail::Diff { hunks, .. }) => {
            let rows: Vec<_> = hunks.iter().flat_map(|h| &h.lines).collect();
            let find = |t: &str| {
                rows.iter()
                    .find(|l| l.text == t)
                    .unwrap_or_else(|| panic!("line {t:?} missing from the diff"))
            };
            // Context rows around the change survive the swap…
            let a = find("a");
            assert_eq!(
                (a.old_line, a.new_line),
                (Some(1), Some(1)),
                "…with real numbers (no edit_lines double offset)"
            );
            // …and old/new diverge past the 1→2-line insert.
            let d = find("d");
            assert_eq!((d.old_line, d.new_line), (Some(4), Some(5)));
            assert_eq!(find("c").kind, DiffLineKind::Del);
            assert_eq!(find("C2").kind, DiffLineKind::Add);
        }
        other => panic!("expected the full-file LineDetail::Diff, got {other:?}"),
    }
}

/// protects: swapped diff rows carry syntax tokens — the whole-document
/// highlight mapped per line, so cross-line strings/comments stay right.
/// fails_when: rows come back untinted or a `let` is not tagged Storage.
#[test]
fn swapped_diff_rows_carry_syntax_tokens() {
    use phi_tui::lines::TokenKind;
    let mut app = App::new();
    let args = serde_json::json!({
        "path": "a.rs",
        "mode": "replace",
        "old_string": "    let x = 1;",
        "new_string": "    let x = 2;",
    });
    app.handle_event(TuiEvent::Runtime(RuntimeEvent::ActionStarted {
        session_id: SessionId::new(1),
        tool_name: "Edit".to_string(),
        args_json: args.to_string(),
        agent_id: None,
        trace_id: None,
    }));
    app.handle_event(TuiEvent::Runtime(RuntimeEvent::ActionFinished {
        session_id: SessionId::new(1),
        tool_name: "Edit".to_string(),
        summary: "Successfully applied 1 edit(s) to a.rs.".to_string(),
        agent_id: None,
        trace_id: None,
        denied: false,
        details: Some(serde_json::json!({
            "edit_lines": [2],
            "old_content": "fn a() {\n    let x = 1;\n}\n",
            "new_content": "fn a() {\n    let x = 2;\n}\n",
        })),
    }));

    let tool_line = app
        .transcript
        .output
        .iter()
        .find(|l| l.kind == LineKind::Tool)
        .expect("tool line present");
    let Some(LineDetail::Diff { hunks, .. }) = &tool_line.detail else {
        panic!("expected a full-file diff");
    };
    let rows: Vec<_> = hunks.iter().flat_map(|h| &h.lines).collect();
    let add = rows
        .iter()
        .find(|l| l.kind == DiffLineKind::Add)
        .expect("add row");
    let token_at = |needle: &str| {
        let pos = add.text.find(needle).unwrap();
        add.tokens
            .iter()
            .find(|(r, _)| r.contains(&pos))
            .map(|(_, k)| *k)
    };
    assert_eq!(
        token_at("let"),
        Some(TokenKind::Storage),
        "{:?}",
        add.tokens
    );
    assert_eq!(token_at("2"), Some(TokenKind::Number), "{:?}", add.tokens);
}
