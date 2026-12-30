//! The shell wire-up types: `run(spec, agent, handles)` (T2 seam cut).
//!
//! Two halves, per the O1 two-stage decision (design notes §5.1):
//!
//! - [`ShellSpec`] — data configuration the product fills at boot. Anything
//!   that can be a field is a field (decision 1A). Unfilled slots default to
//!   phimint's current style once the shell lands in its own crate.
//! - [`ShellHandles`] — runtime live objects handed in exactly once. They are
//!   born after boot wiring (channels, registries, session state), so they
//!   never pretend to be spec fields.
//!
//! The agent itself is the middle argument of `run` — the shell does not own
//! agent construction (tools registration and prompt assembly are product-core
//! code; see design notes §5).

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Instant, SystemTime};

use log_core::SinkHandle;
use phi_agent::{ApprovalRequest, ChatMessage, Tool};
use phi_kernel_tools::background_shell::BackgroundTaskRegistry;
use phi_tui::popup_list::PopupStyle;
use tokio::sync::mpsc;

use crate::approval::{ApprovalItem, ApprovalModeSwitch};
use crate::exit_dump::ExitDumpMode;
use crate::interaction::{AskItem, PickItem};
use crate::tips::TipItem;

pub use super::session_state::CurrentSession;
use super::theme::{BrandRow, Theme};

/// What a product command tells the shell to do with its input (design §5:
/// the product steers the shell through flow values, never by reaching into
/// shell state).
///
/// The vocabulary grows with the hooks that steer shell navigation (Quit /
/// PushView / SwitchSession… arrive with the BandSlot/ViewMode batches);
/// command answers settle plain or markdown.
#[derive(Debug)]
pub enum ShellFlow {
    /// Answered locally: settle the text as a system message — the input
    /// never becomes a model turn.
    Answer(String),
    /// Answered locally with markdown: same settlement as [`Self::Answer`],
    /// but the text crosses the markdown channel so the renderer draws the
    /// formatting (tables especially). The input never becomes a model turn.
    AnswerMarkdown(String),
    /// Answered locally, and additionally record `record` as conversation
    /// context — a plain user message for the model's later turns (the
    /// `!cmd` lane's shape: `display` is the human's copy, `record` is what
    /// the model should see). The dispatch site owns the delivery channel:
    /// history append on the classic lane, the steer queue mid-turn. The
    /// input never becomes a model turn.
    AnswerAndRecord {
        /// What the user sees (a system line / message).
        display: String,
        /// What the model's history keeps (a user-role message).
        record: String,
    },
    /// The name matched but the command declined the input: fall through to
    /// skill routing and a plain turn, exactly like a non-command input.
    Unhandled,
}

/// A shell-spawned product task's future. `T = ()` for fire-and-forget work
/// (title generation); value-carrying seams use the generic form
/// (`TaskFuture<Option<String>>` for the update check).
pub type TaskFuture<T = ()> = Pin<Box<dyn Future<Output = T> + Send>>;
/// The future behind a product command action.
pub type CommandFuture = Pin<Box<dyn Future<Output = ShellFlow> + Send>>;

/// Product slash command action: the raw submit line in, a [`ShellFlow`] out.
/// Async because a command may block on human confirmation (the turn pump
/// serializes commands — a plugin install waits for its confirm popup).
pub type CommandAction = Arc<dyn Fn(String) -> CommandFuture + Send + Sync>;

/// How a [`CommandSpec`] claims its input — each trigger carries its own
/// matching shape (mechanism); which trigger a row uses is the product's call.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CommandTrigger {
    /// `/name args` — the first word names the row, the rest are its args.
    Slash,
    /// `!cmd` — a single row owns the channel, and the whole rest of the line
    /// is one opaque payload (the local-exec lane: everything after `!` is
    /// command text, never a name to match).
    Bang,
}

/// One product slash command (design §5: `commands: Vec<CommandSpec>` —
/// name + help + hook).
///
/// The hook is a fn field ([`CommandAction`]) — the seam shape shared with
/// [`Wordmark`] and [`TitleGenerator`] (T1 §5: a fn field, not a new trait;
/// the trait budget stays at BandSlot/ViewMode). The (name, help) row also
/// feeds the `/` picker (when [`Self::in_picker`]), and the name is the
/// dispatch key (see [`Self::matches`]).
#[derive(Clone)]
pub struct CommandSpec {
    /// Command word without the trigger (`"model"` → `/model`); the bang row
    /// has no word — see [`CommandSpec::display`].
    pub name: String,
    /// The dispatch trigger: which prefix claims the input and how the rest
    /// matches ([`CommandTrigger`]).
    pub trigger: CommandTrigger,
    /// One-line help shown in the `/` picker (product copy).
    pub help: String,
    /// Whether the `/` picker lists this row. Listing is product wording:
    /// some commands are typed-only (phimint keeps its model-tier family out
    /// of the curated picker rows, pre-sink parity). Dispatch is unaffected —
    /// a hidden command still runs when typed.
    pub in_picker: bool,
    /// The action: raw submit line → [`ShellFlow`].
    pub action: CommandAction,
    /// Run this action the moment it is typed, even while a model turn is
    /// streaming — the mid-turn lane. Set only for actions that answer
    /// locally and park on their own modal (a model pick): they must never
    /// fall through to a model turn (`ShellFlow::Unhandled` from a mid-turn
    /// action degrades to a system line instead) and must not touch
    /// transcript or turn state. Everything else keeps the classic lane:
    /// queued behind the turn, one command at a time.
    pub mid_turn: bool,
}

