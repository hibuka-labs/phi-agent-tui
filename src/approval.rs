//! The approval mode vocabulary: what the next tool call does, and the shared
//! live switch between the TUI (Shift+Tab) and the product's approval gate.
//!
//! Mechanism half of the approval mechanism/policy split (design §5.1,
//! discovery 6): the mode switch and its status-bar badge live here because the
//! shell flips and renders them; the grading tables, risk copy and the ledger
//! (`classify_command`, `SAFE_PREFIXES`, `LiveApprovalGate`, …) stay product —
//! a product decides *what* needs approval, the shell only carries *how the
//! user steers the ask level*.

use std::sync::atomic::{AtomicU8, Ordering};

// The approval queue item is engine vocabulary — re-exported so shell call
// sites name one module for the whole interaction surface.
pub use phi_agent::ApprovalItem;

/// Runtime approval mode — what the next tool call does.
///
/// The UI (Shift+Tab) flips it through [`ApprovalModeSwitch`]; the gate reads
/// it on every tool call, so a flip takes effect immediately.
///
/// **Deliberately no `Ord`/`PartialOrd`** — claw-code `permissions.rs`
/// lesson, pinned verbatim: 「故意不 derive Ord——enum 变体插入位置会静默重排
/// 权限阶梯，编译不报错、权限悄悄变」. `derive(Ord)` ranks by declaration
/// position, so inserting a variant between the existing ones silently
/// re-orders every comparison: nothing fails to compile, and the permission
/// ladder quietly changes meaning. Two related traps sit next to it: the
/// `#[repr(u8)]` discriminants below are a *wire* value for the atomic
/// switch and run `Auto(0) < Ask(1) < Deny(2)` — the **reverse** of
/// privilege — so ordering by `as u8` re-ranks the ladder too; and a
/// hand-rolled `match (a, b)` pair encoding "stricter" is invisible to any
/// guard. Every "take the stricter mode" / inheritance comparison must go
/// through [`RuntimeApprovalMode::privilege_rank`] — the one legal ordering.
/// Rust has no negative trait assertion ("must not derive Ord" cannot be
/// tested), so the defence is this pin plus the sweep and source-scan tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum RuntimeApprovalMode {
    /// Every tool call auto-approves (the policy short-circuits to `None`).
    Auto = 0,
    /// Writes and risky shell prompt; reads pass. The interactive default.
    Ask = 1,
    /// Writes and risky shell are rejected. CLI startup mode only — Shift+Tab
    /// leaves it (first press enters `ask`), it is not a cycle stop.
    Deny = 2,
}

impl RuntimeApprovalMode {
    /// Parse a CLI `--approval` value. Unknown values fall back to `auto`
    /// (matches the historical `build_approval` fallback).
    pub fn parse(s: &str) -> Self {
        match s {
            "ask" => Self::Ask,
            "deny" => Self::Deny,
            _ => Self::Auto,
        }
    }

    /// The one legal ordering of the ladder — by privilege (how much runs
    /// without a prompt): `deny = 0 < ask = 1 < auto = 2`.
    ///
    /// "Take the stricter mode" and inheritance logic compare ranks — never
    /// declaration order, never the `as u8` discriminants (which run the
    /// other way), never a hand-rolled `match` pair. See the enum docs for
    /// why (claw-code pin).
    pub fn privilege_rank(self) -> u8 {
        match self {
            Self::Deny => 0,
            Self::Ask => 1,
            Self::Auto => 2,
        }
    }

    // The status-bar badge wording is product copy — `ApprovalCopy::mode_badge`
    // (T14); the severity color is shell mechanism (render::render_status).
}

/// Shared live switch between the TUI (Shift+Tab) and the approval gate.
///
/// One `Arc` handed to both sides: the UI flips it, the gate reads it per
/// tool call. No locks in the hot path (`AtomicU8`), no channel — the mode is
/// a single byte of shared state.
#[derive(Debug)]
pub struct ApprovalModeSwitch {
    mode: AtomicU8,
}

impl ApprovalModeSwitch {
    pub fn new(initial: RuntimeApprovalMode) -> Self {
        Self {
            mode: AtomicU8::new(initial as u8),
        }
    }

