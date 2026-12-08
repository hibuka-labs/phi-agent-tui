//! Post-render mouse hit-testing: which rows a press can anchor on.
//!
//! The paint tests prove the highlight geometry; these prove the hit-map —
//! that a press on real (committed) content always yields a `CharPoint`, and
//! that a drag which starts on blank chrome can still select the content it
//! runs over. See `notes/spec-tui-mouse-char-select.md`.

use super::super::*;
use crate::app::TuiEvent;
use crossterm::event::{MouseButton, MouseEventKind};
use phi_agent::{RuntimeEvent, SessionId};
use phi_tui::lines::OutputLine;

fn push_line(app: &mut App, text: &str) {
    app.transcript.push(OutputLine {
        spans: None,
        original: None,
        detail: None,
        text: text.into(),
        kind: LineKind::Normal,
        tool_state: None,
        process: false,
    });
}

fn push_user(app: &mut App, text: &str) {
    app.transcript.push(OutputLine {
        spans: None,
        original: None,
        detail: None,
        text: text.into(),
        kind: LineKind::User,
        tool_state: None,
        process: false,
    });
}

/// The buffer row whose cells contain `needle`, as (y, x0).
fn row_of(buf: &Buffer, width: usize, needle: &str) -> Option<(usize, usize)> {
    for y in 0..buf.area.height as usize {
        let mut row = String::new();
        let mut col_of_byte: Vec<usize> = Vec::new();
        let mut x = 0usize;
        while x < width {
            let sym = buf.content()[y * width + x].symbol();
            for _ in 0..sym.len() {
                col_of_byte.push(x);
            }
            row.push_str(sym);
            x += sym.width().max(1);
        }
        if let Some(byte) = row.find(needle) {
            return Some((y, col_of_byte[byte]));
        }
    }
    None
}

