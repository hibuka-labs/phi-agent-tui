//! Line builders: tool lines, system lines, span styling.

use super::*;

use phi_tui::selection::slice_cells;

pub(super) fn style_for(kind: LineKind, theme: Theme) -> Style {
    // Hue is punctuation, grey is area (design §5). Only three things should
    // jump out of a screen: your input (blue), what went wrong (red), what is
    // running right now (cyan). Tools and results are the densest elements in
    // the transcript — tint those as a block and the pane turns into noise.
    // Grays and absolute tones come from `theme` so the same roles survive a
    // light background; the hues above are the terminal's to paint.
    match kind {
        LineKind::Normal => Style::default(),
        // Process text: dimmer than results, still legible. Shape still
        // separates it from results (summary line / un-indented body vs
        // `  < ` + indented payload).
        LineKind::Thought => Style::default().fg(theme.thought),
        LineKind::Plan => Style::default().fg(Color::Cyan),
        LineKind::Tool => Style::default().fg(Color::Cyan),
        LineKind::Done => Style::default().fg(Color::Green),
        // Result text is the tool's answer, not a verdict — grey, so a red or
        // green actually means something.
        LineKind::ToolResult => Style::default().fg(theme.muted),
        LineKind::Error => Style::default().fg(Color::Red),
        // System messages are the product talking back — command answers the
        // user asked for — so they read at the `muted` level (tool arguments,
        // result bodies). Settled chrome rows (the turn verdict, boot and
        // terminal notices) are a different voice: they carry a full-row style
        // run (`App::push_chrome_line`) and resolve to the quiet `faint` slot,
        // so they never compete with the conversation. The composition in
        // [`system_info_line`] adds hue and label emphasis on top for the
        // shapes worth scanning.
        LineKind::System => Style::default().fg(theme.muted),
        // A cancel is a settled fact, not an alarm — the user asked for it.
        // Grey keeps red meaning "something broke" and the marker still
        // records that a real mid-run interruption happened.
        LineKind::Cancelled => Style::default().fg(theme.muted),
        LineKind::Approval => Style::default().fg(Color::Yellow),
        // Attention, not failure: amber says "look here", red says "this
        // broke". A waiting-for-input notice is the first kind, not the
        // second.
        LineKind::Notice => Style::default().fg(Color::Yellow),
        LineKind::User => Style::default().fg(theme.user).add_modifier(Modifier::BOLD),
    }
}

/// Split a tool invocation body into `(who, args)`.
///
/// `runtime::tool_invocation_text` joins the tool name (plus any sub-agent
/// prefix) to its readable arguments with **two** spaces, and emits the name
/// alone when there is nothing worth naming. Two spaces is the contract — a
/// tool name never contains a double space, so the split is unambiguous.
pub(super) fn split_tool_body(body: &str) -> (&str, &str) {
    body.split_once("  ").unwrap_or((body, ""))
}

/// Split an invocation body's args into the argument part and the purpose.
///
/// The contract (producer: `handlers::runtime::tool_text::args_label`): a
/// purpose is the tail segment after the last `  ` separator, spelled
/// `purpose …`, and only when other visible args precede it. Every value is
/// whitespace-flattened before it joins the row, so `  ` appears only as a
/// separator — and reading the *tail segment* (never a match mid-value) is
/// what keeps a value that merely mentions `purpose ` from being mistaken
/// for the intent.
///
/// Returns `(args, purpose)`: `args == None` means the purpose IS the whole
/// args — the content rule's lone case, which stays on the call row instead
/// of becoming a caption under a bare title.
pub(super) fn split_purpose_tail(args: &str) -> (Option<&str>, Option<&str>) {
    if let Some((before, seg)) = args.rsplit_once("  ")
        && let Some(purpose) = seg.strip_prefix("purpose ")
        && !before.is_empty()
    {
        return (Some(before), Some(purpose));
    }
    match args.strip_prefix("purpose ") {
        Some(purpose) => (None, Some(purpose)),
        None => (Some(args), None),
    }
}

/// Style for a tool state's leading glyph — the one row element whose meaning
/// is "how is this call doing", so it gets the state colour.
pub(super) fn tool_state_style(state: ToolState, theme: Theme) -> Style {
    match state {
        ToolState::Running => Style::default().fg(Color::Cyan),
        ToolState::Done => Style::default().fg(Color::LightGreen),
        ToolState::Failed | ToolState::Denied => Style::default().fg(Color::Red),
        ToolState::Queued => Style::default().fg(theme.faint),
    }
}

