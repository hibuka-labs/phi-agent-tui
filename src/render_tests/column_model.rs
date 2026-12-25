//! The transcript column model (notes/spec-transcript-columns.md).
//!
//! One text column at display col 2; markers live in the 2-wide slot before
//! it. Tool names, comment text, thinking summaries and captions all start on
//! that column, so the left edge stops stepping in and out.

use super::super::*;
use crate::app::TuiEvent;
use phi_agent::{RuntimeEvent, SessionId};
use phi_tui::lines::OutputLine;

/// Display column where `name` starts. Measured on rendered-buffer text
/// (`buffer_to_text` walks the grid in strict unicode-width steps), so the
/// measure is strict width too — the policy budget would double-count the
/// pad cell the painter leaves beside a budgeted glyph.
fn col_of(row: &str, name: &str) -> usize {
    let idx = row
        .find(name)
        .unwrap_or_else(|| panic!("{name:?} not in row {row:?}"));
    use unicode_width::UnicodeWidthStr;
    row[..idx].width()
}

fn finished_tool_app(tool: &str, args: serde_json::Value, denied: bool) -> App {
    let mut app = App::new();
    app.handle_event(TuiEvent::Runtime(RuntimeEvent::ActionStarted {
        session_id: SessionId::new(1),
        tool_name: tool.to_string(),
        args_json: args.to_string(),
        agent_id: None,
        trace_id: None,
    }));
    app.handle_event(TuiEvent::Runtime(RuntimeEvent::ActionFinished {
        session_id: SessionId::new(1),
        tool_name: tool.to_string(),
        summary: String::new(),
        denied,
        details: None,
        agent_id: None,
        trace_id: None,
    }));
    app
}

/// protects: the state dot's 2-wide slot is the marker column and the tool
/// name starts at col 2 — the same column comment text lands on. The name is
/// glued in the row text (`●Read`) because the dot's slot already carries the
/// gap: a latin font draws the dot 1-wide and the spare cell reads as the
/// space, a CJK font draws it 2-wide. fails_when: a space rides between the
/// glyph and the name (name slides to col 3).
#[test]
fn tool_name_starts_at_the_text_column() {
    let mut app = finished_tool_app("Read", serde_json::json!({"path": "src/lib.rs"}), false);
    let text = snapshot_text(&mut app, 100, 12);
    let row = text
        .lines()
        .find(|r| r.contains("lib.rs"))
        .unwrap_or_else(|| panic!("tool row missing:\n{text}"));
    assert_eq!(col_of(row, "Read"), 2, "name off the text column: {row:?}");
}

/// protects: a 1-wide state glyph (`x`) pads its slot so the name stays on
/// the text column — the slot is a fixed 2, not "glyph + whatever".
/// fails_when: the name rides at col 1 under `x`.
#[test]
fn denied_glyph_keeps_the_name_at_the_text_column() {
    let mut app = finished_tool_app("Shell", serde_json::json!({"command": "rm -rf /"}), true);
    let text = snapshot_text(&mut app, 100, 12);
    let row = text
        .lines()
        .find(|r| r.contains("rm -rf"))
        .unwrap_or_else(|| panic!("tool row missing:\n{text}"));
    assert_eq!(col_of(row, "Shell"), 2, "name off the text column: {row:?}");
}

/// protects: the live spinner — a 1-wide braille frame patched over the row
/// head every frame — keeps the marker slot's pad, so the name rides the text
/// column while the row animates (the patch must repaint the slot, not the
/// bare frame). fails_when: the spinner glues onto the tool name.
#[test]
fn running_spinner_keeps_the_name_at_the_text_column() {
    let mut app = App::new();
    app.handle_event(TuiEvent::Runtime(RuntimeEvent::ActionStarted {
        session_id: SessionId::new(1),
        tool_name: "Shell".to_string(),
        args_json: serde_json::json!({"command": "sleep 1"}).to_string(),
        agent_id: None,
        trace_id: None,
    }));
    let text = snapshot_text(&mut app, 100, 12);
    let row = text
        .lines()
        .find(|r| r.contains("sleep 1"))
        .unwrap_or_else(|| panic!("running row missing:\n{text}"));
    assert_eq!(
        col_of(row, "Shell"),
        2,
        "spinner glues the name off the text column: {row:?}"
    );
}

