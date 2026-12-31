//! Committed-transcript render state: cache key, dirty channels, accounting.
//!
//! The committed head is rebuilt only when its inputs move (the view key) or
//! its content moves (the transcript's dirty channel). The row cache holds
//! each line's visual contribution (1:1 with the visual map), so a warm walk
//! re-renders only rows whose cache entry is gone. What a row IS stays with
//! the renderer — this module only remembers what was built and how.

use phi_tui::row_cache::RowCache;

use crate::app::ResultTier;
use crate::theme::Theme;

use super::layout::CachedRow;

/// Discrete inputs of one committed build (design §5.1). A mismatch means
/// cold rebuild. The wall-clock spinner is deliberately NOT a key (it would
/// rebuild every 168ms mid-tool-call); Running rows get their glyph patched
/// at slice time instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ViewKey {
    /// Wrap width the rows were rendered at.
    pub width: usize,
    /// Ctrl+O: loose thinking + unfolded user messages.
    pub show_thoughts: bool,
    /// `/audit`: process rows become visible.
    pub audit_view: bool,
    /// Result payload tier (meta-row budget).
    pub result_tier: ResultTier,
    /// Resolved thinking-hold suppression (`held_thought_fold`'s row index).
    pub held_row: Option<usize>,
    /// Palette (a theme switch re-tints every row).
    pub theme: Theme,
}

/// Cross-frame render buffers and build accounting.
pub(crate) struct RenderState {
    /// View key the cache head was built under. `None` = unkeyed build (a
    /// sub-agent view: its transcript is a plain `Vec`, no revision).
    pub view_key: Option<ViewKey>,
    /// Transcript revision the head reflects.
    pub built_rev: u64,
    /// Transcript length the head reflects.
    pub built_len: usize,
    /// A cache re-fill changed a line's row count outside a map build — the
    /// map's numbering no longer matches the cache, so the next frame must
    /// rebuild the head (2026-12-08 selection row-shift).
    pub map_stale: bool,
    /// Row count of the visual map's committed head after its build (tail
    /// chrome excluded). It is where the next frame drops the tail before
    /// building, and what the map-vs-cache guard compares: when it stops
    /// matching the cache's totals, the truncate seam would keep stale
    /// tail-era rows in the map — rebuild instead (20261209_b9d8df63).
    pub map_head_rows: usize,
    /// Forensics throttle for the map/cache drift report (2026-12-10): the
    /// detail dump rides the first few reports and then every 500th, so a
    /// stuck drift names its stale rows once instead of every frame.
    pub drift_reports: u64,
    /// Chrome rows that stand BEFORE the cached head (the focused child
    /// view's "subagent started" anchor). They shift `locate` by their count.
    pub head_chrome: Vec<CachedRow>,
    /// Per-line visual contributions, 1:1 with the committed part of the
    /// visual map. `RowCache::locate` maps visual rows to source rows.
    pub cache: RowCache<CachedRow>,
    /// Block-spacer table of the last walk (layout fill on demand).
    pub opens: Vec<bool>,
    /// Fold plan of the last walk.
    pub fold: super::layout::FoldPlan,
    /// Full walks (cold or warm) so far (test accounting, design §8).
    pub builds: u64,
    /// Incremental append walks so far.
    pub appends: u64,
    /// Lines actually rendered (cache misses) — the expensive counter.
    pub row_renders: u64,
    /// Rows materialized into the visible slice on the last frame.
    pub materialized: usize,
    /// Scrollback fuse: the head is drained past this many visual rows.
    pub fuse_max: usize,
    /// The fuse drains down to this many visual rows.
    pub fuse_target: usize,
}

/// Default fuse ceiling/target (design §3③) and cache budget.
pub(crate) const FUSE_MAX_ROWS: usize = 200_000;
pub(crate) const FUSE_TARGET_ROWS: usize = 180_000;
pub(crate) const CACHE_BUDGET_ROWS: usize = 20_000;

impl RenderState {
    pub fn new() -> Self {
        Self {
            view_key: None,
            built_rev: 0,
            built_len: 0,
            map_stale: false,
            map_head_rows: 0,
            drift_reports: 0,
            head_chrome: Vec::new(),
            cache: RowCache::with_budget(CACHE_BUDGET_ROWS),
            opens: Vec::new(),
            fold: super::layout::FoldPlan::empty(),
            builds: 0,
            appends: 0,
            row_renders: 0,
            materialized: 0,
            fuse_max: FUSE_MAX_ROWS,
            fuse_target: FUSE_TARGET_ROWS,
        }
    }
}

impl Default for RenderState {
    fn default() -> Self {
        Self::new()
    }
}
