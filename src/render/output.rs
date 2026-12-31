//! Transcript and streaming-tail rendering.
//!
//! The committed head rides a row cache keyed by the view key and the
//! transcript's dirty channel (see `committed_cache`): idle frames rebuild
//! nothing, appends render only the new lines, edits re-render only what was
//! marked. The visible slice materializes from the cache — frame cost is
//! O(terminal height), no matter how long the conversation grows.

use super::*;

/// Rebuild the whole committed head into the map + cache. Warm entries are
/// reused (only misses render); the map is rebuilt because row counts and
/// texts of edited rows may have moved.
fn rebuild_head(
    visual_map: &mut phi_tui::visual::VisualMap,
    state: &mut RenderState,
    transcript: &[phi_tui::lines::OutputLine<ShellToken>],
    ctx: &LineCtx<'_>,
    held_row: Option<usize>,
) {
    let opens = opens_table(transcript);
    let fold = fold_plan(transcript, ctx.show_thoughts);
    visual_map.truncate(0);
    // Chrome first: the focused child's "task started" anchor stands above
    // the cached head (locate offsets by its count).
    for row in &state.head_chrome {
        visual_map.push_unselectable(row.text.clone());
    }
    for i in 0..transcript.len() {
        push_line_rows(
            visual_map, state, transcript, ctx, held_row, i, &opens, &fold,
        );
    }
    // The transcript shrank under the cache (a splice dropped tail lines) —
    // drop the cache lines past the transcript, or their counts keep inflating
    // `total_rows` and the map/cache guard trips every frame (2026-12-26).
    state.cache.truncate(transcript.len());
    state.opens = opens;
    state.fold = fold;
}

/// Append lines `[from..]` to the map + cache (pure-append commit).
fn append_head(
    visual_map: &mut phi_tui::visual::VisualMap,
    state: &mut RenderState,
    transcript: &[phi_tui::lines::OutputLine<ShellToken>],
    ctx: &LineCtx<'_>,
    held_row: Option<usize>,
    from: usize,
) {
    let opens = opens_table(transcript);
    let fold = fold_plan(transcript, ctx.show_thoughts);
    for i in from..transcript.len() {
        push_line_rows(
            visual_map, state, transcript, ctx, held_row, i, &opens, &fold,
        );
    }
    state.opens = opens;
    state.fold = fold;
}

/// One line's rows: cache hit re-uses, miss renders (and counts).
#[allow(clippy::too_many_arguments)]
fn push_line_rows(
    visual_map: &mut phi_tui::visual::VisualMap,
    state: &mut RenderState,
    transcript: &[phi_tui::lines::OutputLine<ShellToken>],
    ctx: &LineCtx<'_>,
    held_row: Option<usize>,
    i: usize,
    opens: &[bool],
    fold: &FoldPlan,
) {
    if state.cache.rows_at(i).is_none() {
        let layout = layout_for(i, opens, fold, held_row);
        let rows = line_rows(&transcript[i], &layout, ctx);
        state.row_renders += 1;
        state.cache.set_rows(i, rows);
    }
    // Map entries follow the cache 1:1 (locate is exact over the head).
    let rows = state.cache.rows_at(i).expect("rows just filled");
    for row in rows.iter() {
        if row.mapped {
            visual_map.push_seamed(i, row.text.clone(), row.seam, row.lead);
        } else {
            visual_map.push_unselectable(row.text.clone());
        }
    }
}

/// A pure-append commit may only re-render the new lines if no fold run
/// straddles the seam (a long user message is pushed whole, but a defensive
/// fallback keeps a boundary-straddling run correct).
fn fold_boundary_safe(transcript: &[phi_tui::lines::OutputLine<ShellToken>], built: usize) -> bool {
    if built == 0 || built >= transcript.len() {
        return true;
    }
    let prev = &transcript[built - 1];
    let next = &transcript[built];
    !(prev.kind == LineKind::User
        && prev.original.is_none()
        && next.kind == LineKind::User
        && next.original.is_none())
}