impl CommandSpec {
    /// A submit is this row's when it matches the trigger's shape. Slash:
    /// the first word is exactly `/{name}` — `/tools off x` is `tools`,
    /// `/toolsx` is not (it falls through to the skill router and the model,
    /// as it always has). Bang: the line starts with `!` — the whole rest is
    /// the payload.
    pub fn matches(&self, input: &str) -> bool {
        match self.trigger {
            CommandTrigger::Slash => {
                let Some(rest) = input.trim().strip_prefix('/') else {
                    return false;
                };
                rest.split_whitespace().next() == Some(self.name.as_str())
            }
            CommandTrigger::Bang => input.trim().starts_with('!'),
        }
    }

    /// Whether `input` is shaped for this row's trigger — the send-site gate
    /// ("is this the command lanes' business at all?"), coarser than
    /// [`Self::matches`] ("is it THIS row?").
    pub fn claims(&self, input: &str) -> bool {
        match self.trigger {
            CommandTrigger::Slash => input.trim().starts_with('/'),
            CommandTrigger::Bang => input.trim().starts_with('!'),
        }
    }

    /// The row's display face: `/name` for Slash (the picker and the decline
    /// line), the bare `!` for Bang (the channel itself is the command —
    /// `name` is not a word).
    pub fn display(&self) -> String {
        match self.trigger {
            CommandTrigger::Slash => format!("/{}", self.name),
            CommandTrigger::Bang => "!".to_string(),
        }
    }
}

/// The command lanes' input gate at a send site: `/` is command-shaped even
/// with no product rows (the shell's own built-ins — `/audit` — answer
/// regardless), while any other trigger claims only when the product
/// registered a row for it (a feature-off product keeps `!` as plain text).
pub fn command_shaped(input: &str, commands: &[CommandSpec]) -> bool {
    let t = input.trim_start();
    t.starts_with('/') || commands.iter().any(|c| c.claims(t))
}

/// The `/` picker's data face: skill rows first, then the built-in rows, then
/// the product command rows that opt in ([`CommandSpec::in_picker`]). Rows are
/// (name, help) product copy; order is part of the surface.
pub fn slash_picker_rows(
    skills: Vec<(String, String)>,
    builtins: Vec<(String, String)>,
    commands: &[CommandSpec],
) -> Vec<(String, String)> {
    let mut rows = skills;
    rows.extend(builtins);
    rows.extend(
        commands
            .iter()
            .filter(|cmd| cmd.in_picker)
            .map(|cmd| (cmd.name.clone(), cmd.help.clone())),
    );
    rows
}

/// Panic isolation for product hooks (T12, §10): a product closure that
/// panics degrades to `fallback` and reports its name — the event loop must
/// never die because product code panicked. The `Some(name)` half is the
/// degradation's identity; the caller leaves the trace
/// ([`FrameLogs::degrade`](crate::frame_log::FrameLogs::degrade)) so the
/// downgrade is never silent.
pub(crate) fn hook_guard<T>(
    name: &'static str,
    f: impl FnOnce() -> T,
    fallback: T,
) -> (T, Option<&'static str>) {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // Contained: the loop survives this panic — no terminal restore.
        let _contained = crate::contained_panic::ContainedGuard::enter();
        f()
    })) {
        Ok(value) => (value, None),
        Err(_) => {
            tracing::error!(hook = name, "product hook panicked; degraded to fallback");
            (fallback, Some(name))
        }
    }
}

/// Panic isolation for async product hooks (T12): either phase may panic —
/// the sync call building the future, or the future itself. The future runs
/// on its own task, so a panic there is a `JoinError`, not an unwind through
/// the loop.
pub(crate) async fn hook_guard_async<T: Send + 'static>(
    name: &'static str,
    make: impl FnOnce() -> TaskFuture<T> + Send + 'static,
    fallback: T,
) -> (T, Option<&'static str>) {
    let fut = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _contained = crate::contained_panic::ContainedGuard::enter();
        make()
    })) {
        Ok(fut) => fut,
        Err(_) => {
            tracing::error!(hook = name, "product hook panicked on call; degraded");
            return (fallback, Some(name));
        }
    };
    // Contained per poll: a panic in the future kills only this task.
    match tokio::spawn(crate::contained_panic::Contained::new(fut)).await {
        Ok(value) => (value, None),
        Err(_) => {
            tracing::error!(hook = name, "product hook future panicked; degraded");
            (fallback, Some(name))
        }
    }
}

/// Product session-title generator: `(conversation, session dir)` → the task
/// the shell spawns (T1 §5 fn-field seam).
///
/// The shell owns the trigger — the 10th user turn of a session — and the
/// fire-and-forget spawn; which model generates the title, the wording and
/// the persistence are product strategy.
pub type TitleGenerator = Arc<dyn Fn(Vec<ChatMessage>, PathBuf) -> TaskFuture + Send + Sync>;

/// The quit half of [`TitleSlot`]: write the pending-title marker
/// (`(sessions dir, session dir)`). The layout under the data root is product
/// policy.
pub type TitleWriteFn = Arc<dyn Fn(&Path, &Path) + Send + Sync>;