/// Liveness law for the call row's name (atomcode borrow, 2026-11-28): what
/// is running right now stays lit (cyan), a settled act drops the running hue
/// and reads at prose weight — the act is history text, its args are detail
/// (muted) — and a failure stays loud (red). This is the hue rule the
/// stylesheet already states ("cyan is what is running right now") enforced on
/// the row face, not just the glyph.
pub(super) fn tool_row_face_style(state: ToolState, theme: Theme) -> Style {
    match state {
        ToolState::Running => Style::default().fg(Color::Cyan),
        ToolState::Failed | ToolState::Denied => Style::default().fg(Color::Red),
        ToolState::Done => Style::default(),
        ToolState::Queued => Style::default().fg(theme.muted),
    }
}

/// A settled thought's fold is a titled section (claurst borrow, 2026-11-28):
/// its first substantive line leads, so scrolling history reads like a table
/// of contents instead of a row of counts.
///
/// One filler kickoff is stripped ("好的，" / "Hmm, ") when the line continues
/// after it; a bare interjection line is skipped. Deterministic text surgery,
/// never model-generated — when nothing substantive is left the caller falls
/// back to the count summary.
pub(super) fn thought_heading(raw: &str) -> Option<String> {
    /// Kickoff fillers: stripped when the line continues after them.
    const FILLERS: &[&str] = &[
        "好的",
        "好，",
        "好,",
        "嗯",
        "呃",
        "啊",
        "哦",
        "让我想想",
        "我想想",
        "let me think",
        "let me see",
        "let's see",
        "okay",
        "ok,",
        "ok.",
        "hmm",
        "hm,",
        "um,",
        "uh,",
    ];
    /// After a filler, only punctuation/space marks the kickoff as filler
    /// ("好的设计" keeps its whole line; "好的，我先" strips to "我先").
    const SEPS: &[char] = &[' ', '\t', ',', '，', '、', '。', ':', '：', '.', ';', '；'];
    for line in raw.lines().take(5) {
        let mut t = line.trim();
        if t.is_empty() {
            continue;
        }
        for f in FILLERS {
            let Some(head) = t.get(..f.len()) else {
                continue;
            };
            if !head.eq_ignore_ascii_case(f) {
                continue;
            }
            let rest = &t[f.len()..];
            if rest.is_empty() {
                t = "";
                break;
            }
            if rest.starts_with(SEPS) {
                t = rest;
                break;
            }
        }
        let t = t.trim_start_matches(SEPS).trim();
        if t.chars().count() < 2 {
            continue;
        }
        return Some(elide(t, 40, Elide::Head));
    }
    None
}

/// Row budget for a tool/result meta row, in display columns: exactly one
/// screen row, bounded by the window — and by a 180-col ceiling that fits a
/// full typical shell chain end to end (the user's reference row,
/// 2026-11-28: `Shell  ls -la src/ && … | head -50` = 178 cols).
/// Below the ceiling the window rules. `None` at the Expanded tier —
/// expansion must never still be hiding text. The full text always stays in
/// the record; the cut is display-only.
pub(super) fn meta_row_budget(app: &App) -> Option<usize> {
    match app.result_tier {
        ResultTier::Expanded => None,
        _ => Some(meta_row_width(app)),
    }
}

/// The meta rows' width ceiling: on a huge terminal an elided command row
/// past 180 columns reads as noise.
const META_ROW_MAX_COLS: usize = 180;

/// Width in columns the meta rows (tool call rows) render within. The
/// thinking panel shares it so the box and the rows end at the same right
/// edge — one budget, one source.
pub(super) fn meta_row_width(app: &App) -> usize {
    app.transcript.wrap_width().min(META_ROW_MAX_COLS)
}

/// Split an elision budget into `(head, tail)` for
/// [`elide_head_tail`](phi_tui::wrap::elide_head_tail): the head names what
/// is operated on, the tail keeps the verdict (`| wc -l`).
fn head_tail_budget(budget: usize) -> (usize, usize) {
    let head = budget * 3 / 5;
    (head, budget.saturating_sub(head).saturating_sub(3))
}

/// The marker slot: the state glyph padded to the fixed 2-column slot, so the
/// tool name always starts on the text column whatever the glyph's own width
/// (`●` fills the slot, `x` and a braille spinner frame pad out to it). The
/// running-row spinner patch must repaint through this too — a bare frame in
/// the slot collapses it to 1 and glues the name.
pub(super) fn marker_slot(glyph: &str) -> String {
    let pad = 2usize.saturating_sub(phi_tui::width::str_width(glyph));
    format!("{glyph}{}", " ".repeat(pad))
}

