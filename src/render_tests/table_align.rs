//! Table alignment under the policy-width paint (session 20261225_83f75a6f).
//!
//! The incident: a markdown table whose cells held East-Asian-Ambiguous
//! glyphs (curly quotes via smart punctuation, `→`) zigzagged its column
//! separators row to row — the rows were laid out in `phi_tui::width` columns
//! but painted at strict `unicode-width`, so each ambiguous glyph slid the
//! rest of its row one column left. The paint is policy-width now
//! (`phi_tui::paint`); this keeps it that way end to end.

use super::super::*;
use phi_tui::lines::OutputLine;

/// The incident's table shape: quotes (straight in the source, curly after
/// smart punctuation) and arrows before/after CJK text, in the same columns.
const TABLE: &str = "\
| # | 问题 | 位置 | 状态 |
|---|---|---|---|
| 1 | 工具描述仍指引模型调用 `search`，但 `search` 已于 2026-12-20 撤下 | `src/tools/repomap.rs:36-37` vs `src/agent/faces/mod.rs:59-61` | 已确认 |
| 2 | code-intel README 陈旧：说 \"Rust + 6 more\"（实为 10）、说 | `code-intel/README.md:20-21` | 已确认 |
| 3 | 诊断探针只挂 EditTool → `code_cell`，\"隐藏代码检查\"有漏洞 | `phi-agent/src/agent/builder.rs:275-278` | 已确认 |
| 8 | `Composer::visual_height` 用严格 `unicode-width` → CJK | `render/mod.rs:50-52` | 已确认 |
";

#[test]
fn markdown_table_column_separators_stay_on_their_grid_column() {
    let (width, height) = (150u16, 50u16);
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut app = App::new();
    app.transcript.push(OutputLine {
        spans: None,
        original: None,
        detail: None,
        text: TABLE.into(),
        kind: LineKind::Normal,
        tool_state: None,
        process: false,
    });
    terminal.draw(|f| draw(f, &mut app)).unwrap();
    let buf = terminal.backend().buffer().clone();

    // The box frame: per separator slot (left border, inner joints, right
    // border) every row must place it on ONE column.
    let mut per_slot: Vec<Vec<u16>> = Vec::new();
    let mut rows = 0;
    for y in 0..height {
        let xs: Vec<u16> = (0..width)
            .filter(|&x| buf[(x, y)].symbol() == "│")
            .collect();
        if xs.is_empty() {
            continue;
        }
        rows += 1;
        for (slot, x) in xs.into_iter().enumerate() {
            if per_slot.len() <= slot {
                per_slot.push(Vec::new());
            }
            per_slot[slot].push(x);
        }
    }
    assert!(rows >= 5, "the table box must paint (rows={rows})");
    assert!(
        per_slot.len() >= 4,
        "expected the box frame (slots={})",
        per_slot.len()
    );
    for (slot, xs) in per_slot.iter().enumerate() {
        let first = xs[0];
        assert!(
            xs.iter().all(|x| *x == first),
            "separator slot {slot} zigzags across rows: {xs:?}"
        );
    }
}