/// Product-semantic key bindings (design §5.2).
///
/// The configurable surface is deliberately narrow: picker triggers and
/// product command bindings. The fixed interaction protocol — Ctrl+C
/// interrupt discipline, Ctrl+L redraw, Esc layer close, Enter semantics,
/// cursor motion, terminal query replies (DSR/OSC) — is **not** here and
/// never will be: those are mechanism correctness, and "configurable" would
/// mean "configurable wrong" (§5.2; each fixed key gets a PTY smoke
/// assertion instead).
///
/// Values are the modifier-free key char; the modifier each action uses is
/// part of the binding's meaning (triggers are bare, command bindings are
/// Ctrl-chords). Defaults reproduce phimint's current keymap exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Keymap {
    /// Char that opens the `/` skill picker at line start (default `/`).
    pub slash_trigger: char,
    /// Char that opens the `@` file picker (default `@`).
    pub mention_trigger: char,
    /// Ctrl-chord that quits (default `d`).
    pub quit: char,
    /// Ctrl-chord that copies the last reply (default `y`).
    pub copy_last_reply: char,
    /// Ctrl-chord that toggles thought-block display (default `o`).
    pub toggle_thoughts: char,
    /// Ctrl-chord that cycles the tool-preview ladder (default `e`).
    pub cycle_result_tier: char,
    /// Ctrl-chord that reopens the product panel (design canvas; default `b`).
    pub canvas_reopen: char,
}

impl Default for Keymap {
    /// phimint's keymap — what an unfilled product gets.
    fn default() -> Self {
        Self {
            slash_trigger: '/',
            mention_trigger: '@',
            quit: 'd',
            copy_last_reply: 'y',
            toggle_thoughts: 'o',
            cycle_result_tier: 'e',
            canvas_reopen: 'b',
        }
    }
}

/// File names of the session's frame-log instrument trio (T11, §7.4:
/// "FrameCapture / PerfLog / ComposerLog 随 ShellSpec.paths"). Placement
/// under the session directory is product layout policy (charter); the
/// defaults are phimint's names. [`ShellSpec::paths`] is `Option` — `None`
/// turns the whole trio off (the logs are one instrument: the composer and
/// perf rows carry the capture's frame id).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameLogPaths {
    /// Offscreen flipbook (default `frames.txt`).
    pub frames: String,
    /// Per-frame perf CSV (default `perf.log`).
    pub perf: String,
    /// Composer visual-state log (default `composer.log`).
    pub composer: String,
}

impl Default for FrameLogPaths {
    /// phimint's layout — what an unfilled product gets.
    fn default() -> Self {
        Self {
            frames: "frames.txt".to_string(),
            perf: "perf.log".to_string(),
            composer: "composer.log".to_string(),
        }
    }
}

// Copy wording types live in `crate::copy` (split out for room); the
// public paths stay here so the seam surface never moved.
pub use crate::copy::{
    ApprovalCopy, CopyFacts, CopyFlag, CopyMode, CopyNums, CopyOne, CopyPair, CopyRisk, CopyTable,
};

/// The brand wordmark block, generated product-side (design §4.3: GLYPHS,
/// slogan and gradient ramp stay product brand code — the wordmark generator
/// is not shell mechanism).
///
/// The shell asks for rows with the current session's log path and the real
/// terminal width: the banner re-renders on every session switch, so those
/// two are runtime facts the generator receives rather than captures. The
/// width-sensitive lockup vs stacked layout is generator behavior, so it
/// crosses the seam as a field holding a function (the same shape as the
/// title-generation seam, T1 §5 — a fn field, not a new trait).
///
/// The rows arrive compiled (design §4.3, Issue 2.2): the generator flattens
/// its brand roles into literal-color runs — a narrow inline-style channel,
/// brand data only — so the shell never learns brand semantics.
/// Signature of a product wordmark generator: `(log_path, terminal width)` →
/// brand rows. A fn field, not a new trait (T1 §5 seam shape).
pub type WordmarkBuilder = Box<dyn Fn(&std::path::Path, usize) -> Vec<BrandRow> + Send>;

pub struct Wordmark {
    /// Build the banner rows: `(log_path, terminal width in columns)`.
    pub build: WordmarkBuilder,
}

// ── Behavior seams (design §7: product fn slots) ────────────────────────────
//
// Every cross-seam capability is a fn field or a live-object handle (T1 §5 —
// no new traits). Each is data in, data out: the product owns the policy and
// the wording, the shell owns the schedule and the send site.

/// The generic band face of a product panel's status row (text + severity).
/// The tick seam returns one per frame; `alert` flips the row to the warning
/// treatment. Wording is the product's.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StatusFace {
    pub text: String,
    pub alert: bool,
}

/// One update check: `Some(hint)` when an upgrade is available, with the hint
/// line fully composed product-side (channel-aware command and all).
pub type UpdateCheckFn = Arc<dyn Fn() -> TaskFuture<Option<String>> + Send + Sync>;

/// Update checking (design §3). The shell owns the schedule — the boot
/// auto-check and the manual `/upgrade` intercept — and parks the composed
/// hint in the status bar; endpoints, install-source detection and the hint
/// wording are product data behind `check`.
#[derive(Clone)]
pub struct UpdateSlot {
    /// The check itself. `Some(hint)` = show it; `None`/error = silent.
    pub check: UpdateCheckFn,
    /// Run `check` once at boot. The manual `/upgrade` path runs it
    /// unconditionally.
    pub auto_check: bool,
    /// One-line help for the `/upgrade` row in the `/` picker (product copy).
    pub help: String,
}

