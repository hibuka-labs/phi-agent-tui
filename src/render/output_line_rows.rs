//! Content rows for ONE transcript line (selection not applied).
//!
//! The seam a render cache fills through: everything a committed line draws
//! — markdown, diffs, folded payloads, tool meta — comes out of here as
//! `(styled row, plain text, seam)` triples. Synthetic rows (block spacer,
//! fold marker, panel placeholders) are NOT this function's product: the
//! layout walk owns those (design §5.1). A hidden line (process row outside
//! `/audit`, a thought held by the panel) returns nothing.

use super::*;

/// CC-style diff bands: dark, self-contrasting shades that read on both
/// color schemes (the band supplies the contrast, not the terminal bg).
const DIFF_ADD_BG: Color = Color::Rgb(0x23, 0x4d, 0x23);
const DIFF_DEL_BG: Color = Color::Rgb(0x5c, 0x21, 0x21);
/// Near-white body text on a dark diff band.
const DIFF_BAND_FG: Color = Color::Rgb(0xe6, 0xe6, 0xe6);
/// The block hangs at the ladder's content column — where a result row's
/// answer starts (`  < ` is the connector) — so the diff reads as more of the
/// same answer, CC's nesting.
const DIFF_INDENT: &str = "    ";

/// One content visual row: the styled row, its plain-text twin (copy and
/// the visual map read it), and the soft-wrap seam it joins the previous row
/// with. `lead` is the row-head display chrome's cell width (marker/indent
/// columns): the text mirrors the display cell-for-cell and copy drops the
/// lead, so the clipboard keeps prose.
pub(super) struct ContentRow {
    pub styled: Line<'static>,
    pub text: String,
    pub seam: phi_tui::visual::Seam,
    pub lead: usize,
}

impl ContentRow {
    fn broken(styled: Line<'static>, text: String) -> Self {
        Self {
            styled,
            text,
            seam: phi_tui::visual::Seam::Break,
            lead: 0,
        }
    }

    /// Mark the row-head chrome's width — copy starts past it.
    fn with_lead(mut self, lead: usize) -> Self {
        self.lead = lead;
        self
    }
}

/// Per-frame view state a line's rendering reads. Discrete fields feed the
/// build cache key (design §5.1); `spinner` is deliberately outside it (the
/// Running-row glyph is patched at slice time).
pub(super) struct LineCtx<'a> {
    pub theme: Theme,
    pub width: usize,
    pub meta_budget: Option<usize>,
    pub spinner: &'a str,
    pub show_thoughts: bool,
    pub audit_view: bool,
    pub result_tier: ResultTier,
    pub thought_expand_hint: &'a str,
    pub result_expand_hint: &'a str,
}

