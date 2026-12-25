//! Product wording table for the shell's fixed chrome (design §5: "文案槽").
//!
//! Split out of `shell.rs` so the seam-type home stays readable; the public
//! paths are re-exported from [`crate::shell`] unchanged. The slot rule
//! mirrors the rest of the spec: **static copy is a `String`, wording that
//! takes runtime arguments is a formatter fn field**.

use std::sync::Arc;

use crate::exit_dump::SessionFacts;

/// Two-argument product wording formatter.
pub type CopyPair = Arc<dyn Fn(&str, &str) -> String + Send + Sync>;
/// Numeric product wording formatter (e.g. scroll position).
pub type CopyNums = Arc<dyn Fn(usize, usize) -> String + Send + Sync>;
/// Session-fact product wording formatter (exit dump).
pub type CopyFacts = Arc<dyn Fn(&SessionFacts<'_>) -> String + Send + Sync>;
/// Single-argument product wording formatter (e.g. a sub-agent name).
pub type CopyOne = Arc<dyn Fn(&str) -> String + Send + Sync>;
/// Risk-level product wording formatter (the whole risk line).
pub type CopyRisk = Arc<dyn Fn(&phi_agent::RiskLevel) -> String + Send + Sync>;
/// Approval-mode product wording formatter (badge / switch notice).
pub type CopyMode = Arc<dyn Fn(&crate::approval::RuntimeApprovalMode) -> String + Send + Sync>;
/// Boolean product wording formatter (an on/off switch's notice).
pub type CopyFlag = Arc<dyn Fn(bool) -> String + Send + Sync>;

/// Approval/consent product wording (T14): the popups' words, the risk line,
/// the mode badge and its switch notice. The interaction state machine (queue,
/// popup, timeout, Esc/Enter discipline) is shell mechanism; **which words it
/// wears is product policy** — same slot rule as [`CopyTable`]: static copy is
/// a `String`, wording that takes runtime arguments is a formatter fn field.
///
/// The option labels carry their key chords (`"[y] allow once"`) because which
/// key picks which decision is product semantics (the shell only tracks the
/// selected [`phi_agent::ApprovalDecision`]). Colors stay shell: severity is visual
/// mechanism, keyed on the risk level / mode.
#[derive(Clone)]
pub struct ApprovalCopy {
    /// Popup head line.
    pub title: String,
    /// Sub-agent source marker line: `(source name)`.
    pub requested_by: CopyOne,
    /// The full risk line: `(risk level)` -> e.g. "Risk: Destructive".
    pub risk_line: CopyRisk,
    /// Tool-approval legend options (key chords included).
    pub allow_once: String,
    pub allow_always: String,
    pub deny: String,
    /// Consent-gate legend options (no standing consent, so no allow-always).
    pub consent_open: String,
    pub consent_skip: String,
    /// The commit-key label shared by both legends.
    pub confirm: String,
    /// Status-bar mode badge: `(mode)` -> e.g. "ask mode on".
    pub mode_badge: CopyMode,
    /// Mode-switch notice pushed on Shift+Tab: `(mode)`.
    pub mode_notice: CopyMode,
}

impl Default for ApprovalCopy {
    /// phimint's wording — what an unfilled product gets.
    fn default() -> Self {
        Self {
            title: "!! Approval required".to_string(),
            requested_by: Arc::new(|source| format!("requested by sub-agent [{source}]")),
            risk_line: Arc::new(|level| {
                let word = match level {
                    phi_agent::RiskLevel::Safe => "Safe",
                    phi_agent::RiskLevel::Sensitive => "Sensitive",
                    phi_agent::RiskLevel::Destructive => "Destructive",
                };
                format!("Risk: {word}")
            }),
            allow_once: "[y] allow once".to_string(),
            allow_always: "[a] allow always".to_string(),
            deny: "[n] deny".to_string(),
            consent_open: "[y] open browser".to_string(),
            consent_skip: "[n] skip".to_string(),
            confirm: "[Enter] confirm".to_string(),
            mode_badge: Arc::new(|mode| {
                match mode {
                    crate::approval::RuntimeApprovalMode::Auto => "auto mode on",
                    crate::approval::RuntimeApprovalMode::Ask => "ask mode on",
                    crate::approval::RuntimeApprovalMode::Deny => "deny mode on",
                }
                .to_string()
            }),
            mode_notice: Arc::new(|mode| {
                match mode {
                    crate::approval::RuntimeApprovalMode::Auto => "Mode: auto - Shift+Tab toggles",
                    crate::approval::RuntimeApprovalMode::Ask => "Mode: ask - Shift+Tab toggles",
                    crate::approval::RuntimeApprovalMode::Deny => {
                        "Mode: deny - Shift+Tab leaves deny"
                    }
                }
                .to_string()
            }),
        }
    }
}

/// Product wording for the shell's fixed chrome (design §5: "文案槽").
///
/// Approval/consent wording rides [`ApprovalCopy`] in the `approval` slot
/// (the T14 mechanism/policy split: risk labels, popups, mode notices).
/// Defaults reproduce phimint's current wording — an unfilled product gets
/// phimint's voice (design goal 1, same model as `Keymap`).
/// `Clone` (via `Arc` closures) because the shell re-creates its `App` on
/// every session switch and re-attaches the table each time.
#[derive(Clone)]
pub struct CopyTable {
    /// Brand stand-in shown when there is no wordmark: `(name, version)`.
    pub brand_fallback: CopyPair,
    /// Hint right behind the approval-mode badge in the status bar.
    pub mode_cycle_hint: String,
    /// Interrupt hint appended to the mode badge row while a turn runs —
    /// never shown at idle (a key that does nothing is a false hint).
    pub interrupt_hint: String,
    /// Idle action hint for the mode badge row: the one key worth knowing
    /// when there is nothing to interrupt. ASCII wording (`up`, not `↑`) —
    /// the arrows class is CJK-double-width and the chrome guard keeps it
    /// out.
    pub idle_hint: String,
    /// Discoverability hint appended to a folded thought summary.
    pub thought_expand_hint: String,
    /// Where the rest of a truncated tool result lives, appended to the
    /// "... +N lines" ladder hint (claw-code provenance borrow).
    pub result_expand_hint: String,
    /// Scroll-position readout in the status bar: `(first_shown, total)`.
    pub scroll_hint: CopyNums,
    /// Exit-dump session header line.
    pub exit_dump_header: CopyFacts,
    /// Exit-dump trailer line.
    pub exit_dump_footer: CopyFacts,
    /// A session-skill bake failure, warned mid-turn: `(skill, error)`.
    pub skill_bake_failed: CopyPair,
    /// Ask popup: the "Chat about this" pseudo-row at the option tail — the
    /// third exit (type a question instead of picking).
    pub ask_chat_row: String,
    /// Its note line, shown under the label.
    pub ask_chat_note: String,
    /// Key legend of the clarify input face (the pseudo-row's Enter).
    pub ask_clarify_footer: String,
    /// Key legend of the product pick modal (the `/model` chooser).
    pub pick_footer: String,
    /// Hint under an empty pick list: the filter matched no row and Enter
    /// takes the typed name verbatim.
    pub pick_no_match: String,
    /// `/audit` toggle notice: `(on)` — the audit view draws the process
    /// rows the default view skips.
    pub audit_toggled: CopyFlag,
    /// Approval/consent popups, risk line, mode badge and switch notice.
    pub approval: ApprovalCopy,
}

impl std::fmt::Debug for CopyTable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Formatter slots are closures — print them as opaque, show the copy.
        f.debug_struct("CopyTable")
            .field("brand_fallback", &"<formatter>")
            .field("mode_cycle_hint", &self.mode_cycle_hint)
            .field("interrupt_hint", &self.interrupt_hint)
            .field("idle_hint", &self.idle_hint)
            .field("thought_expand_hint", &self.thought_expand_hint)
            .field("result_expand_hint", &self.result_expand_hint)
            .field("scroll_hint", &"<formatter>")
            .field("exit_dump_header", &"<formatter>")
            .field("exit_dump_footer", &"<formatter>")
            .field("skill_bake_failed", &"<formatter>")
            .field("ask_chat_row", &self.ask_chat_row)
            .field("ask_chat_note", &self.ask_chat_note)
            .field("ask_clarify_footer", &self.ask_clarify_footer)
            .field("pick_footer", &self.pick_footer)
            .field("pick_no_match", &self.pick_no_match)
            .field("audit_toggled", &"<formatter>")
            .field("approval", &"<wording slots>")
            .finish()
    }
}