/// One tips refresh pass: `Some(items)` when the manifest version changed.
pub type TipsFetchFn = Arc<dyn Fn() -> TaskFuture<Option<Vec<TipItem>>> + Send + Sync>;

/// Tips band content (design §3). The shell owns the re-check cadence; the
/// initial rows and the fetch/merge/cache policy are the product's.
#[derive(Clone)]
pub struct TipsSlot {
    /// Rows shown from the first frame (cache or built-in defaults).
    pub initial: Vec<TipItem>,
    /// The background fetch pass. Silent when `None`.
    pub fetch: TipsFetchFn,
}

/// Per-tick product notices: full system lines to insert into the transcript
/// (prefix and wording included). Called on every idle tick; the product keeps
/// its own "already announced" state behind the closure.
pub type NoticeProbe = Arc<dyn Fn() -> Vec<String> + Send + Sync>;

/// Consent-gate classification: `true` when an approval request is really the
/// product's consent gate (e.g. a panel launch-once question) rather than a
/// tool approval. Consent prompts wear the two-key legend and their `a` key
/// aliases the one-shot grant — standing consent is not offered, because
/// nothing would honor it. The classification and its wording are product
/// policy (charter: no product policy in the shell); the shell only asks.
pub type ConsentProbe = Arc<dyn Fn(&ApprovalRequest) -> bool + Send + Sync>;

/// Vision capability of the current model: `Some(true)` = it sees pictures,
/// `Some(false)` = it cannot (the paste pipeline says so and points at
/// `/model`), `None` = unknown (paste proceeds and the engine's own budget /
/// degradation rules judge the attachment). Product policy (the model
/// registry knows what sees); the shell only asks.
pub type VisionProbe = Arc<dyn Fn() -> Option<bool> + Send + Sync>;

/// One session-list row for the picker — the display face only; how the
/// product enumerates and scopes its sessions is its own policy, precomputed
/// into `in_workspace`.
pub struct SessionRow {
    /// The session's directory (`Enter` returns this).
    pub session_dir: PathBuf,
    /// Title shown on the row.
    pub title: String,
    /// Last activity, rendered as relative time.
    pub last_active_at: SystemTime,
    /// In the product's default (this-folder) view — the scope policy folded
    /// into one bit, so the picker's `Tab` toggle is pure display.
    pub in_workspace: bool,
}

/// Enumerate resumable sessions: `(data root, current session id) → rows`.
/// The current session is excluded by the product (don't list yourself).
pub type SessionEnumerateFn = Arc<dyn Fn(&Path, Option<&str>) -> Vec<SessionRow> + Send + Sync>;
/// Load a session's archived windows for the resume replay:
/// `(data root, session id) → messages`.
pub type SessionArchivedFn = Arc<dyn Fn(&Path, &str) -> Vec<ChatMessage> + Send + Sync>;
/// Heal a session's live window from its archive before a switch:
/// `(data root, session id, session dir) → healed`.
pub type SessionRestoreFn = Arc<dyn Fn(&Path, &str, &Path) -> bool + Send + Sync>;

/// Session persistence (design §3, T13): the skeleton and rendering are the
/// shell's, the storage format is the product's.
#[derive(Clone)]
pub struct SessionIo {
    pub enumerate: SessionEnumerateFn,
    pub archived: SessionArchivedFn,
    pub restore: SessionRestoreFn,
    /// One-line help for the `/resume` row in the `/` picker (product copy).
    pub resume_help: String,
}

/// The system-prompt fallback: used only when the agent carries no prompt of
/// its own. Everything else about prompt assembly is product-core.
pub type PromptFallbackFn = Arc<dyn Fn() -> String + Send + Sync>;

#[derive(Clone)]
pub struct PromptSource {
    pub fallback: PromptFallbackFn,
}

/// What a `/`-leading input becomes after skill routing (skill-lifetime v3;
/// command semantics are product policy).
pub enum RouteOutcome {
    /// A plain turn — no skill, or one already baked into the prompt.
    Turn { input: String },
    /// Turn-scope skill: the body rides as an ephemeral user message.
    Ephemeral { input: String },
    /// Session-scope skill: the product baked the body into `prompt`; the
    /// shell sets it and runs `input` (the raw command).
    SessionBaked {
        input: String,
        /// The full new system prompt (pristine base + active skills).
        prompt: String,
        /// The skill's canonical name — for the bake-failure warning.
        skill: String,
        /// Product-composed warnings surfaced before the turn (e.g. a
        /// persistence failure).
        warnings: Vec<String>,
    },
}

/// Route one input through the product's skill table.
pub type SkillRouteFn = Arc<dyn Fn(&str) -> RouteOutcome + Send + Sync>;
/// Re-bake the active-skill prompt on resume: pristine base in, the full new
/// prompt out (`None` = nothing active, leave the prompt alone).
pub type SkillRebakeFn = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// The product's skill surface (design §3). `None` in [`ShellSpec::skills`] =
/// no skill routing: every input is a plain turn.
#[derive(Clone)]
pub struct SkillBridge {
    pub rebake: SkillRebakeFn,
    pub route: SkillRouteFn,
    /// The `/` picker's skill rows: `(name, help)` pairs (product copy).
    pub summaries: Arc<dyn Fn() -> Vec<(String, String)> + Send + Sync>,
    /// Pre-turn telemetry custom (skill usage snapshot for the turn record).
    pub turn_custom: Arc<dyn Fn() -> Option<serde_json::Value> + Send + Sync>,
    /// Post-turn telemetry custom (session-level skill usage).
    pub session_custom: Arc<dyn Fn() -> serde_json::Value + Send + Sync>,
}

