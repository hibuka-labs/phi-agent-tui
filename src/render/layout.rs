//! Layout rows: what each transcript line contributes to the visual flow.
//!
//! A line's visual contribution is content rows (markdown, diffs, tool meta
//! — see `content_rows`) plus its neighbor-dependent chrome: the block
//! spacer before it, and the fold that collapses a long user message to its
//! head rows + one marker + its tail rows. One function decides the whole
//! contribution so the row cache can store it 1:1 with the visual map —
//! `RowCache::locate` then maps any visual row to its source row exactly.
//!
//! Neighbor effects are baked in at fill time (design §5.1): a splice or
//! view change re-fills everything, an append fills only the new lines.

use super::*;

/// One visual row of the committed flow, as the cache stores it.
pub(crate) struct CachedRow {
    pub styled: Line<'static>,
    pub text: String,
    pub seam: phi_tui::visual::Seam,
    /// `true` → the map row points at its output line (selectable);
    /// `false` → chrome (block spacer), unselectable.
    pub mapped: bool,
    /// Row-head display chrome cells — copy drops them (see
    /// [`phi_tui::visual::VisualMap::lead_at`]).
    pub lead: usize,
}

impl CachedRow {
    fn chrome(styled: Line<'static>) -> Self {
        Self {
            styled,
            text: String::new(),
            seam: phi_tui::visual::Seam::Break,
            mapped: false,
            lead: 0,
        }
    }

    fn from_content(row: ContentRow) -> Self {
        Self {
            styled: row.styled,
            text: row.text,
            seam: row.seam,
            mapped: true,
            lead: row.lead,
        }
    }
}

/// Per-line layout inputs on top of the shared [`LineCtx`].
pub(super) struct LineLayout {
    /// Block spacer before this line (opens a block; never line 0).
    pub spacer: bool,
    /// This line IS the fold marker: it contributes only the marker row,
    /// standing where the hidden middle of a long user message starts.
    pub fold_marker: Option<usize>,
    /// This line is folded away entirely (inside the hidden middle).
    pub fold_skip: bool,
    /// The boxed panel holds this thought — its content stands down.
    pub is_held: bool,
}

/// The full visual contribution of one transcript line. Empty = hidden.
pub(super) fn line_rows(
    line: &phi_tui::lines::OutputLine<ShellToken>,
    layout: &LineLayout,
    ctx: &LineCtx<'_>,
) -> Vec<CachedRow> {
    if layout.fold_skip {
        return Vec::new();
    }
    if line.process && !ctx.audit_view {
        return Vec::new();
    }
    if let Some(hidden) = layout.fold_marker {
        // ASCII `...`: `…` is CJK-width-unsafe (render_tests.rs). The marker
        // replaces this line's rows entirely (it stands where the middle
        // was cut), so no spacer and no content leak around it.
        let hint = format!("... +{hidden} lines hidden (Ctrl+O expand)");
        let styled = Line::from(Span::styled(
            hint.clone(),
            Style::default().fg(ctx.theme.faint),
        ));
        return vec![CachedRow {
            styled,
            text: hint,
            seam: phi_tui::visual::Seam::Break,
            mapped: true,
            lead: 0,
        }];
    }
    let mut out: Vec<CachedRow> = Vec::new();
    if layout.spacer {
        out.push(CachedRow::chrome(Line::default()));
    }
    for row in content_rows(line, layout.is_held, ctx) {
        out.push(CachedRow::from_content(row));
    }
    out
}

/// Which lines open a block (spacer before). Pure transcript shape.
pub(super) fn opens_table(transcript: &[phi_tui::lines::OutputLine<ShellToken>]) -> Vec<bool> {
    let mut v = Vec::with_capacity(transcript.len());
    let mut prev: Option<&phi_tui::lines::OutputLine<ShellToken>> = None;
    for line in transcript.iter() {
        v.push(prev.is_none_or(|p| opens_block(p, line)));
        prev = Some(line);
    }
    v
}

/// The user-message fold (#8): long input collapses to `USER_FOLD_HEAD`
/// rows, one marker, and `USER_FOLD_TAIL` rows (constants in `render/mod.rs`).
/// `Ctrl+O` (`show_thoughts`) unfolds everything. Render-time only — the
/// transcript keeps every row.
pub(crate) struct FoldPlan {
    /// On the marker line: `Some(hidden)` — the row contributes only the marker.
    pub marker: Vec<Option<usize>>,
    /// Lines folded away entirely (the hidden middle).
    pub skip: Vec<bool>,
}

impl FoldPlan {
    pub(crate) fn empty() -> Self {
        Self {
            marker: Vec::new(),
            skip: Vec::new(),
        }
    }
}

pub(super) fn fold_plan(
    transcript: &[phi_tui::lines::OutputLine<ShellToken>],
    show_thoughts: bool,
) -> FoldPlan {
    let committed = transcript.len();
    let mut plan = FoldPlan {
        marker: vec![None; committed],
        skip: vec![false; committed],
    };
    if show_thoughts {
        return plan;
    }
    let mut i = 0;
    while i < committed {
        if transcript[i].kind != LineKind::User || transcript[i].original.is_none() {
            i += 1;
            continue;
        }
        let start = i;
        let mut end = i + 1;
        while end < committed
            && transcript[end].kind == LineKind::User
            && transcript[end].original.is_none()
        {
            end += 1;
        }
        if end - start > USER_FOLD_THRESHOLD {
            let head_end = start + USER_FOLD_HEAD;
            let tail_start = end - USER_FOLD_TAIL;
            // The marker stands ON the first hidden row and replaces it;
            // rows between it and the tail vanish.
            plan.marker[head_end] = Some(tail_start - head_end);
            plan.skip[(head_end + 1)..tail_start].fill(true);
        }
        i = end;
    }
    plan
}

/// The [`LineLayout`] for line `i` from the tables (O(1)).
pub(super) fn layout_for(
    i: usize,
    opens: &[bool],
    fold: &FoldPlan,
    held_row: Option<usize>,
) -> LineLayout {
    LineLayout {
        spacer: i > 0 && opens.get(i).copied().unwrap_or(false),
        fold_marker: fold.marker.get(i).copied().flatten(),
        fold_skip: fold.skip.get(i).copied().unwrap_or(false),
        is_held: held_row == Some(i),
    }
}