/// Render one `OutputLine` to its content visual rows. Empty = the line
/// contributes no rows in this view mode.
pub(super) fn content_rows(
    line: &phi_tui::lines::OutputLine<ShellToken>,
    is_held: bool,
    ctx: &LineCtx<'_>,
) -> Vec<ContentRow> {
    let mut out: Vec<ContentRow> = Vec::new();

    // Process rows (design §3.2 不画但留): committed, not drawn in the
    // default view — `/audit` draws them, and so does the exit dump (it
    // reads the buffer, not the frame).
    if line.process && !ctx.audit_view {
        return out;
    }

    let kind = line.kind;
    let spans = line.spans.as_deref().unwrap_or(&[]);
    let theme = ctx.theme;

    // Diff detail: render the invocation line, then expand the diff block.
    if let Some(ref detail) = line.detail {
        match detail {
            phi_tui::lines::LineDetail::Diff { hunks, .. } => {
                // Invocation line: same composed tool row as everywhere
                // else (state glyph + name + grey args), plus the purpose's
                // caption row when the body carries one.
                let (call, caption) = tool_invocation_line(
                    &line.text,
                    line.tool_state,
                    ctx.spinner,
                    theme,
                    ctx.meta_budget,
                );
                let text = line_plain_text(&call);
                out.push(ContentRow::broken(call, text));
                if let Some(caption) = caption {
                    let text = line_plain_text(&caption);
                    out.push(ContentRow::broken(caption, text));
                }

                // CC-style body: one counts summary row on the ladder (the
                // `└` connector at col 2, its text at the content column),
                // then number+sign rows with the sign glued to the code. The
                // add/del rows wear bands from the block column to the right
                // edge (CC's block band, not full-bleed), and the summary
                // speaks only the sides that exist (`Added 2 lines`, never
                // `removed 0 lines`). No box chrome — the path rides the
                // invocation and result rows.
                let add_count = hunks
                    .iter()
                    .flat_map(|h| &h.lines)
                    .filter(|l| l.kind == phi_tui::lines::DiffLineKind::Add)
                    .count();
                let del_count = hunks
                    .iter()
                    .flat_map(|h| &h.lines)
                    .filter(|l| l.kind == phi_tui::lines::DiffLineKind::Del)
                    .count();
                let mut counts: Vec<String> = Vec::new();
                if add_count > 0 {
                    counts.push(format!(
                        "Added {add_count} line{}",
                        if add_count == 1 { "" } else { "s" }
                    ));
                }
                if del_count > 0 {
                    counts.push(format!(
                        "removed {del_count} line{}",
                        if del_count == 1 { "" } else { "s" }
                    ));
                }
                let summary_text = format!("  └ {}", counts.join(", "));
                out.push(ContentRow::broken(
                    Line::from(Span::styled(
                        summary_text.clone(),
                        Style::default().fg(theme.faint),
                    )),
                    summary_text,
                ));

                // Line-number column: one shared width, del/context show the
                // old number, adds the new (CC's interleave).
                let max_line = hunks
                    .iter()
                    .flat_map(|h| h.lines.iter())
                    .flat_map(|l| [l.old_line, l.new_line])
                    .flatten()
                    .max()
                    .unwrap_or(1);
                let num_w = format!("{max_line}").len();
                let text_w = ctx
                    .width
                    .saturating_sub(DIFF_INDENT.len() + num_w + 2)
                    .max(8);

                for (hi, hunk) in hunks.iter().enumerate() {
                    if hi > 0 {
                        // Non-contiguous change regions get CC's gap marker
                        // instead of running together.
                        let gap = format!("{DIFF_INDENT}...");
                        out.push(ContentRow::broken(
                            Line::from(Span::styled(gap.clone(), Style::default().fg(theme.faint))),
                            gap,
                        ));
                    }
                    for dl in &hunk.lines {
                        let (sign, band) = match dl.kind {
                            phi_tui::lines::DiffLineKind::Add => ("+", Some(DIFF_ADD_BG)),
                            phi_tui::lines::DiffLineKind::Del => ("-", Some(DIFF_DEL_BG)),
                            phi_tui::lines::DiffLineKind::Context => (" ", None),
                        };
                        // The column follows the file as it stands after the
                        // edit (CC's convention): adds and context show the
                        // new number, dels their old one.
                        let line_num = match dl.kind {
                            phi_tui::lines::DiffLineKind::Del => dl.old_line,
                            phi_tui::lines::DiffLineKind::Add
                            | phi_tui::lines::DiffLineKind::Context => dl.new_line.or(dl.old_line),
                        };
                        let num_str = match line_num {
                            Some(n) => format!("{n:>num_w$}"),
                            None => " ".repeat(num_w),
                        };
                        // Content spans: syntax tokens over the row's base
                        // style — band fg + bg on add/del, faint on context.
                        let base = match band {
                            Some(bg) => Style::default().fg(DIFF_BAND_FG).bg(bg),
                            None => Style::default().fg(theme.faint),
                        };
                        let mut spans: Vec<Span> = Vec::new();
                        let mut pos = 0usize;
                        for (r, kind) in &dl.tokens {
                            if r.end > dl.text.len() || r.start < pos {
                                continue; // stale ranges never panic the draw
                            }
                            if r.start > pos {
                                spans.push(Span::styled(dl.text[pos..r.start].to_string(), base));
                            }
                            let style = match theme.syntax_color(*kind) {
                                Some(fg) => base.fg(fg),
                                None => base,
                            };
                            spans.push(Span::styled(dl.text[r.clone()].to_string(), style));
                            pos = r.end;
                        }
                        if pos < dl.text.len() {
                            spans.push(Span::styled(dl.text[pos..].to_string(), base));
                        }
                        if spans.is_empty() {
                            spans.push(Span::styled(String::new(), base));
                        }
                        // Wrap only the payload (span-aware); the number/sign
                        // gutter leads the first row and indents continuations.
                        let wrapped = phi_tui::wrap::wrap_line_rows(Line::from(spans), text_w);
                        for (wi, (seg, seam)) in wrapped.iter().enumerate() {
                            // The sign is glued to the code (CC's shape): the
                            // gap after the marker is the code's own indent
                            // and nothing else.
                            let gutter = if wi == 0 {
                                format!("{DIFF_INDENT}{num_str} {sign}")
                            } else {
                                format!("{DIFF_INDENT}{} {sign}", " ".repeat(num_w))
                            };
                            let display = format!("{gutter}{}", line_plain_text(seg));
                            // The band starts at the block column: the indent
                            // beside it stays on the terminal background.
                            let mut styled_spans: Vec<Span> = Vec::new();
                            if band.is_some() {
                                styled_spans
                                    .push(Span::styled(DIFF_INDENT.to_string(), Style::default()));
                                styled_spans.push(Span::styled(
                                    gutter[DIFF_INDENT.len()..].to_string(),
                                    base,
                                ));
                            } else {
                                styled_spans.push(Span::styled(gutter.clone(), base));
                            }
                            styled_spans.extend(seg.iter().cloned());
                            if let Some(bg) = band {
                                // Full-bleed band: content and padding both
                                // carry the bg so the row reads as a band.
                                let pad = ctx
                                    .width
                                    .saturating_sub(phi_tui::width::str_width(&display));
                                if pad > 0 {
                                    styled_spans.push(Span::styled(
                                        " ".repeat(pad),
                                        Style::default().bg(bg),
                                    ));
                                }
                            }
                            out.push(ContentRow {
                                styled: Line::from(styled_spans),
                                text: display,
                                seam: if wi == 0 {
                                    phi_tui::visual::Seam::Break
                                } else {
                                    *seam
                                },
                                lead: 0,
                            });
                        }
                    }
                }
                return out;
            }
            phi_tui::lines::LineDetail::Folded {
                raw,
                line_count,
                char_count,
                duration_secs,
                meta_head,
            } => {
                let width = ctx.width;
                // ── thinking ──────────────────────────────────────────
                // Folded by default (one summary line); Ctrl+O expands to
                // the full text re-wrapped at the current width. Folding
                // is a render-time decision — the line always carries the
                // full text in `detail.raw`.
                if kind == LineKind::Thought {
                    if !ctx.show_thoughts {
                        // Held by the boxed panel this frame (design
                        // §19): the box shows the full text, so the
                        // summary row waits for the handoff.
                        if is_held {
                            return out;
                        }
                        // The fold is a titled section (claurst borrow,
                        // 2026-11-28): its first substantive line leads,
                        // history reads like a table of contents. Nothing
                        // substantive → the count summary (parse-or-
                        // fallback). No leading `>`: that is the user
                        // line's marker (transcript.rs `push_user`) and a
                        // summary that starts with `>` reads as something
                        // you typed. The expand hint rides every summary
                        // row: the fold is otherwise indistinguishable
                        // from a dropped segment (discoverability of
                        // Ctrl+O).
                        let mut summary = match thought_heading(raw) {
                            Some(h) => format!(
                                // ASCII separators only: `·` renders
                                // double-width in CJK fonts (the width
                                // guard pins this).
                                "  thinking - {h} ({} line{} / ~{} tok{})",
                                line_count,
                                if *line_count == 1 { "" } else { "s" },
                                fmt_k(*char_count as u64 / 3),
                                duration_secs
                                    .map(|s| format!(" / {}", App::fmt_elapsed(s)))
                                    .unwrap_or_default(),
                            ),
                            None => {
                                let mut s = format!(
                                    "  thinking - {line_count} line{} - ~{} tokens (est)",
                                    if *line_count == 1 { "" } else { "s" },
                                    fmt_k(*char_count as u64 / 3)
                                );
                                if let Some(secs) = duration_secs {
                                    s.push_str(&format!(" - {}", App::fmt_elapsed(*secs)));
                                }
                                s
                            }
                        };
                        summary.push_str(ctx.thought_expand_hint);
                        let styled = Line::from(Span::styled(
                            summary.clone(),
                            style_for(LineKind::Thought, theme),
                        ));
                        out.push(ContentRow::broken(styled, summary).with_lead(2));
                        return out;
                    }
                    let inner = width.saturating_sub(2).max(20);
                    for (wline, seam) in wrap_rows(raw, inner) {
                        // Expanded rows replace the summary in place — same
                        // text column (col 2) it sat on.
                        let display = format!("  {wline}");
                        let styled = Line::from(Span::styled(
                            display.clone(),
                            style_for(LineKind::Thought, theme),
                        ));
                        out.push(ContentRow {
                            styled,
                            text: display,
                            seam,
                            lead: 2,
                        });
                    }
                    return out;
                }

                // ── tool block: the preview ladder (design §4) ────────
                // The meta row is already in `text`. Everything under it is
                // the payload, shown 0 / 2 / all rows by `result_tier`.
                // Only display changes: `raw` always holds the tool's
                // answer whole, so the transcript, selection and copy are
                // unaffected by which tier is on.
                let (styled, caption) = if kind == LineKind::Tool {
                    tool_invocation_line(
                        &line.text,
                        line.tool_state,
                        ctx.spinner,
                        theme,
                        ctx.meta_budget,
                    )
                } else {
                    (
                        result_meta_line(&line.text, kind, theme, ctx.meta_budget),
                        None,
                    )
                };
                let meta_text = line_plain_text(&styled);
                out.push(ContentRow::broken(styled, meta_text));
                if let Some(caption) = caption {
                    let text = line_plain_text(&caption);
                    out.push(ContentRow::broken(caption, text));
                }

                // Which payload rows the tier owes: the meta row's
                // relationship to `raw`'s head is recorded at commit time
                // (`MetaHead`), so nothing is re-derived from the width
                // here. Wrapping/indenting is ours; row selection is
                // `phi_tui::layout`.
                let preview = match ctx.result_tier {
                    ResultTier::Compact => Preview::Rows(0),
                    ResultTier::Default => Preview::Rows(2),
                    ResultTier::Expanded => Preview::All,
                };
                let fold = folded_body(raw, *meta_head, preview);
                let inner = width.saturating_sub(FOLD_INDENT.len()).max(20);
                let mut payload: Vec<String> = Vec::new();
                // An abbreviated head comes back in full at Expanded —
                // otherwise "expand" would still be hiding text. It is
                // drawn *first*, so the expanded payload keeps the
                // answer's own order (design: order may never change).
                if let Some(head) = fold.restore_head {
                    payload.extend(wrap(head, inner));
                }
                for row in &fold.rows {
                    payload.extend(wrap(row, inner));
                }
                for wline in payload {
                    let display = format!("{FOLD_INDENT}{wline}");
                    let styled = Line::from(Span::styled(display.clone(), style_for(kind, theme)));
                    out.push(ContentRow::broken(styled, display));
                }
                if fold.hidden > 0 {
                    // ASCII `...`: `…` is CJK-width-unsafe (render_tests.rs).
                    // The gap marker stands where the middle was cut
                    // (codex borrow, 2026-11-28), and names where the rest
                    // lives (claw-code borrow): the full payload is one
                    // tier cycle away and the session log keeps it
                    // regardless — truncation is a display act, never data
                    // loss.
                    let hint = format!(
                        "{FOLD_INDENT}... +{} line{}{}",
                        fold.hidden,
                        if fold.hidden == 1 { "" } else { "s" },
                        ctx.result_expand_hint
                    );
                    let styled =
                        Line::from(Span::styled(hint.clone(), Style::default().fg(theme.faint)));
                    out.push(ContentRow::broken(styled, hint));
                }
                // The preview's tail rows, drawn after the gap marker —
                // the failure tail (where errors live) is on screen
                // without expanding. Order is still the payload's own.
                for row in &fold.tail {
                    for wline in wrap(row, inner) {
                        let display = format!("{FOLD_INDENT}{wline}");
                        let styled =
                            Line::from(Span::styled(display.clone(), style_for(kind, theme)));
                        out.push(ContentRow::broken(styled, display));
                    }
                }
                return out;
            }
        }
    }

    if kind == LineKind::Normal && spans.is_empty() {
        // Markdown emits one styled Line per paragraph and the transcript
        // `Paragraph` does not soft-wrap — an over-wide line is clipped at
        // the pane edge, so the tail of a long answer disappears from the
        // screen. Wrap each markdown row into visual rows (span-level,
        // style-preserving) and map every row back to source line `i`.
        //
        // One `Normal` line is one message (`push_markdown`'s contract): its
        // first visual row wears the white dot in the marker slot, the text
        // rides the text column (col 2), and every continuation — soft-wrap
        // or further paragraph — hangs there with no more dots (CC's
        // one-dots-per-message look).
        let width = ctx.width;
        // The width budget is what keeps a table a table: without it a
        // long cell makes the box wider than the pane and the
        // soft-wrap below shreds the borders.
        let inner = width.saturating_sub(2).max(20);
        let md_lines = render_markdown_with(&line.text, Some(inner), theme.code);
        let mut head = true;
        for md_line in md_lines {
            for (wrapped, seam) in wrap_line_rows(md_line, inner) {
                let mut prefixed: Vec<Span> = Vec::new();
                if head {
                    prefixed.push(Span::styled(
                        "●".to_string(),
                        Style::default().fg(theme.strong),
                    ));
                    head = false;
                } else {
                    prefixed.push(Span::styled("  ".to_string(), Style::default()));
                }
                prefixed.extend(wrapped.spans);
                let styled = Line::from(prefixed);
                out.push(ContentRow {
                    text: line_plain_text(&styled),
                    styled,
                    seam,
                    lead: 2,
                });
            }
        }
    } else {
        // A tool invocation is composed (state glyph + name + grey args),
        // a result row splits the connector from the answer — only these
        // two need anything fancier than "paint the whole line".
        let (styled, caption) = if kind == LineKind::Tool {
            tool_invocation_line(
                &line.text,
                line.tool_state,
                ctx.spinner,
                theme,
                ctx.meta_budget,
            )
        } else if kind == LineKind::ToolResult {
            (
                result_meta_line(&line.text, kind, theme, ctx.meta_budget),
                None,
            )
        } else if kind == LineKind::System && spans.is_empty() {
            // Command answers (usage hints, /tools, /connect, install
            // results) are plain System text but not uniform: a status
            // glyph takes its hue, a column-aligned label reads strong.
            // Banner and verdict rows carry spans and keep `span_line`.
            (system_info_line(&line.text, theme), None)
        } else {
            (
                span_line(&line.text, spans, style_for(kind, theme), theme),
                None,
            )
        };
        // Exempt `push_styled_line` rows (spans + no `original`) from the
        // wrap below. They are fixed-width chrome — banner wordmark art and
        // the full-width `─` rule — and phi-tui's `push_styled_line`
        // contract is "**no** soft-wrap (the wordmark must stay whole;
        // ratatui clips on narrow terminals), no re-wrap on width change
        // (`original: None`)". Wrapping breaks that in two ways: the rule
        // has no whitespace to break at, so it hard-splits into dash
        // fragments, and the 60-col wordmark splits at its letter gaps.
        // Emit as ONE visual row; ratatui clips at the pane edge.
        if line.spans.is_some() && line.original.is_none() {
            let text = line_plain_text(&styled);
            out.push(ContentRow::broken(styled, text));
        } else {
            // Same wrap contract as the markdown path: an over-wide tool or
            // attributed line is clipped by the pane otherwise (lines already
            // shortened with `elide`/`one_line` fit and take the fast path).
            let width = ctx.width;
            for (wrapped, seam) in wrap_line_rows(styled, width) {
                out.push(ContentRow {
                    text: line_plain_text(&wrapped),
                    styled: wrapped,
                    seam,
                    lead: 0,
                });
            }
        }
        // The purpose's caption row, under the call row it belongs to
        // (pre-elided to fit, so it never wraps into a paragraph).
        if let Some(caption) = caption {
            let text = line_plain_text(&caption);
            out.push(ContentRow::broken(caption, text));
        }
    }
    out
}