/// Session-title generation, both halves (T5d):
#[derive(Clone)]
pub struct TitleSlot {
    /// The generator: `(conversation, session dir)` → the spawned task.
    pub generate: TitleGenerator,
    /// Write the pending-title marker at quit: `(sessions dir, session dir)`.
    /// The layout under the data root is product policy.
    pub write_marker: TitleWriteFn,
}

/// Facts the shell hands the product panel's tick closure each loop iteration.
pub struct TickFacts {
    /// A turn is in flight or queued (the busy face).
    pub running: bool,
    /// The composer holds text — a click answer must not steal the submit.
    pub composer_holds: bool,
    /// The root turn fell this tick (the falling edge).
    pub turn_fell: bool,
    /// This tick's timestamp (coalesce windows count from it).
    pub now: Instant,
}

/// A synthetic turn the product wants injected at the boundary (shallow-tier
/// event synthesis, design §4.2: click answers, background-task wakes,
/// child-report batches).
///
/// **Timing invariant — a synthetic turn is honored only when no turn is
/// active; it is never injected into a running turn.** Mid-turn injection
/// silently pollutes the live turn's context (the fan-in injection bug class:
/// results absorbed mid-turn leave no trace and muddle the answer); instead
/// the injection waits and lands as a real user turn at the boundary. The
/// shell enforces the root-turn floor — a [`TickOut::synthetic`] offered while
/// the root turn runs is dropped, and the panel re-offers from its own queue
/// on a later tick ([`TickFacts::running`] tells it when). Delivery policies
/// that also hold through child waits and background jobs layer their own
/// gates on top (see `bg_wake`'s hold and `child_results`' batch routing).
/// The invariant is pinned at screen level by the reference product's PTY
/// smoke gate (phimint `scripts/pty_smoke/`, scenario 10).
pub struct Synthetic {
    /// The user-message text (committed like a real submit).
    pub text: String,
    /// A real user answer (a click counts toward the title threshold); a
    /// generated report does not.
    pub user: bool,
}

/// What the product panel wants from one tick (design §3).
pub struct TickOut {
    /// Transcript lines to push (product voice, pushed before `synthetic`).
    pub notes: Vec<String>,
    /// A turn to inject — subject to [`Synthetic`]'s timing invariant (only
    /// honored when no turn is active, never dropped into a running one).
    pub synthetic: Option<Synthetic>,
    /// The status-band face. Assigned unconditionally, so `None` clears the
    /// face — a panel that wants to keep one returns it every tick.
    pub status: Option<StatusFace>,
    /// The panel changed something worth a redraw.
    pub dirty: bool,
}

/// The product panel's per-tick closure: subscriptions, lifecycle polls,
/// click drains, status face — all product state behind one fn.
pub type PanelTick = Arc<dyn Fn(&TickFacts) -> TickOut + Send + Sync>;

/// Enter-boundary rewrite: pending picks merge behind the typed text.
/// `None` = submit the input unchanged.
pub type SubmitHook = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;
/// Reopen the product panel (Ctrl+B). Async because it may rebind a server;
/// awaited inline, then the shell redraws.
pub type ReopenHook = Arc<dyn Fn() -> TaskFuture<()> + Send + Sync>;

/// Per-session product boot: the tools to register and the queues to serve.
pub struct SessionBoot {
    /// Tools registered for this session (product core).
    pub tools: Vec<Arc<dyn Tool>>,
    /// The picker queue (the `AskUser` tool's receiver) — `None` = no asks.
    pub ask_rx: Option<mpsc::UnboundedReceiver<AskItem>>,
    /// The product panel's consent prompts — same popup face as approvals.
    pub consent_rx: Option<mpsc::UnboundedReceiver<ApprovalItem>>,
}

/// Run once per session iteration: `(session id, session dir) → boot`.
/// The id is the session's string identity (the log/tool-face path key), not
/// the engine's `SessionId` handle. Re-armed on every session switch (the
/// queue is per-session by design).
pub type SessionBootFn = Arc<dyn Fn(&str, &Path) -> TaskFuture<SessionBoot> + Send + Sync>;
/// Run when a session's UI lifecycle ends (quit or switch): graceful product
/// teardown. Awaited inline before the exit replay / next iteration.
pub type SessionEndFn = Arc<dyn Fn() -> TaskFuture<()> + Send + Sync>;