/// A tool invocation line, composed rather than uniformly tinted.
///
/// On a live call the `*` in `text` is a marker slot, not a glyph: it is
/// replaced here by the call's state glyph (the braille frame while running,
/// `o`/`x` once settled), so the row answers "did this finish?" without
/// opening anything. Arguments drop to grey — the tool name is the identity,
/// the values are detail.
///
/// `state: None` is not a live call — it is a *marker row* (the permanent
/// `* [path] done (2m13s)` ledger, `⚙ name` replay rows): its leading glyph
/// is content and the text renders verbatim, so the row stays grep-able and
/// a finished row can never wear the running spinner.
///
/// `max_cols` bounds the whole row (codex borrow, 2026-11-28): the args are
/// middle-elided so one call is one row and both ends survive — the command's
/// tail carries meaning a head-only cut drops.
///
/// Returns the call row and the purpose's grey caption row (2026-12-06
/// revision: the purpose used to ride the row tail and fight the command for
/// columns). The caption only exists when other args precede the purpose —
/// a lone purpose stays on the call row, where it is the row's content and
/// not a caption under a bare title.
pub(super) fn tool_invocation_line(
    text: &str,
    state: Option<ToolState>,
    spinner: &str,
    theme: Theme,
    max_cols: Option<usize>,
) -> (Line<'static>, Option<Line<'static>>) {
    let Some(state) = state else {
        return (
            Line::from(Span::styled(
                text.to_string(),
                style_for(LineKind::Tool, theme),
            )),
            None,
        );
    };
    let body = text.strip_prefix("* ").unwrap_or(text);
    let (who, args) = split_tool_body(body);
    let (args_rest, purpose) = split_purpose_tail(args);
    let lone_purpose = args_rest.is_none();
    let args_text = args_rest.unwrap_or(args);
    let glyph = match state {
        ToolState::Running => spinner,
        // Solid state dot — `●` is width-BUDGETED (counts 2, see
        // phi_tui::width) so a CJK font cannot shove the row into a wrap.
        ToolState::Done => "●",
        ToolState::Queued => "●",
        ToolState::Failed | ToolState::Denied => "x",
    };
    // The marker slot is a fixed 2 columns: the budgeted `●` fills it, a
    // narrower glyph (`x`, a braille spinner frame) pads out to it. The name
    // starts right after the slot — the text column (col 2) comments and
    // thinking ride too.
    let args = match max_cols {
        Some(budget) => {
            // marker slot (2) + name + gap — the slot is constant either way.
            let used = 2 + who.chars().count() + 2;
            let avail = budget.saturating_sub(used).max(12);
            if lone_purpose {
                // An intent phrase is head-kept — a middle cut would leave
                // fragments where a command's middle is expendable.
                elide(args_text, avail, Elide::Head)
            } else {
                let (head, tail) = head_tail_budget(avail);
                phi_tui::wrap::elide_head_tail(args_text, head, tail)
            }
        }
        None => args_text.to_string(),
    };
    let mut spans = vec![
        Span::styled(marker_slot(glyph), tool_state_style(state, theme)),
        Span::styled(who.to_string(), tool_row_face_style(state, theme)),
    ];
    if !args.is_empty() {
        spans.push(Span::styled(
            format!("  {args}"),
            Style::default().fg(theme.muted),
        ));
    }
    let call = Line::from(spans);
    let caption = purpose.filter(|_| !lone_purpose).map(|p| {
        // The caption owns the whole row (the row's only content), still
        // capped at the commit-side 64 so it never becomes a paragraph.
        const CAPTION_PREFIX: &str = "  purpose ";
        let cap = match max_cols {
            Some(budget) => budget.saturating_sub(CAPTION_PREFIX.len()).max(4),
            None => usize::MAX,
        };
        let shown = elide(p, cap, Elide::Head);
        Line::from(Span::styled(
            format!("{CAPTION_PREFIX}{shown}"),
            Style::default().fg(theme.muted),
        ))
    });
    (call, caption)
}

/// Row indent for a folded block's payload.
///
/// Four columns, which is exactly where a result row's answer starts (`  < `
/// is the connector) — so the extra rows read as more of the same answer
/// rather than as a quote. Under a call row the same indent still nests
/// cleanly, and one constant keeps the ladder's shape identical everywhere.
pub(super) const FOLD_INDENT: &str = "    ";