/// protects: a press on the tail of a committed markdown answer (the model's
/// closing block, a fenced code block among it) anchors a selection and the
/// drag covers the text it crosses. fails_when: the closing rows of the last
/// reply cannot be selected at all (session 20261202_02e906af — the answer the
/// user most wants to copy). no_claim: the copy's seam joins (the paint tests).
#[test]
fn drag_over_last_reply_rows_selects_the_conclusion() {
    let backend = TestBackend::new(120, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut app = App::new();
    for i in 0..40 {
        push_line(&mut app, &format!("filler line {i}"));
    }
    push_user(&mut app, "prompt 是什么");
    push_line(
        &mut app,
        "prompt 如下，直接复制：\n\n```markdown\n# 任务：给 phimint 增加 headless 模式\n\n目标用法：\n\n```bash\nprintf \"%s\" \"$INSTRUCTION\" | phimint run --workspace /app\n```\n\n完成后汇报。\n```",
    );
    terminal.draw(|f| draw(f, &mut app)).unwrap();

    let buf = terminal.backend().buffer().clone();
    let (y_top, x_top) =
        row_of(&buf, 120, "prompt 如下，直接复制").expect("conclusion head on screen");
    let (y_bot, x_bot) = row_of(&buf, 120, "printf").expect("code block on screen");

    app.handle_mouse(
        MouseEventKind::Down(MouseButton::Left),
        x_top as u16,
        y_top as u16,
        120,
        30,
    );
    app.handle_mouse(
        MouseEventKind::Drag(MouseButton::Left),
        (x_bot + 6) as u16,
        y_bot as u16,
        120,
        30,
    );
    assert!(
        app.selection_text().contains("printf"),
        "the drag must cover the conclusion's code block, got {:?}",
        app.selection_text()
    );

    // The highlight must actually paint on the conclusion's rows — a
    // selection the user cannot see is a selection they report as broken.
    terminal.draw(|f| draw(f, &mut app)).unwrap();
    let sel_bg = app.theme().selection_bg;
    let buf = terminal.backend().buffer().clone();
    for (needle, label) in [
        ("prompt 如下，直接复制", "head row"),
        ("printf", "code row"),
    ] {
        let (y, x0) = row_of(&buf, 120, needle).expect("row on screen");
        let hit = (0..120).any(|cx| buf.content()[y * 120 + cx].style().bg == Some(sel_bg));
        assert!(
            hit,
            "no selection bg painted on the {label} (y={y}, x0={x0})"
        );
        assert_eq!(
            buf.content()[y * 120 + x0].style().bg,
            Some(sel_bg),
            "the needle's first cell must carry the highlight on the {label}"
        );
    }
}

/// protects: a press on a blank spacer row (the chrome between message blocks)
/// followed by a drag over content still selects the content — the anchor
/// forms at the first content cell the drag reaches. fails_when: the press on
/// blank silently cancels the gesture and no drag can ever select again
/// (session 20261202_02e906af — "点击空格的地方，往上拖拉，也选择不了").
/// no_claim: what a press-only click on blank does to an existing selection.
#[test]
fn drag_from_blank_spacer_up_into_content_selects() {
    let backend = TestBackend::new(120, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut app = App::new();
    // User and Normal alternate: every Normal line opens a block (spacer row).
    push_user(&mut app, "first question");
    push_line(&mut app, "alpha reply line");
    push_user(&mut app, "second question");
    push_line(&mut app, "beta reply line");
    terminal.draw(|f| draw(f, &mut app)).unwrap();

    let buf = terminal.backend().buffer().clone();
    let (y_alpha, x_alpha) = row_of(&buf, 120, "alpha reply line").expect("alpha on screen");
    let (y_beta, _) = row_of(&buf, 120, "beta reply line").expect("beta on screen");
    // The block spacer sits on the row just above the second reply — blank
    // chrome between message blocks. Press there, drag up over the first reply.
    let y_blank = y_beta.saturating_sub(1);
    assert_ne!(
        y_blank, y_alpha,
        "the press row must be blank chrome, not the content row"
    );

    app.handle_mouse(
        MouseEventKind::Down(MouseButton::Left),
        2,
        y_blank as u16,
        120,
        30,
    );
    app.handle_mouse(
        MouseEventKind::Drag(MouseButton::Left),
        x_alpha as u16,
        y_alpha as u16,
        120,
        30,
    );
    assert!(
        app.selection_text().contains("alpha reply line"),
        "drag up from blank must select the content it crossed, got {:?}",
        app.selection_text()
    );
}

/// protects: the same gesture from the empty region under a short transcript
/// (the pane's blank tail, where the content ends mid-pane) selects the
/// content above. fails_when: only blank-tailed panes kill the drag — the
/// press lands past the last row and the whole gesture dies.
#[test]
fn drag_from_pane_tail_up_into_content_selects() {
    let backend = TestBackend::new(120, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut app = App::new();
    push_line(&mut app, "the only content line");
    terminal.draw(|f| draw(f, &mut app)).unwrap();

    let buf = terminal.backend().buffer().clone();
    let (y_line, x_line) = row_of(&buf, 120, "the only content line").expect("content on screen");
    let out = app.output_area.expect("output area recorded");
    let y_blank = usize::from(out.1 + out.3 - 1); // last pane row
    assert!(y_blank > y_line, "content must end before the pane tail");

    app.handle_mouse(
        MouseEventKind::Down(MouseButton::Left),
        2,
        y_blank as u16,
        120,
        30,
    );
    app.handle_mouse(
        MouseEventKind::Drag(MouseButton::Left),
        x_line as u16,
        y_line as u16,
        120,
        30,
    );
    assert!(
        app.selection_text().contains("the only content"),
        "drag up from the blank pane tail must select the content, got {:?}",
        app.selection_text()
    );
}

/// protects: the gesture the last reply invites — press just below it (the
/// gap/status rows under the transcript) and drag up over the conclusion —
/// selects the conclusion. fails_when: the press under the pane cancels the
/// drag and the answer the user most wants to grab cannot be selected at all
/// (session 20261202_02e906af). no_claim: what a press-only click under the
/// pane does to an existing selection (it dismisses — the menu tests pin it).
#[test]
fn press_below_the_pane_and_drag_up_selects_the_conclusion() {
    let backend = TestBackend::new(120, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut app = App::new();
    for i in 0..40 {
        push_line(&mut app, &format!("filler line {i}"));
    }
    push_line(
        &mut app,
        "conclusion: the model's closing words sit at the flow end",
    );
    terminal.draw(|f| draw(f, &mut app)).unwrap();

    let buf = terminal.backend().buffer().clone();
    let (y_concl, x_concl) =
        row_of(&buf, 120, "conclusion: the model").expect("conclusion on screen");
    let out = app.output_area.expect("output area recorded");
    let y_below = out.1 + out.3; // the gap row right under the pane

    app.handle_mouse(MouseEventKind::Down(MouseButton::Left), 2, y_below, 120, 30);
    app.handle_mouse(
        MouseEventKind::Drag(MouseButton::Left),
        x_concl as u16,
        y_concl as u16,
        120,
        30,
    );
    assert!(
        app.selection_text().contains("closing words"),
        "press under the pane + drag up must select the conclusion, got {:?}",
        app.selection_text()
    );
}

/// protects: a wheel tick that coalesces into the same input batch as the
/// press cannot shift what the press selects — the tick has not been drawn
/// yet, so the press's coordinates still describe the PREVIOUS frame
/// (session 20261207_f6bb43d3: selecting "质量门禁" copied "单文件不", the
/// next bullet at the same columns). fails_when: the hit test reads the
/// already-scrolled viewport and anchors one row below the clicked text —
/// the "拷出来是下一行的内容" incident class. no_claim: which rows the
/// viewport lands on once the batch's draw runs.
#[test]
fn wheel_tick_in_the_press_batch_does_not_shift_the_selection() {
    let backend = TestBackend::new(120, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut app = App::new();
    for i in 0..40 {
        push_line(&mut app, &format!("filler line {i}"));
    }
    push_line(&mut app, "5. 工程纪律");
    push_line(
        &mut app,
        "- 质量门禁：`cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`，CI 同口径。",
    );
    push_line(
        &mut app,
        "- **单文件不超过 1000 行**（含测试），按职责拆分，不按数字硬切。",
    );
    terminal.draw(|f| draw(f, &mut app)).unwrap();
    // The reader sits one row up from the tail (a wheel tick landed just
    // before the press) — a scroll_down has exactly one row of travel.
    assert!(
        app.scroll_wheel_up(),
        "history view: one row of scroll travel"
    );
    terminal.draw(|f| draw(f, &mut app)).unwrap();

    let buf = terminal.backend().buffer().clone();
    let (y, x) = row_of(&buf, 120, "质量门禁").expect("phrase on screen");

    // ONE input batch, no draw in between — how drain_input dispatches: the
    // inertial tail's last tick queues up with the press and the drag.
    assert!(
        app.scroll_wheel_down(),
        "the coalesced tick has room to move"
    );
    app.handle_mouse(
        MouseEventKind::Down(MouseButton::Left),
        x as u16,
        y as u16,
        120,
        30,
    );
    app.handle_mouse(
        MouseEventKind::Drag(MouseButton::Left),
        (x + 7) as u16,
        y as u16,
        120,
        30,
    );
    app.handle_mouse(
        MouseEventKind::Up(MouseButton::Left),
        x as u16,
        y as u16,
        120,
        30,
    );
    assert_eq!(
        app.selection_text(),
        "质量门禁",
        "a coalesced wheel tick must not move the press off the clicked text"
    );
}

/// protects: an in-flight answer is selectable as it streams — the conclusion
/// is the newest text, the exact moment the user reaches for it — and a copy
/// spanning a soft wrap rejoins without a fabricated break. fails_when: the
/// streaming tail refuses the press (the row has no output line) or the copy
/// splits mid-sentence at every wrap. no_claim: what the tail's text ends up
/// being once committed (the transcript owns that).
#[test]
fn streaming_tail_is_selectable_and_copy_rejoins_the_wrap() {
    let backend = TestBackend::new(40, 20);
    let mut terminal = Terminal::new(backend).unwrap();
    let mut app = App::new();
    app.handle_event(TuiEvent::Runtime(RuntimeEvent::TextDelta {
        session_id: SessionId::new(1),
        text: "prompt 如下，直接复制这段正在流式输出的结论，它还没有提交但看得见就选得中".into(),
        agent_id: None,
        trace_id: None,
    }));
    terminal.draw(|f| draw(f, &mut app)).unwrap();

    let buf = terminal.backend().buffer().clone();
    // The wrap breaks at the space after "prompt" (the CJK run that follows is
    // one long no-space run), so the head needle is the word alone.
    let (y_top, x_top) = row_of(&buf, 40, "prompt").expect("tail head on screen");
    let (y_last, x_last) = row_of(&buf, 40, "就选得中").expect("tail end on screen");

    // A bare click anchors the degenerate selection on streamed text — visible
    // text never refuses the press, output line or not. This is the hit-map's
    // teeth: with the old "committed rows only" gate the click clears instead.
    app.handle_mouse(
        MouseEventKind::Down(MouseButton::Left),
        x_top as u16,
        y_top as u16,
        40,
        20,
    );
    assert!(
        app.selection_state.selection.is_some(),
        "a click on streaming text must anchor a selection"
    );

    app.handle_mouse(
        MouseEventKind::Down(MouseButton::Left),
        x_top as u16,
        y_top as u16,
        40,
        20,
    );
    app.handle_mouse(
        MouseEventKind::Drag(MouseButton::Left),
        (x_last + 3) as u16,
        y_last as u16,
        40,
        20,
    );
    let copied = app.selection_text();
    assert!(
        copied.contains("流式输出的结论"),
        "the streaming tail must be selectable, got {copied:?}"
    );
    assert!(
        !copied.contains('\n'),
        "soft-wrapped tail rows must rejoin without a fabricated break, got {copied:?}"
    );
}