/// Data configuration for one shell run (O1 first half).
///
/// Strategy lives here as data; behavior lives in the agent, the handles, or
/// the product side. The shell must never grow product policy (charter:
/// no product strategy in the shell).
pub struct ShellSpec {
    /// Root of the product's data directory (e.g. `~/.phimint`).
    ///
    /// The layout *under* this root is product policy (charter), reached
    /// through the session hooks — the shell only holds the path.
    pub data_dir: PathBuf,
    /// Frame-log instrument placement (§7.4, T11): `Some` = the trio is on
    /// and lands under each session dir with these names; `None` = off.
    /// `Some(FrameLogPaths::default())` is phimint (the pre-sink default).
    pub paths: Option<FrameLogPaths>,
    /// Composer input-history file (#7): `Some` = the product's JSONL path —
    /// sent inputs are recalled with ↑/↓ across sessions, filtered to this
    /// workspace; `None` = in-memory recall for the session only. The shell
    /// only holds the path (charter): the layout under the product's data
    /// dir stays product policy.
    pub input_history: Option<PathBuf>,
    /// Scroll-companion arrow suppression (opt-in): `true` drops the bare ↑/↓
    /// some terminals (FinalShell on macOS) synthesize alongside wheel
    /// events — one gesture, two input streams, and the arrow half flips
    /// input history behind the user's back. `false` (default) passes every
    /// key unchanged.
    pub scroll_arrow_guard: bool,
    /// How a copy reaches the clipboard when there is no local one
    /// (headless box, SSH session): `auto` falls back to the terminal's own
    /// clipboard via OSC 52, `on` always uses it, `off` never does. The
    /// default is `auto` — the local clipboard first, the terminal second.
    pub osc52: crate::clipboard::Osc52Mode,
    /// Workspace root (status bar, hit protocol, brand banner).
    pub workspace: PathBuf,
    /// Product name — status bar, LSP client info, path hints (identity
    /// block with [`Self::version`]).
    pub name: &'static str,
    /// Product version — update check, banner, exit-dump facts.
    pub version: String,
    /// Brand wordmark banner. `None` = no wordmark; the product's fallback
    /// copy line shows instead (CopyTable slot once T5c lands).
    pub wordmark: Option<Wordmark>,
    /// Semantic color stylesheet ([`Theme`]): class-name tokens resolve
    /// against it at render time. `Theme::for_scheme(scheme)` is phimint's
    /// palette — every unfilled slot is phimint style, and a product recolors
    /// by overriding fields (struct-update syntax).
    pub theme: Theme,
    /// Completion popup style.
    pub popup_style: PopupStyle,
    /// Product-semantic key bindings (§5.2). `Keymap::default()` is phimint's
    /// keymap.
    pub keymap: Keymap,
    /// Product wording for the shell's chrome. `CopyTable::default()` is
    /// phimint's wording.
    pub copy: CopyTable,
    /// Tool display classification (呈现档): the product's exception list,
    /// consulted at commit time to decide whether a call's invocation row is
    /// a narrative row or a process row (design §2). Display-only; tool
    /// behavior never reads it. `ToolDisplay::default()` shows everything.
    pub tool_display: crate::display::ToolDisplay,
    /// Product slash commands (design §5): dispatched locally on the turn
    /// pump before skill routing — a local answer never becomes a model
    /// turn. Their (name, help) rows also feed the `/` picker. Empty = the
    /// product has no local commands.
    pub commands: Vec<CommandSpec>,
    /// Product session-title generation ([`TitleSlot`]). `None` = the
    /// product has no session titles.
    pub title_gen: Option<TitleSlot>,
    /// Boot-time notices (e.g. socket-board load errors) the shell prints
    /// on the first frame — once per process, never replayed on a session
    /// switch. Each prints as `! {notice}`.
    pub startup_notices: Vec<String>,
    /// Boot-time quiet hints the shell prints on the first frame as-is (no
    /// marker) in the quiet grey chrome voice — once per process, never
    /// replayed on a session switch.
    pub startup_hints: Vec<String>,
    /// Update checking ([`UpdateSlot`]). `None` = no update feature at all —
    /// `/upgrade` then has no row and no action.
    pub update: Option<UpdateSlot>,
    /// Tips band content ([`TipsSlot`]). `None` = off.
    pub tips: Option<TipsSlot>,
    /// Per-tick product notices ([`NoticeProbe`]). `None` = silent.
    pub notices: Option<NoticeProbe>,
    /// Consent-gate classification ([`ConsentProbe`]). `None` = every approval
    /// prompt wears the tool (three-key) face and `a` means AllowAlways.
    pub is_consent: Option<ConsentProbe>,
    /// Vision capability of the current model ([`VisionProbe`]). `None` =
    /// unknown — a pasted picture rides along and the engine's own image
    /// budget judges it.
    pub vision: Option<VisionProbe>,
    /// Session persistence ([`SessionIo`]) — picker enumeration, the resume
    /// replay's archives, and the pre-switch heal. `None` = the product is
    /// not session-based (O6: 不填即关) — `/resume` then has no row and no
    /// action, and there is no picker or replay.
    pub session_io: Option<SessionIo>,
    /// System-prompt fallback ([`PromptSource`]).
    pub system_prompt: PromptSource,
    /// Skill routing ([`SkillBridge`]). `None` = every input is a plain turn.
    pub skills: Option<SkillBridge>,
    /// Product panel tick ([`PanelTick`]). `None` = no product panel.
    pub tick: Option<PanelTick>,
    /// Enter-boundary rewrite ([`SubmitHook`]). `None` = submit unchanged.
    pub on_submit: Option<SubmitHook>,
    /// Panel reopen key ([`ReopenHook`]). `None` = the key does nothing.
    pub on_reopen: Option<ReopenHook>,
    /// Exit transcript replay mode.
    pub exit_dump: ExitDumpMode,
    /// How many messages the resume replay keeps at EACH end (head + tail);
    /// the hidden middle stands behind one quiet marker row. `0` = replay
    /// everything. Product knob — the shell just obeys the number.
    pub resume_replay_limit: usize,
    /// Screen-integrity forensics (default off). `true` = once a second while
    /// idle, ask the terminal where the cursor is (`CSI 6n`) and compare it
    /// with where the app last parked the composer caret; a drift means the
    /// real grid moved under the diff renderer — the vanished-composer family
    /// (20261210_52e9fd86). Findings go to the session log; the probe never
    /// redraws on its own (Ctrl+L stays the only repaint, per the 2026-12-10
    /// no-remediation ruling). Costs one DSR round-trip per second while armed.
    pub screen_probe: bool,
}