pub(super) fn render_output(f: &mut Frame, app: &mut App, area: Rect) {
    let height = area.height as usize;

    // Choose which transcript to display based on focus: a sub-agent row
    // shows its transcript, a background row shows that task's live output
    // tail (the inspection view), anything else the root transcript.
    // Rows land by id (Rev 2026-11-04) — indices shift when rows hide.
    let focused_row: Option<TaskRow> = match &app.task_panel.focus {
        FocusTarget::TaskList(id) => app.task_rows().into_iter().find(|r| r.id() == id.as_str()),
        FocusTarget::Input => None,
    };
    if let Some(TaskRow::Background(task_id)) = &focused_row {
        // Auto-scrolling tail window, not a transcript: no selection, no
        // viewport bookkeeping — `app.visual_map` is deliberately left at the
        // last root frame so the scroll anchor survives the visit.
        render_bg_tail(f, app, area, task_id);
        return;
    }
    let focused_agent: Option<String> = match focused_row {
        Some(TaskRow::SubAgent(id)) => Some(id),
        _ => None,
    };
    // Scrollback fuse (design §3③): last frame's head over the ceiling —
    // drop the oldest rows BEFORE the drains below, so the Structural dirty
    // `drain_front` records lands in this frame's update (cold rebuild) and
    // `index_moves` translates any scroll anchor (design §5.2). Root only:
    // the cache only holds keyed (root) builds.
    if app.render_state.view_key.is_some() {
        let total_rows = app.render_state.head_chrome.len() + app.render_state.cache.total_rows();
        let (fuse_max, fuse_target) = (app.render_state.fuse_max, app.render_state.fuse_target);
        if total_rows > fuse_max {
            let excess = total_rows - fuse_target;
            let (drop_to, _) = app.render_state.cache.locate(excess - 1);
            if app.transcript.drain_front(drop_to + 1) > 0 {
                app.push_system("older output archived to session.log");
            }
        }
    }

    // Mid-flow moves since the last frame — the plan block's re-paste splices
    // its old rows out and re-appends at the tail (批4 #11). Both drains run
    // BEFORE the transcript borrow below (mut vs shared).
    let moves = app.transcript.take_index_moves();
    let dirty = app.transcript.take_dirty();
    let (transcript, is_sub_agent) = match &focused_agent {
        Some(id) => match app.sub_agent_transcripts.get(id) {
            Some(sub_transcript) => (sub_transcript.as_slice(), true),
            None => (app.transcript.output.as_slice(), false),
        },
        None => (app.transcript.output.as_slice(), false),
    };

    // Streaming tail: only pending PROSE still renders inline (markdown, as
    // before). A pending THOUGHT lives in the thinking panel inline at the
    // flow tail (8 placeholder rows — see the panel block below). A focused
    // child shows ITS live tail — the whole point of following a sub-agent
    // is watching it work.
    let tail_raw: Option<(String, LineKind)> = if is_sub_agent {
        let id = focused_agent
            .as_deref()
            .expect("is_sub_agent implies focus");
        app.child_stream_tail_raw(id)
    } else {
        app.streaming_tail_raw()
            .map(|(raw, kind)| (raw.to_string(), kind))
    };

    // Scroll anchor: the output line currently at the window top (PREVIOUS
    // frame's map) plus how far the head sits INSIDE that line's visual block.
    // `phi_tui::visual` owns the arithmetic: expanded thinking wraps one
    // OutputLine into dozens of rows, and the head routinely lands mid-block
    // (session 20260923: "can't scroll to the bottom after Ctrl+O"). Taken
    // BEFORE the map is truncated below — the published map is ground truth.
    let anchor = {
        let prev_total = app.visual_map.len();
        let prev_height = app.viewport.viewport_height.max(1);
        let prev_window = app.viewport.window_range(prev_total, prev_height);
        app.visual_map.anchor_at(prev_window.start)
    };

    // Design §19 (box handoff): while the boxed panel still holds the last
    // thought, its summary row stands down — the box IS the thought's face.
    // Fallback: when the panel cannot fit, the summary draws as usual. A
    // discrete build input, so it rides the view key.
    let held_row: Option<usize> = {
        let panel_fits = !app.show_thoughts
            && f.area().height >= MIN_PANEL_TERM_H
            && height >= (THINKING_PANEL_H + MIN_PANEL_HISTORY_ROWS) as usize;
        if panel_fits {
            app.held_thought_fold().map(|h| h.index)
        } else {
            None
        }
    };

    let theme = app.theme();
    let ctx = LineCtx {
        theme,
        width: app.transcript.wrap_width(),
        meta_budget: meta_row_budget(app),
        spinner: app.spinner_char(),
        show_thoughts: app.show_thoughts,
        audit_view: app.audit_view,
        result_tier: app.result_tier,
        thought_expand_hint: &app.copy.thought_expand_hint,
        result_expand_hint: &app.copy.result_expand_hint,
    };

    // --- committed head: view-keyed cache + dirty-channeled updates ---
    let view_key = ViewKey {
        width: ctx.width,
        show_thoughts: app.show_thoughts,
        audit_view: app.audit_view,
        result_tier: app.result_tier,
        held_row,
        theme,
    };
    let rev = app.transcript.rev();
    {
        // The map's rows past `map_head_rows` are last frame's tail chrome
        // (streaming prose, panel placeholders). Drop them before the head
        // is built: `append_head` pushes the new lines' rows at the map's
        // end, and the truncate seam below would otherwise keep the stale
        // tail rows and cut the real ones — the map then runs rows ahead of
        // the cache the screen paints and copy returns the next row's text
        // (20261209_b9d8df63). The anchor above was captured pre-truncate,
        // against the map the screen showed.
        app.visual_map.truncate(app.render_state.map_head_rows);
        let state = &mut app.render_state;
        let stale_view = is_sub_agent || state.view_key != Some(view_key);
        let stale_rev =
            state.built_rev != rev || state.built_len != transcript.len() || state.map_stale;
        if stale_view {
            // Cold: view inputs changed (or a child's unkeyed Vec). Every
            // cached row is tinted/flowed by the old inputs — drop them all.
            state.cache.clear();
            state.head_chrome.clear();
            // The focused child view opens on its task (2026-11-28): a
            // visible anchor row so the transcript never starts in the void.
            // Render chrome, never committed to the record.
            if is_sub_agent
                && let Some(id) = focused_agent.as_deref()
                && let Some(sub) = app.sub_agents.get(id)
            {
                let anchor = format!("subagent started: {}", sub.name);
                state.head_chrome.push(CachedRow {
                    styled: Line::from(Span::styled(
                        anchor.clone(),
                        style_for(LineKind::System, theme),
                    )),
                    text: anchor,
                    seam: phi_tui::visual::Seam::Break,
                    mapped: false,
                    lead: 0,
                });
            }
            rebuild_head(&mut app.visual_map, state, transcript, &ctx, held_row);
            state.builds += 1;
        } else if stale_rev {
            match dirty {
                phi_tui::transcript::Dirty::Structural => {
                    state.cache.clear();
                    rebuild_head(&mut app.visual_map, state, transcript, &ctx, held_row);
                    state.builds += 1;
                }
                phi_tui::transcript::Dirty::Rows(rows) => {
                    for i in rows {
                        state.cache.drop_line(i);
                    }
                    rebuild_head(&mut app.visual_map, state, transcript, &ctx, held_row);
                    state.builds += 1;
                }
                phi_tui::transcript::Dirty::Clean => {
                    let built = state.built_len;
                    if transcript.len() > built && fold_boundary_safe(transcript, built) {
                        append_head(
                            &mut app.visual_map,
                            state,
                            transcript,
                            &ctx,
                            held_row,
                            built,
                        );
                        state.appends += 1;
                    } else {
                        rebuild_head(&mut app.visual_map, state, transcript, &ctx, held_row);
                        state.builds += 1;
                    }
                }
            }
        }
        // A child view stores `None`: its Vec has no revision, so the next
        // frame (root or child) must not treat this head as reusable.
        state.view_key = if is_sub_agent { None } else { Some(view_key) };
        state.built_rev = rev;
        state.built_len = transcript.len();
        state.map_stale = false;
        // The map's ACTUAL head rows (tail chrome dropped above): comparing
        // this against the cache's totals below is a real invariant — a
        // build that pushed a different number of rows than the cache holds
        // is caught before any press or copy can read the mismatch.
        state.map_head_rows = app.visual_map.len();
    }

    // The map's tail region is per-frame chrome — drop last frame's and
    // rebuild it. The committed head above stands.
    let head_chrome_rows = app.render_state.head_chrome.len();
    let committed_rows = head_chrome_rows + app.render_state.cache.total_rows();
    // The truncate seam must land exactly at the map's head end. If the
    // cache's rows moved without a map build (a tail-era rendering surviving
    // into a committed cache), the stale rows would sit where the copy reads
    // and the screen shows something else (2026-12-08 row-shift). Rebuild.
    if app.render_state.map_head_rows != committed_rows {
        app.render_state.drift_reports += 1;
        let reports = app.render_state.drift_reports;
        tracing::warn!(
            map_head = app.render_state.map_head_rows,
            committed_rows,
            reports,
            "map head out of step with cache; rebuilding head"
        );
        // Detail dump (forensics 2026-12-10): name the rows the cache holds
        // beyond the transcript — a stale entry left by a splice that shrank
        // the transcript without draining the cache is the prime suspect for
        // a permanent deficit. First three reports, then every 500th.
        if reports <= 3 || reports.is_multiple_of(500) {
            let stale: Vec<String> = (transcript.len()..app.render_state.cache.line_count())
                .map(|i| {
                    let head = app
                        .render_state
                        .cache
                        .rows_at(i)
                        .and_then(|rows| rows.first())
                        .map(|row| row.text.chars().take(40).collect::<String>())
                        .unwrap_or_default();
                    format!("{i}:{}:{head:?}", app.render_state.cache.row_count(i))
                })
                .collect();
            tracing::warn!(
                transcript_len = transcript.len(),
                cache_lines = app.render_state.cache.line_count(),
                cache_total = app.render_state.cache.total_rows(),
                head_chrome = head_chrome_rows,
                map_len = app.visual_map.len(),
                stale = %stale.join(" | "),
                "map/cache drift detail (forensics 2026-12-10)"
            );
        }
        rebuild_head(
            &mut app.visual_map,
            &mut app.render_state,
            transcript,
            &ctx,
            held_row,
        );
        app.render_state.map_head_rows = app.visual_map.len();
    }
    app.visual_map.truncate(committed_rows);
    let mut tail_lines: Vec<Line> = Vec::new();

    // --- streaming tail (prose only) ---
    if let Some((raw, LineKind::Normal)) = &tail_raw {
        // Same wrap contract as the committed markdown path: the live tail is
        // uncommitted prose, and clipping it hides the end of an in-flight
        // answer until it commits. Rows carry their wrap seams so a drag that
        // copies mid-stream rejoins what the wrap split (what you see). The
        // column model rides along — the block-head dot and the text column
        // indent — so committing the message does not shift the rows.
        let width = app.transcript.wrap_width();
        let inner = width.saturating_sub(2).max(20);
        let md_lines = render_markdown_with(raw, Some(inner), app.theme().code);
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
                app.visual_map
                    .push_unselectable_seamed(line_plain_text(&styled), seam, 2);
                tail_lines.push(styled);
            }
        }
    }

    // In-flight thinking: two presentations behind Ctrl+O (`show_thoughts`),
    // one toggle flipping both live thinking AND history thoughts together.
    // Loose (on): stream every wrapped row of the thought straight into the
    // flow — print as it thinks, no box — history thoughts expand alongside.
    // Children carry `[{agent}] ` on the first row (loose has no panel title
    // to name the author). Boxed (off, default): fixed-height TailPanel on
    // placeholder rows at the flow tail, so scroll accounting treats it like
    // content. The bordered widget is overlaid only when the whole box fits
    // inside the visible window; a box cut by the window edge is left blank.
    let panel: Option<ThinkingPanelState> = if app.show_thoughts {
        if let Some(state) = app.thinking_panel_state() {
            let base = style_for(LineKind::Thought, theme);
            let agent_prefix = state
                .agent
                .as_ref()
                .map(|a| format!("[{a}] "))
                .unwrap_or_default();
            for (n, row) in state.lines.iter().enumerate() {
                // Attribution rides the first row only (tool-line convention).
                // Re-wrap just that row so the prefix cannot overflow the pane.
                if n == 0 && !agent_prefix.is_empty() {
                    for (wrapped, seam) in wrap_line_rows(
                        Line::from(Span::styled(format!("  {agent_prefix}{row}"), base)),
                        app.transcript.wrap_width(),
                    ) {
                        app.visual_map
                            .push_unselectable_seamed(line_plain_text(&wrapped), seam, 2);
                        tail_lines.push(wrapped);
                    }
                    continue;
                }
                // The text column indent (col 2) — same slot the committed
                // expanded thought sits on, so the handoff does not shift.
                let display = format!("  {row}");
                app.visual_map.push_unselectable_seamed(
                    display.clone(),
                    phi_tui::visual::Seam::Break,
                    2,
                );
                tail_lines.push(Line::from(Span::styled(display, base)));
            }
        }
        None
    } else {
        app.thinking_panel_state().filter(|_| {
            app.thinking_panel_wanted()
                && f.area().height >= MIN_PANEL_TERM_H
                && height >= (THINKING_PANEL_H + MIN_PANEL_HISTORY_ROWS) as usize
        })
    };
    let panel_flow_start = committed_rows + tail_lines.len();
    if panel.is_some() {
        for _ in 0..THINKING_PANEL_H {
            app.visual_map.push_unselectable(String::new());
            tail_lines.push(Line::default());
        }
    }

    // Visible window respecting scroll_offset and follow_bottom. The anchor
    // (top of frame) was captured in the pre-splice numbering, so it
    // translates through `moves`; a move that nets rows out must not trip the
    // tail-shrink hold (`set_visible_moved`).
    let total = app.visual_map.len();
    let preferred_head = {
        let map = &app.visual_map;
        anchor.and_then(|a| map.resolve_anchor(a.translate(&moves)))
    };
    if moves.is_empty() {
        app.viewport
            .set_visible_anchored(total, height, preferred_head);
    } else {
        app.viewport
            .set_visible_moved(total, height, preferred_head);
    }
    // 钉尾（B）：思考框坐在流水尾部的占位行上，必须在窗内。尾缩冻结
    // （收框时的 hold）会把 follow_bottom 摘掉、冻住窗口头，下一段思考的
    // 就被甩到窗外——一帧有框一帧留白。只在读者本来就在底部时钉：
    // 上翻看历史的人不抢他的位置（框随内容滚走是既有设计）。
    if panel.is_some() && app.viewport.scroll_offset == 0 && !app.viewport.pin_top {
        app.viewport.pin_tail();
    }
    let window = app.viewport.window_range(total, height);
    // Hit-test seam: mouse coordinates describe THIS frame — the one about
    // to be painted. A viewport move that has not been drawn yet (a wheel
    // tick coalesced into the press's input batch) must not shift what a
    // press selects.
    app.painted_window = Some(window.clone());

    // The panel's screen rect = where its placeholder rows land in the window.
    let panel_rect = if panel.is_some()
        && window.start <= panel_flow_start
        && panel_flow_start + THINKING_PANEL_H as usize <= window.end
    {
        Some(Rect {
            x: area.x,
            y: area.y + (panel_flow_start - window.start) as u16,
            // The box shares the tool rows' width budget (the meta row
            // ceiling) so it ends at the same right edge they do — the Shell
            // rows' width logic, auto-adapting to the window.
            width: meta_row_width(app).min(area.width as usize) as u16,
            height: THINKING_PANEL_H,
        })
    } else {
        None
    };

    // Materialize the visible window only (design §8: O(height) per frame).
    // Head rows come from the cache, tail rows from this frame's chrome.
    let vbase = window.start;
    let mut visible: Vec<Line> = Vec::with_capacity(window.len().max(1));
    for abs in window.clone() {
        let row = if abs < head_chrome_rows {
            app.render_state.head_chrome[abs].styled.clone()
        } else if abs < committed_rows {
            let (ln, off) = app.render_state.cache.locate(abs - head_chrome_rows);
            // Fill on demand: LRU may have dropped this line's rows. The
            // layout tables of the last walk make the re-render identical.
            if app.render_state.cache.rows_at(ln).is_none() {
                let layout = layout_for(
                    ln,
                    &app.render_state.opens,
                    &app.render_state.fold,
                    held_row,
                );
                let rows = line_rows(&transcript[ln], &layout, &ctx);
                app.render_state.row_renders += 1;
                // Invariant (design §5): a re-fill reproduces the recorded
                // row count — the map's numbering is 1:1 with the cache. A
                // differing count re-slices the prefix under the map (the
                // copy reads the map's texts, the screen shows the cache's
                // rows), so flag it and let the next frame rebuild the head.
                if let Some(recorded) = app.render_state.cache.line_row_count(ln)
                    && recorded != rows.len()
                {
                    tracing::warn!(
                        line = ln,
                        recorded,
                        rerendered = rows.len(),
                        "cache re-fill changed a line's row count; marking map stale"
                    );
                    app.render_state.map_stale = true;
                }
                app.render_state.cache.set_rows(ln, rows);
            }
            app.render_state.cache.touch(ln);
            match app.render_state.cache.rows_at(ln) {
                Some(rows) => rows.get(off).map(|r| r.styled.clone()).unwrap_or_default(),
                None => Line::default(),
            }
        } else {
            tail_lines
                .get(abs - committed_rows)
                .cloned()
                .unwrap_or_default()
        };
        visible.push(row);
    }
    app.render_state.materialized = visible.len();

    // Visible-slice forensics (2026-12-10 row-repeat incident). Log-only,
    // three detectors — a hit is the disease caught in the act and the dump
    // must name the source without a debugger: (1) the painted slice must
    // agree row-for-row with the visual map (copy reads the map, the screen
    // shows the cache — a divergence is that split); (2) one row must never
    // repeat across consecutive window rows (the incident's face); (3) each
    // hit row dumps its source facts — cache locate, cache row text, the
    // transcript line's text — so a content shift, a stale cache entry and a
    // clamped lookup each read differently in the log.
    {
        let painted: Vec<String> = visible.iter().map(line_plain_text).collect();
        let map_texts = app.visual_map.texts();
        let diverged: Vec<usize> = painted
            .iter()
            .enumerate()
            .filter(|(j, text)| match map_texts.get(vbase + j) {
                Some(map) => row_text_diverges(map, text),
                None => true,
            })
            .map(|(j, _)| vbase + j)
            .collect();
        let mut repeats: Vec<usize> = Vec::new();
        for j in 2..painted.len() {
            if !painted[j].is_empty()
                && painted[j] == painted[j - 1]
                && painted[j - 1] == painted[j - 2]
            {
                repeats.push(vbase + j);
            }
        }
        if !diverged.is_empty() || !repeats.is_empty() {
            // Throttled sink: a storm must read as one case file, not a flood
            // (20261231_6c77118a burned two log rotations in a minute during
            // the crime window). The detector still runs every frame — only
            // the dump build + WARN are gated.
            static SEEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = SEEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if n < 8 || n.is_multiple_of(200) {
                let mut sample: Vec<usize> = vec![vbase, vbase + painted.len().saturating_sub(1)];
                sample.extend(diverged.iter().copied().take(2));
                sample.extend(repeats.iter().copied().take(2));
                sample.sort_unstable();
                sample.dedup();
                let mut dump = String::new();
                for abs in sample {
                    if abs >= vbase + painted.len() {
                        continue;
                    }
                    let j = abs - vbase;
                    // Both sides of the ledger, named: the cache row the screen
                    // shows and the map row the copy reads. Without `map_text` a
                    // split names only one side and conviction is impossible
                    // (2026-12-27's review gap).
                    let truncate = |s: &str| s.chars().take(32).collect::<String>();
                    let map_text = map_texts.get(abs).map(|t| truncate(t)).unwrap_or_default();
                    let src = if abs < head_chrome_rows {
                        "head_chrome".to_string()
                    } else if abs < committed_rows {
                        let (ln, off) = app.render_state.cache.locate(abs - head_chrome_rows);
                        format!(
                            "cache(ln={ln},off={off},rows={})",
                            app.render_state.cache.row_count(ln)
                        ) + &format!(
                            " row_text={:?} transcript_text={:?}",
                            app.render_state
                                .cache
                                .rows_at(ln)
                                .and_then(|rows| rows.get(off))
                                .map(|row| truncate(&row.text))
                                .unwrap_or_default(),
                            transcript
                                .get(ln)
                                .map(|line| truncate(&line.text))
                                .unwrap_or_default()
                        )
                    } else {
                        "tail".to_string()
                    };
                    dump.push_str(&format!(
                        "\n  abs={abs} {src} map_text={:?} painted={:?}",
                        map_text,
                        painted[j].chars().take(48).collect::<String>()
                    ));
                }
                tracing::warn!(
                    window = ?(vbase..vbase + painted.len()),
                    committed_rows,
                    map_len = app.visual_map.len(),
                    cache_total = app.render_state.cache.total_rows(),
                    cache_lines = app.render_state.cache.line_count(),
                    transcript_len = transcript.len(),
                    diverged = ?diverged,
                    repeats = ?repeats,
                    rows = %dump,
                    "visible slice forensics: painted rows diverge from the map or repeat"
                );
                crate::emission::dump_on_hit("visible-slice");
            }
        }
    }

    // LRU (design §3③): keep the window ± two screens of lines warm; the
    // rest lose their rendered rows (counts stand — offsets never move).
    if app.render_state.view_key.is_some() {
        let cache_lo = vbase.saturating_sub(head_chrome_rows);
        let cache_hi = window.end.saturating_sub(head_chrome_rows);
        let margin = height * 2;
        let keep = cache_lo.saturating_sub(margin)
            ..(cache_hi + margin).min(app.render_state.cache.line_count());
        app.render_state.cache.evict_to_budget(keep);
    }

    // Selection styling is a paint-time concern: cached rows stay
    // selection-free (a build cache must not freeze a stale highlight), and
    // the highlight lands on the visible slice keyed by absolute visual row.
    // The Running-row spinner is the same class of live glyph — wall-clock,
    // so it is patched here instead of poisoning the view key (design §5.1).
    for (j, row) in visible.iter_mut().enumerate() {
        let abs = vbase + j;
        apply_selection(row, app, abs);
        let is_running_head = app.visual_map.output_at(abs).is_some_and(|idx| {
            idx < transcript.len()
                && transcript[idx].tool_state == Some(ToolState::Running)
                && (abs == 0 || app.visual_map.output_at(abs - 1) != Some(idx))
        });
        if is_running_head && let Some(span) = row.spans.first_mut() {
            // Repaint the marker slot (frame + pad), not the bare frame —
            // the slot is what keeps the name on the text column.
            span.content = crate::render::marker_slot(app.spinner_char()).into();
        }
    }

    // No border/title — the transcript flows freely (Claude Code style); the
    // composer's own box is the visual boundary between output and input.
    // Policy-width paint (not `Paragraph`): rows are laid out in
    // `phi_tui::width` columns and must land in those columns — strict
    // `unicode-width` painting slid every ambiguous glyph's row sideways
    // (table borders zigzagged, session 20261225_83f75a6f).
    phi_tui::paint::paint_lines(f.buffer_mut(), area, &visible);

    if let (Some(rect), Some(state)) = (panel_rect, &panel) {
        f.render_widget(Clear, rect);
        render_thinking_panel(
            f,
            app,
            rect,
            &state.lines,
            state.agent.as_deref(),
            state.chars,
            state.elapsed_secs,
        );
    }
}

/// Do the map's row text and the painted row text disagree as *text*?
///
/// Trailing whitespace is chrome, not text: an add/del diff row carries a
/// full-bleed band — a pad span to the right edge (`output_line_rows`) — in
/// its styled line, while the copy ledger rightly records the clean text.
/// Comparing the strings raw flagged every banded row as a divergence and
/// the 20261231_6c77118a storm burned two log rotations on it.
fn row_text_diverges(map: &str, painted: &str) -> bool {
    map.trim_end() != painted.trim_end()
}

#[cfg(test)]
mod tests {
    use super::row_text_diverges;

    #[test]
    fn band_padding_is_chrome_not_a_divergence() {
        // 20261231_6c77118a's [1529, 1530]: a banded diff row's painted text
        // is the ledger text plus the band's trailing pad.
        assert!(!row_text_diverges(
            "    149 -            \"--approval auto --autonomous\"",
            "    149 -            \"--approval auto --autonomous\"     "
        ));
    }

    #[test]
    fn a_real_text_split_still_diverges() {
        assert!(row_text_diverges(
            "    149 -            \"--approval",
            "    149 -            \"--approval auto --autonomo"
        ));
    }
}