/// The meta row for a tool result: the connector dimmer than the answer.
///
/// `  < ` is the result's attachment marker (the glyph column plus one). It is
/// punctuation, so it sits in the darkest grey; the tool's words are the
/// content and take the result style. `max_cols` bounds the row the same way
/// as [`tool_invocation_line`] — head+tail, one row, display-only.
pub(super) fn result_meta_line(
    text: &str,
    kind: LineKind,
    theme: Theme,
    max_cols: Option<usize>,
) -> Line<'static> {
    let connector = Style::default().fg(theme.faint);
    if let Some(rest) = text.strip_prefix("  < ") {
        let answer = match max_cols {
            Some(budget) => {
                let (head, tail) = head_tail_budget(budget.saturating_sub(4).max(12));
                phi_tui::wrap::elide_head_tail(rest, head, tail)
            }
            None => rest.to_string(),
        };
        Line::from(vec![
            Span::styled("  < ".to_string(), connector),
            Span::styled(answer, style_for(kind, theme)),
        ])
    } else if text.trim_end() == "  <" {
        Line::from(Span::styled(text.to_string(), connector))
    } else {
        // Denied / error rows keep their own wording and colour.
        Line::from(Span::styled(text.to_string(), style_for(kind, theme)))
    }
}

/// Hue for a leading status glyph on a system line — the same semantic hues
/// the transcript already uses for Done / Error / Approval, so a success or
/// failure inside a command answer reads at a glance.
///
/// cjk-glyph-exempt: begin — this selector only recolours glyphs the product
/// already wrote into the message; it computes no columns, so the CJK
/// double-width disagreement can't shift any layout.
pub(super) fn system_glyph_style(glyph: char, theme: Theme) -> Option<Style> {
    match glyph {
        '✓' => Some(Style::default().fg(Color::Green)),
        '✗' => Some(Style::default().fg(Color::Red)),
        '⚠' => Some(Style::default().fg(Color::Yellow)),
        '●' | '⚙' | '→' => Some(Style::default().fg(theme.strong)),
        _ => None,
    }
}

// cjk-glyph-exempt: end

/// Longest column-aligned label worth highlighting. The product's own panels
/// align command and tool-key columns at 32; anything longer is prose that
/// happened to contain a double space, and stays on the base style.
const SYSTEM_LABEL_MAX: usize = 32;

/// A system line, composed rather than uniformly tinted: command answers are
/// the product talking back, and the shapes worth scanning get structure.
///
/// Three rules, all byte-exact partitions of `text` (selection and copy see
/// the original):
///
/// 1. A leading status glyph (`✓ ✗ ⚠ ● ⚙ →`) takes its hue; the rest of the
///    line stays on the System base.
/// 2. A column-aligned row — indent, a short label, a double-space gap, a
///    description — splits like the `/` popup's name/description: the label
///    (a `/command` spec or a tool key) reads strong, the description muted.
/// 3. Everything else (headers, markers, wrapped prose) paints whole.
pub(super) fn system_info_line(text: &str, theme: Theme) -> Line<'static> {
    let base = style_for(LineKind::System, theme);
    if let Some(g) = text.chars().next()
        && let Some(gs) = system_glyph_style(g, theme)
    {
        return Line::from(vec![
            Span::styled(g.to_string(), gs),
            Span::styled(text[g.len_utf8()..].to_string(), base),
        ]);
    }
    let trimmed = text.trim_start();
    let indent = text.len() - trimmed.len();
    if indent > 0
        && let Some(split_at) = trimmed.find("  ")
    {
        let (label, desc) = trimmed.split_at(split_at);
        let key = label.trim_end();
        if !key.is_empty() && key.chars().count() <= SYSTEM_LABEL_MAX && !desc.trim().is_empty() {
            return Line::from(vec![
                Span::styled(text[..indent].to_string(), base),
                Span::styled(key.to_string(), Style::default().fg(theme.strong)),
                Span::styled(desc.to_string(), base),
            ]);
        }
    }
    Line::from(Span::styled(text.to_string(), base))
}