/// Runtime live objects, handed in once through `run(spec, agent, handles)`
/// (O1 second half).
pub struct ShellHandles {
    /// Everything a `/resume` switch replaces wholesale.
    pub session_state: CurrentSession,
    /// Background shell task registry (the quit path shuts it down).
    pub bg_registry: Arc<BackgroundTaskRegistry>,
    /// The long-run watchdog's dispatch (watchdog-focus §7): judge + mode +
    /// the registry's eyes. `None` = the watchdog is not wired this run.
    pub watchdog: Option<phi_agent::WatchdogService>,
    /// Approval queue drained by the approval popup state machine.
    pub approval_rx: mpsc::UnboundedReceiver<ApprovalItem>,
    /// The product pick modal's queue (product-pushed list pickers — the
    /// `/model` chooser). Session-agnostic: the product owns one sender for
    /// the whole run, so this is a handle, not a per-session boot queue.
    pub pick_rx: mpsc::UnboundedReceiver<PickItem>,
    /// Approval mode switch (auto-approve etc.).
    pub approval_mode: Arc<ApprovalModeSwitch>,
    /// Log sinks; re-pointed at the resumed session's log file on switch.
    pub log_sinks: SinkHandle,
    /// Per-session product boot ([`SessionBootFn`]): tools + queues.
    pub session_boot: SessionBootFn,
    /// Per-session product teardown ([`SessionEndFn`]).
    pub session_end: SessionEndFn,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(name: &str) -> CommandSpec {
        CommandSpec {
            name: name.to_string(),
            trigger: CommandTrigger::Slash,
            help: String::new(),
            in_picker: true,
            action: Arc::new(|_| Box::pin(std::future::ready(ShellFlow::Unhandled))),
            mid_turn: false,
        }
    }

    #[test]
    fn command_matches_the_whole_first_word_only() {
        let s = spec("tools");
        assert!(s.matches("/tools"));
        assert!(s.matches("/tools off ToolRegister"));
        assert!(s.matches("  /tools  "));
        assert!(s.matches("/tools\tx"));
        // The name must be the whole first word, never a prefix of one —
        // `/toolsx` and `/tool` fall through to the skill router / a turn.
        assert!(!s.matches("/toolsx"));
        assert!(!s.matches("/tool"));
        assert!(!s.matches("tools"));
        assert!(!s.matches("/"));
        assert!(!s.matches(""));
        assert!(!s.matches("hello"));
        // A trailing argument that repeats the name is still this command.
        let m = spec("model");
        assert!(m.matches("/model model"));
        // ...but a longer command word is not (`/models` is its own spec).
        assert!(!m.matches("/models"));
    }

    #[test]
    fn picker_rows_skip_typed_only_commands() {
        // `in_picker: false` rows stay out of the `/` list but keep their
        // dispatch — the product's curated picker face is listing policy
        // only (phimint's model-tier family, pre-sink parity).
        let mut hidden = spec("model");
        hidden.help = "Show or set the main model".to_string();
        hidden.in_picker = false;
        let mut shown = spec("plugin");
        shown.help = "List, install, or remove plugins".to_string();
        let rows = slash_picker_rows(
            vec![("design-canvas".into(), "Design questions".into())],
            vec![("resume".into(), "Switch to another session".into())],
            &[hidden.clone(), shown],
        );
        assert_eq!(
            rows,
            vec![
                ("design-canvas".to_string(), "Design questions".to_string()),
                (
                    "resume".to_string(),
                    "Switch to another session".to_string()
                ),
                (
                    "plugin".to_string(),
                    "List, install, or remove plugins".to_string()
                ),
            ]
        );
        // The hidden row still dispatches when typed.
        assert!(hidden.matches("/model gpt-x"));
    }

    // ── T12 panic isolation ────────────────────────────────────────────────

    #[test]
    fn hook_guard_passes_the_value_through_on_success() {
        let (value, degraded) = hook_guard("t.ok", || 41 + 1, 0);
        assert_eq!(value, 42);
        assert!(degraded.is_none(), "no panic, no degradation");
    }

    #[test]
    fn hook_guard_degrades_to_the_fallback_and_names_the_hook() {
        let (value, degraded) = hook_guard("t.panicky", || panic!("product bug"), 7);
        assert_eq!(value, 7, "a panicking hook lands on its fallback");
        assert_eq!(
            degraded,
            Some("t.panicky"),
            "the degradation trace carries the hook's name"
        );
    }