impl Default for CopyTable {
    /// phimint's wording — what an unfilled product gets.
    fn default() -> Self {
        Self {
            brand_fallback: Arc::new(|name, version| {
                // ASCII `-`, not `—`: the CJK chrome guard
                // (`chrome_sources_stay_cjk_width_safe`) bans the em dash.
                format!("{name} v{version} - Forged with intent. Shipped with care.")
            }),
            mode_cycle_hint: "(shift+tab to cycle)".to_string(),
            interrupt_hint: "esc to interrupt".to_string(),
            idle_hint: "up for history".to_string(),
            thought_expand_hint: " (Ctrl+O expand)".to_string(),
            result_expand_hint: " (Ctrl+E: all rows)".to_string(),
            scroll_hint: Arc::new(|start, total| {
                format!("scroll {start}/{total} (Ctrl+End to bottom)")
            }),
            exit_dump_header: Arc::new(|facts| {
                let turns = facts.turns;
                format!(
                    "── phimint {} · session {} · {} {} · {} tokens ──",
                    facts.version,
                    facts.session_id,
                    turns,
                    if turns == 1 { "turn" } else { "turns" },
                    crate::app::fmt_k(facts.tokens_in.saturating_add(facts.tokens_out)),
                )
            }),
            exit_dump_footer: Arc::new(|facts| {
                format!(
                    "── full log {}/messages.jsonl · phimint --resume to continue ──",
                    facts.session_dir.display()
                )
            }),
            skill_bake_failed: Arc::new(|skill, error| {
                format!("! skill `{skill}` could not be activated (prompt bake failed): {error}")
            }),
            ask_chat_row: "Chat about this".to_string(),
            ask_chat_note: "type a question instead of picking".to_string(),
            // ASCII separator, not `·`: the CJK chrome guard bans the middot
            // (double-width in CJK terminals, shifts the box borders).
            ask_clarify_footer: " Enter send  Esc back ".to_string(),
            pick_footer: " Enter set  Esc close ".to_string(),
            pick_no_match: "no match - Enter uses the typed name".to_string(),
            audit_toggled: Arc::new(|on| {
                if on {
                    "audit view on - process rows shown".to_string()
                } else {
                    "audit view off".to_string()
                }
            }),
            approval: ApprovalCopy::default(),
        }
    }
}