/// Build the styled line for `text`, with styled byte-runs overriding the base
/// style. Segments outside the runs keep `base`; each run takes `base` patched
/// with its banner palette color (so a selection background survives).
pub(super) fn span_line(
    text: &str,
    spans: &[SpanSpec],
    base: Style,
    theme: Theme,
) -> Line<'static> {
    if spans.is_empty() {
        return Line::from(Span::styled(text.to_string(), base));
    }
    let mut out = Vec::with_capacity(spans.len() * 2 + 1);
    let mut cur = 0usize;
    for SpanSpec { start, len, style } in spans {
        let start = *start;
        let end = start + *len;
        if start > cur {
            out.push(Span::styled(text[cur..start].to_string(), base));
        }
        out.push(Span::styled(
            text[start..end].to_string(),
            base.patch((*style).resolve(theme)),
        ));
        cur = end;
    }
    if cur < text.len() {
        out.push(Span::styled(text[cur..].to_string(), base));
    }
    Line::from(out)
}

/// Paint `bg` over just the display cells `[lo, hi)` of `line` — the
/// character-selection interval. Spans split at the interval edges (wide
/// characters snap whole, so no glyph is ever half painted); `hi` past the
/// row's text end paints to that end. The line-level style stays untouched:
/// the highlight covers the selected text exactly, not the whole row.
pub(super) fn paint_bg(line: &mut Line<'_>, bg: Color, lo: usize, hi: usize) {
    let mut out: Vec<Span<'static>> = Vec::with_capacity(line.spans.len() + 2);
    let mut cell = 0usize;
    for span in &line.spans {
        let w = phi_tui::width::str_width(span.content.as_ref());
        let (s, e) = (cell, cell + w);
        cell = e;
        if e <= lo || s >= hi {
            out.push(Span::styled(span.content.to_string(), span.style));
            continue;
        }
        if s < lo {
            out.push(Span::styled(
                slice_cells(&span.content, 0, lo - s),
                span.style,
            ));
        }
        out.push(Span::styled(
            slice_cells(&span.content, lo.saturating_sub(s), hi.min(e) - s),
            span.style.bg(bg),
        ));
        if e > hi {
            out.push(Span::styled(
                slice_cells(&span.content, hi - s, w),
                span.style,
            ));
        }
    }
    line.spans = out;
}

/// Paint the character-precision selection background on one visual row: the
/// selected cell interval of the row's plain text, if any (see
/// [`crate::app::App::selected_cols`]).
pub(super) fn apply_selection(line: &mut Line<'static>, app: &App, vis_idx: usize) {
    let plain = line_plain_text(line);
    if let Some((lo, hi)) = app.selected_cols(vis_idx, &plain) {
        paint_bg(line, app.theme().selection_bg, lo, hi);
    }
}

#[cfg(test)]
mod purpose_tail_tests {
    use super::split_purpose_tail;

    /// protects: other visible args send the purpose to its own row — the
    /// split reads the trailing `  purpose=` segment. fails_when: the purpose
    /// stays on the call row beside the command.
    #[test]
    fn other_args_send_the_purpose_to_its_own_row() {
        assert_eq!(
            split_purpose_tail("ls -la  purpose 统计今天各文件上传完成情况"),
            (Some("ls -la"), Some("统计今天各文件上传完成情况"))
        );
    }

    /// protects: the content rule — a lone purpose is the whole args and
    /// stays inline. fails_when: the split over-fires and the call row goes
    /// bare.
    #[test]
    fn a_purpose_alone_stays_inline() {
        assert_eq!(
            split_purpose_tail("purpose 统计今天各文件上传完成情况"),
            (None, Some("统计今天各文件上传完成情况"))
        );
    }

    /// protects: args without a purpose are untouched. fails_when: an arg is
    /// eaten by the split.
    #[test]
    fn args_without_a_purpose_are_untouched() {
        assert_eq!(split_purpose_tail("ls -la"), (Some("ls -la"), None));
        assert_eq!(split_purpose_tail(""), (Some(""), None));
    }

    /// protects: the flatten contract's teeth — a value that merely mentions
    /// `purpose ` with a single space stays args, a purpose whose own text
    /// mentions `purpose ` still splits at the tail segment, and a bare arg
    /// value literally called `purpose` does not impersonate that segment.
    /// fails_when: the split matches inside a value.
    #[test]
    fn only_the_tail_segment_splits() {
        assert_eq!(
            split_purpose_tail("grep purpose x a.rs"),
            (Some("grep purpose x a.rs"), None)
        );
        assert_eq!(
            split_purpose_tail("ls -la  purpose 改 purpose 显示"),
            (Some("ls -la"), Some("改 purpose 显示"))
        );
        assert_eq!(
            split_purpose_tail("cmd  purpose  tail"),
            (Some("cmd  purpose  tail"), None)
        );
    }
}