    #[tokio::test]
    async fn hook_guard_async_passes_the_value_through() {
        let (value, degraded) = hook_guard_async("t.ok", || Box::pin(async { 3 }), 5).await;
        assert_eq!(value, 3);
        assert!(degraded.is_none());
    }

    #[tokio::test]
    async fn hook_guard_async_degrades_when_the_call_phase_panics() {
        // The sync half that builds the future is product code too.
        let (value, degraded) =
            hook_guard_async("t.call", || panic!("product bug in the call phase"), 5).await;
        assert_eq!(value, 5);
        assert_eq!(degraded, Some("t.call"));
    }

    #[tokio::test]
    async fn hook_guard_async_degrades_when_the_future_panics() {
        // A panic inside the future surfaces as a JoinError on its own task —
        // it must not unwind through the awaiting loop.
        let (value, degraded) = hook_guard_async(
            "t.future",
            || Box::pin(async { panic!("product bug in the future") }),
            5,
        )
        .await;
        assert_eq!(value, 5);
        assert_eq!(degraded, Some("t.future"));
    }

    // ── T14 approval wording seam ────────────────────────────────────────────

    #[test]
    fn approval_copy_defaults_reproduce_phimints_voice() {
        // The unfilled-product contract (design goal 1): Default is phimint's
        // wording, so this test IS the voice pin.
        let copy = ApprovalCopy::default();
        assert_eq!(copy.title, "!! Approval required");
        assert_eq!(copy.allow_once, "[y] allow once");
        assert_eq!(copy.allow_always, "[a] allow always");
        assert_eq!(copy.deny, "[n] deny");
        assert_eq!(copy.consent_open, "[y] open browser");
        assert_eq!(copy.consent_skip, "[n] skip");
        assert_eq!(copy.confirm, "[Enter] confirm");
        assert_eq!(
            (copy.requested_by)("worker-1"),
            "requested by sub-agent [worker-1]"
        );
        assert_eq!(
            (copy.risk_line)(&phi_agent::RiskLevel::Destructive),
            "Risk: Destructive"
        );
        use crate::approval::RuntimeApprovalMode as M;
        assert_eq!((copy.mode_badge)(&M::Auto), "auto mode on");
        assert_eq!((copy.mode_badge)(&M::Deny), "deny mode on");
        assert_eq!((copy.mode_notice)(&M::Ask), "Mode: ask - Shift+Tab toggles");
    }

    // ── The bang trigger (the `!cmd` local-exec lane) ────────────────────────

    fn bang_spec() -> CommandSpec {
        CommandSpec {
            name: "!".to_string(),
            help: String::new(),
            in_picker: false,
            action: Arc::new(|_| Box::pin(std::future::ready(ShellFlow::Unhandled))),
            mid_turn: true,
            trigger: CommandTrigger::Bang,
        }
    }

    /// protects: the bang trigger is whole-rest — one row claims every `!`
    /// line and the payload is whatever follows, never word-split the way
    /// `/name` is. fails_when: `!ls -la` must name a row to match, or a `!`
    /// line fails to claim. no_claim: what the action does with the payload.
    #[test]
    fn a_bang_row_claims_every_bang_line_whole_rest() {
        let s = bang_spec();
        assert!(s.matches("!ls -la"));
        assert!(s.matches("  !ls"));
        assert!(s.matches("!"));
        assert!(s.matches("!!"));
        assert!(!s.matches("ls -la"));
        assert!(!s.matches("/ls"));
        assert!(!s.matches("hello !ls"));
    }

    /// protects: `claims` is the send-site gate shape (coarser than
    /// `matches`) — a Slash row claims any `/` line, a Bang row any `!` line,
    /// and neither claims plain prose. fails_when: gate and row selection
    /// blur into one. no_claim: which row wins.
    #[test]
    fn claims_gates_by_shape_not_by_name() {
        let slash = spec("model");
        assert!(slash.claims("/model"));
        assert!(slash.claims("/not-a-command"));
        assert!(!slash.claims("!ls"));
        assert!(!slash.claims("hello"));
        let bang = bang_spec();
        assert!(bang.claims("!ls"));
        assert!(bang.claims("!"));
        assert!(!bang.claims("/model"));
        assert!(!bang.claims("hi"));
    }

    /// protects: the row's display face names the channel — `/name` for a
    /// slash row (byte-identical to the old decline line), the bare `!` for
    /// the bang row (the channel itself is the command; `name` is not a
    /// word). fails_when: a bang decline reads like a slash name, or a slash
    /// row loses its `/name`. no_claim: the sentence around the name.
    #[test]
    fn display_names_the_channel() {
        assert_eq!(spec("model").display(), "/model");
        assert_eq!(bang_spec().display(), "!");
    }

    /// protects: the send-site gate — `/` is command-shaped even with no
    /// product rows (the shell's own built-ins answer regardless), while `!`
    /// claims only when the product registered a bang row. fails_when: a
    /// feature-off product loses `!`-prefixed prose to a phantom command
    /// lane, or `/` stops gating with an empty table.
    /// no_claim: the lanes' downstream behavior.
    #[test]
    fn command_shaped_is_slash_always_and_bang_only_with_a_row() {
        assert!(command_shaped("/x", &[]));
        assert!(!command_shaped("!x", &[]));
        assert!(command_shaped("!x", &[bang_spec()]));
        assert!(!command_shaped("hello", &[bang_spec()]));
    }
}