    pub fn get(&self) -> RuntimeApprovalMode {
        match self.mode.load(Ordering::SeqCst) {
            1 => RuntimeApprovalMode::Ask,
            2 => RuntimeApprovalMode::Deny,
            _ => RuntimeApprovalMode::Auto,
        }
    }

    pub fn set(&self, mode: RuntimeApprovalMode) {
        self.mode.store(mode as u8, Ordering::SeqCst);
    }

    /// Shift+Tab cycle: `auto` ⇄ `ask`. `deny` is a CLI startup mode, not a
    /// cycle stop — the first press leaves it for `ask`.
    pub fn cycle_auto_ask(&self) -> RuntimeApprovalMode {
        let next = match self.get() {
            RuntimeApprovalMode::Auto => RuntimeApprovalMode::Ask,
            RuntimeApprovalMode::Ask => RuntimeApprovalMode::Auto,
            RuntimeApprovalMode::Deny => RuntimeApprovalMode::Ask,
        };
        self.set(next);
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cycle_leaves_the_startup_brake() {
        let switch = ApprovalModeSwitch::new(RuntimeApprovalMode::Deny);
        assert_eq!(switch.cycle_auto_ask(), RuntimeApprovalMode::Ask);
        assert_eq!(switch.cycle_auto_ask(), RuntimeApprovalMode::Auto);
    }

    #[test]
    fn unknown_cli_values_fall_back_to_auto() {
        assert_eq!(
            RuntimeApprovalMode::parse("nope"),
            RuntimeApprovalMode::Auto
        );
        assert_eq!(RuntimeApprovalMode::parse("ask"), RuntimeApprovalMode::Ask);
    }

    // ── Privilege-ladder defence (G-security §3.1) ─────────────────────────

    /// Every variant, hardest privilege first. [`ladder_is_fully_mapped`]'s
    /// match is exhaustive on purpose: adding a variant breaks its compile,
    /// which forces this table — and the sweep below — to see the new rung.
    const LADDER: [RuntimeApprovalMode; 3] = [
        RuntimeApprovalMode::Deny,
        RuntimeApprovalMode::Ask,
        RuntimeApprovalMode::Auto,
    ];

    fn ladder_is_fully_mapped(m: RuntimeApprovalMode) {
        match m {
            RuntimeApprovalMode::Deny | RuntimeApprovalMode::Ask | RuntimeApprovalMode::Auto => {}
        }
    }

    /// Rank is a total order over the full ladder: reflexive, antisymmetric,
    /// transitive — and exactly `deny(0) < ask(1) < auto(2)`.
    #[test]
    fn privilege_rank_is_a_total_order_over_every_variant() {
        for a in LADDER {
            ladder_is_fully_mapped(a);
            assert!(a.privilege_rank() <= a.privilege_rank(), "reflexive");
            for b in LADDER {
                let (ra, rb) = (a.privilege_rank(), b.privilege_rank());
                if ra <= rb && rb <= ra {
                    assert_eq!(a, b, "antisymmetric");
                }
                assert_eq!(ra == rb, a == b, "rank ties exactly on the same variant");
                for c in LADDER {
                    if ra <= rb && rb <= c.privilege_rank() {
                        assert!(ra <= c.privilege_rank(), "transitive");
                    }
                }
            }
        }
        assert_eq!(RuntimeApprovalMode::Deny.privilege_rank(), 0);
        assert_eq!(RuntimeApprovalMode::Ask.privilege_rank(), 1);
        assert_eq!(RuntimeApprovalMode::Auto.privilege_rank(), 2);
    }

    // ── Grep guard: comparison stays on privilege_rank ─────────────────────

    // Needles are split so the scanner's own source never carries the type
    // name next to an ordering needle — a grep guard must not flag itself.
    const TYPE_NEEDLE: &str = concat!("Runtime", "ApprovalMode");
    const SWITCH_NEEDLE: &str = concat!("ApprovalMode", "Switch");
    const RANK_NEEDLE: &str = "privilege_rank";
    const ORD_NEEDLE: &str = "Ord";
    const AS_U8_NEEDLE: &str = "as u8";
    const ORDERING_HELPERS: [&str; 6] = [
        ".cmp(",
        ".partial_cmp(",
        ".max(",
        ".min(",
        ".clamp(",
        "std::cmp",
    ];

    /// `derive(Ord)` would rank by declaration position (claw-code pin on the
    /// enum); Rust has no negative trait assertion, so the derive block is
    /// guarded by grep instead.
    #[test]
    fn the_ladder_never_derives_ord() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("approval.rs");
        let source = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = source.lines().collect();
        let enum_at = lines
            .iter()
            .position(|l| l.contains("pub enum ") && l.contains(TYPE_NEEDLE))
            .expect("the ladder enum definition not found");
        for line in lines[..enum_at].iter().rev() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("#[") {
                assert!(
                    !trimmed.contains(ORD_NEEDLE),
                    "the ladder must not derive Ord/PartialOrd (claw-code pin): {trimmed}"
                );
            } else if !trimmed.starts_with("//") {
                break;
            }
        }
    }

    /// Grep guard for "all comparison goes through rank": no source in this
    /// crate may order approval modes by hand. What it catches — a manual
    /// `impl Ord`, `cmp`/`max`/`min` helpers, discriminant (`as u8`)
    /// ordering, and angle-bracket comparisons on lines naming the ladder.
    /// Known blind spots (why the enum pin and review stay in the loop): a
    /// tuple `match (a, b)` encoding order, or comparisons through aliases
    /// that never name the type.
    #[test]
    fn comparison_sites_stay_on_privilege_rank() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let offenders = hand_written_ordering_offenders(&src);
        assert!(
            offenders.is_empty(),
            "hand-written approval-mode ordering (use privilege_rank):\n{}",
            offenders.join("\n")
        );
    }

    fn hand_written_ordering_offenders(dir: &std::path::Path) -> Vec<String> {
        let mut offenders = Vec::new();
        let mut stack = vec![dir.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    scan_source_file(&path, &mut offenders);
                }
            }
        }
        offenders.sort();
        offenders
    }

    fn scan_source_file(path: &std::path::Path, offenders: &mut Vec<String>) {
        let Ok(source) = std::fs::read_to_string(path) else {
            return;
        };
        for (idx, raw) in source.lines().enumerate() {
            // Comments never hold comparison sites; cutting at `//` also
            // strips trailing commentary from real code lines.
            let line = raw.split("//").next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let names_the_ladder = line.contains(TYPE_NEEDLE) || line.contains(SWITCH_NEEDLE);
            let uses_rank = line.contains(RANK_NEEDLE);
            let where_ = format!("{}:{}: {}", path.display(), idx + 1, raw.trim());
            // A hand-rolled Ord/PartialOrd impl bypasses the derive-block pin.
            if names_the_ladder
                && line.contains("impl")
                && line.contains(ORD_NEEDLE)
                && line.contains("for")
            {
                offenders.push(where_);
                continue;
            }
            // Ordering through cmp-family helpers is forbidden off-rank.
            if names_the_ladder && !uses_rank && ORDERING_HELPERS.iter().any(|h| line.contains(h)) {
                offenders.push(where_);
                continue;
            }
            // Discriminant ordering (`as u8`) runs the ladder backwards —
            // and it compiles without Ord, so it is THE teeth of this guard.
            // No name requirement on purpose: the comparison line rarely
            // names the type (`a as u8 > b as u8`), so any cast-and-compare
            // line is an offender until proven otherwise.
            if line.contains(AS_U8_NEEDLE)
                && !uses_rank
                && (ORDERING_HELPERS.iter().any(|h| line.contains(h)) || is_angle_comparison(line))
            {
                offenders.push(where_);
                continue;
            }
            // Any surviving angle bracket on a ladder-naming line is a
            // comparison once generics and arrows are folded away.
            if names_the_ladder && !uses_rank && is_angle_comparison(line) {
                offenders.push(where_);
            }
        }
    }

    /// True when a line still reads as an angle-bracket comparison after
    /// arrows (`->`, `=>`) and generic type spans are folded away.
    fn is_angle_comparison(line: &str) -> bool {
        let mut s = line.replace("->", "  ").replace("=>", "  ");
        while let Some(close) = s.find('>') {
            let Some(open) = s[..close].rfind('<') else {
                return true; // a `>` with no generic opener is a comparison
            };
            s.replace_range(open..=close, "");
        }
        s.contains('<')
    }
}