/// protects: a model comment wears ONE white dot at the block head and its
/// text starts on the text column; soft-wrap continuations and further
/// paragraphs of the same message hang at col 2 with no more dots
/// (CC's one-dots-per-message look). fails_when: the dot is missing, repeats
/// per wrapped row, or continuation text sits off col 2.
#[test]
fn comment_block_wears_one_white_dot_at_the_text_column() {
    let mut app = App::new();
    app.transcript.push(OutputLine {
        spans: None,
        original: None,
        detail: None,
        text: "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau\n\nsecond paragraph tail"
            .into(),
        kind: LineKind::Normal,
        tool_state: None,
        process: false,
    });
    let text = snapshot_text(&mut app, 50, 24);
    let rows: Vec<&str> = text.lines().collect();
    let first = rows
        .iter()
        .position(|r| r.contains("alpha"))
        .unwrap_or_else(|| panic!("comment head missing:\n{text}"));
    let last = rows
        .iter()
        .rposition(|r| r.contains("tail"))
        .unwrap_or_else(|| panic!("comment tail missing:\n{text}"));
    let block = &rows[first..=last];
    assert!(
        block[0].starts_with('●'),
        "comment head must wear the dot: {:?}",
        block[0]
    );
    assert_eq!(
        col_of(block[0], "alpha"),
        2,
        "comment text off the text column: {:?}",
        block[0]
    );
    let dots = block.iter().filter(|r| r.starts_with('●')).count();
    assert_eq!(dots, 1, "exactly one dot per comment block:\n{text}");
    for row in &block[1..] {
        // The markdown paragraph spacer is a blank row (its trailing indent
        // is trimmed off the snapshot text).
        if row.is_empty() {
            continue;
        }
        assert!(
            row.starts_with("  "),
            "continuation off the text column: {row:?}"
        );
    }
}

fn thought_app() -> App {
    let mut app = App::new();
    let raw = "line one\nline two\nline three\nline four\nline five";
    app.transcript.push(OutputLine {
        spans: None,
        original: None,
        detail: Some(phi_tui::lines::LineDetail::Folded {
            raw: raw.to_string(),
            line_count: 5,
            char_count: raw.chars().count(),
            duration_secs: Some(47),
            meta_head: phi_tui::lines::MetaHead::None,
        }),
        text: "line one".into(),
        kind: LineKind::Thought,
        tool_state: None,
        process: false,
    });
    app
}

/// protects: the folded thinking summary starts on the text column (col 2),
/// where the comment/tool text starts — not at the marker column.
/// fails_when: the summary row hangs at col 0.
#[test]
fn thinking_summary_sits_at_the_text_column() {
    let mut app = thought_app();
    let text = snapshot_text(&mut app, 80, 24);
    let row = text
        .lines()
        .find(|r| r.contains("thinking - line one"))
        .unwrap_or_else(|| panic!("summary missing:\n{text}"));
    assert_eq!(
        col_of(row, "thinking -"),
        2,
        "summary off the text column: {row:?}"
    );
}

/// protects: an expanded thought replaces the summary in place — its rows
/// land on the same column the summary sat on. fails_when: expansion drops
/// the text to col 0.
#[test]
fn expanded_thought_sits_at_the_text_column() {
    let mut app = thought_app();
    app.show_thoughts = true;
    let text = snapshot_text(&mut app, 80, 24);
    let row = text
        .lines()
        .find(|r| r.contains("line three"))
        .unwrap_or_else(|| panic!("expanded row missing:\n{text}"));
    assert_eq!(
        col_of(row, "line three"),
        2,
        "expanded thought off the text column: {row:?}"
    );
}
