# Changelog

All notable changes to phi-agent-tui.

## [Unreleased]

## [0.9.1] - 2026-12-29

### Fixed

- **Keys arrive as keys again on Windows.** `console_input` wraps every
  raw-mode entry and drops `ENABLE_VIRTUAL_TERMINAL_INPUT` so conhost
  translates reports into VK / mouse records again instead of byte records
  that lose the ESC byte and leak `[A` / `[B` fragments into the composer
  (arrow history, pick filters, Esc). `mouse_report_guard` strips
  report-shaped key fragments some stacks still deliver as bare characters,
  and `pick_confirm` refuses junk typed names — `/model` or leaked
  fragments close the modal without saving instead of writing a model name
  into `config.json`.

- **Slow screen refresh on slower machines.** The emission ring trimmed its
  front on every write — an O(cap) copy the renderer paid per span (the
  crossterm backend writes per changed cell), so a scrolled frame cost
  writes × 256 KiB of memmove. The trim is amortized over 64 KiB of pushes,
  and the screen audit (which walked every painted cell per draw) is
  sampled at 1 Hz — forensics only needs a sample; capture semantics are
  unchanged.

## [0.8.0] - 2026-12-26

### Added

- **The transcript has a column model.** Markers (tool state dots, the
  comment dot) stay in the two-wide slot at columns 0-1 and everything
  textual starts at column 2: tool names lose the extra space after the dot,
  comment blocks wear one dot at the head with hanging continuations,
  thinking summaries and expansions sit on the same column, and the
  streaming tail and loose thoughts wear the same chrome so a commit never
  shifts rows. Rows carry `lead` through to the visual map, so a copy stays
  prose.

- **A CC-style diff block.** Context rows, bands and syntax colors: the
  diff hangs at the ladder's content column with the sign glued to the code
  and the band starting at the block.

- **The resume replay keeps the head and the tail.** A long resumed
  conversation used to replay whole into the transcript — unbounded rows at
  startup. The replay now keeps the first and last N messages (256 per end
  by default) and one quiet grey row stands in for the hidden middle.

- **The resume replay shows the live skeleton rows, not raw tool dumps.**
  The bright rows — what the call did, what it concluded — are back; the
  first-line preview of raw tool output is gone.

- **One teaching per row.** The mode row's trailing hint names the most
  pressing key and steps aside for stronger teachers: typed text hides the
  whole teaching segment (the mode badge is state and stays), a right-slot
  notice carries its own action, and the task badge teaches its own manage
  key. The interrupt key outranks them all while a turn runs.

- **Forensics grew a heal-capture pair, a busy-window probe and a boot
  width calibration** — the three probes the screen-integrity work needs.

### Fixed

- **A bare Esc during a turn interrupts without eating the draft.** The
  draft is the user's own typing and an interrupt must never eat it. A
  chord (a terminal or desktop binding may own it) and an auto-Repeat are
  swallowed whole, so nothing the Esc key delivers mid-turn reaches the
  draft-clearing arm.

- **The spinner patch repaints the marker slot, not the bare frame.** The
  running-row patch used to collapse the two-column marker slot to one and
  glue the tool name off the text column while the row animated; the slot
  is now built through `marker_slot()` at both the build and the patch
  site.

- **Content rows paint at policy width**, so a row's paint matches the
  width the layout budgeted for it.

## [0.8.0] - 2026-12-25

### Added
- **The `Theme.code` accent slot.** Inline code, links, math and headings take
  the periwinkle accent (`#C3C9FF`) through the new `code` slot, fed into
  `phi_tui::markdown::render_markdown_with`; the user voice mark moves to a
  pale cyan (`#98D8DB`). Both hues are pinned truecolor — ANSI Cyan is
  terminal-defined, and the voice mark must not drift across terminals.
- **The tool-row state dot is a solid `●`** on settled and queued rows. Its
  width is budgeted (counts 2 via `phi_tui::width`) and the row's budget math
  measures the glyph instead of assuming one column — a CJK font paints it two
  wide, a Latin font one, and the row fits either way.
- **The mode row wears a `>>` chevron anchor and a running interrupt hint.**
  The lamp takes the badge's light so the row reads as one indicator; the hint
  rides only while a turn runs. New copy slot: `CopyTable::interrupt_hint`.

### Fixed
- **Subagent rows ride the Shell row contract.** The head is middle-cut to the
  row budget and the purpose lands on its own grey caption row, instead of
  running past the terminal and sticking the purpose to the line end.

### Changed
- Dependencies: `phi-tui` 0.8.0, `phi-agent` 0.26.2, `phi-kernel-tools`
  0.17.3, `phi-telemetry` 0.10.1, `log-core` 0.1.5.

## [0.7.1] - 2026-12-13

### Added
- Churn episodes inline + session churn badge; wake-injection labels
- A queued steer carries its image chips; purpose caption under the call row
- Intent-preserving invocation rows; rtk-rewritten shell command in the call row

### Fixed
- Selection hit-test against the last painted window
- Marked-text residue healed at the composition boundary
- Map tail dropped before building (copy no longer reads the next row)


## [0.7.0] - 2026-12-04

### Added
- **The privilege ladder is pinned, not implied.** `RuntimeApprovalMode` still
  does NOT derive `Ord` — the enum's variant order is an accident waiting to
  happen, and a silent reorder would quietly change what "stricter" means.
  `privilege_rank()` is now the only legal way to compare: `deny=0 < ask=1 <
  auto=2`. A comment nails the reason, and a grep guard test keeps a
  hand-written comparison from creeping back in.

- **Copying works over SSH.** The terminal's clipboard is the fallback when
  the system clipboard is unreachable: `Osc52Mode` says how the escape
  sequence should be written, `ClipboardPath` names where the system
  clipboard lives, `CopyOutcome` says what happened, and
  `copy_with_fallback` tries the system path first and falls back to the
  terminal's own.

- **The transcript has a display axis.** Rows can now hide a tool's call, its
  result, or both (`ToolDisplay`), the thinking panel folds to a settled
  thought, titles fold into one-row meta rows, and a prose handoff marks
  the box a result was handed off in. The result carries a truncation
  provenance hint so a cut row can say why it was cut.

- **The turn settle repaints fully.** Terminal residue left over from the
  turn's own rendering healed itself; the repaint is full, not partial.

- **A press off the content arms the drag instead of killing it.** The mouse
  handler no longer drops the interaction when the press lands outside the
  content area.

- **A contained panic leaves the terminal armed.** When a run's panic was
  caught, the terminal could be left in a raw-mode state that made the shell
  unusable; the terminal is restored.

- **The session's custom metrics flush at quit.** The custom metrics a
  session recorded were lost when the process ended; they are written out.

### Changed
- **Wake delivery is delegated to the framework.** The background-task wake
  is `phi_agent::bg_wake`'s policy now; the TUI supplies the registry
  observations and executes the side effects.

- **Rendering materializes a window, not the whole transcript.** The frame
  cost is O(window) and the commit cost is O(new) — a long session no longer
  re-renders everything on every turn.

- **Dependency requirements bumped.** `phi-agent` 0.25.0 → 0.26.0 and
  `phi-kernel-tools` 0.17.0 → 0.17.1 — one version of each family crate in
  the graph.

## [0.6.0] - 2026-11-27

### Added
- **Scrolling no longer flips your input history.** Some terminals (FinalShell
  on macOS) translate one wheel gesture into a real wheel event plus
  synthesized bare ↑/↓ keys; the arrow half reached the composer and jumped
  to an old entry, so a scroll read as "the composer flipped". `ShellSpec`
  gains `scroll_arrow_guard`: a bare ↑/↓ that rides in on wheel activity (same
  drained batch, or within 300ms of the last wheel event) is dropped, while
  real keystrokes and Alt+↑/↓ cursor movement pass through. The batch is
  pre-scanned before any key dispatch, so the decision does not depend on
  which stream the terminal sends first.
- **The status bar shows the window the provider measured.** A usage event
  carries the provider's own accounting for the latest call, so the status
  bar reports that number instead of a local estimate — and takes the
  provider total when there is one, because on the OpenAI protocol
  `prompt_tokens` already includes the cache-served slice and summing the
  fields would double-count it.

### Changed
- **Verdict and notice rows are quiet chrome.** One style run over the whole
  row at the theme's chrome slot; the text is unchanged, so rows still
  soft-wrap like prose, and the exit dump keeps fixed banner art out of the
  scrollback. Tool rows fold the command detail only when the row could not
  show it whole.
- **`phi-agent` requirement bumped from 0.24.1 to 0.25.0** and
  **`phi-kernel-tools` from 0.16.1 to 0.17.0** — one version of each family
  crate in the graph.

## [0.5.0] - 2026-11-20

### Added
- **The picture labels ride into history.** The capture path
  (`<image name=N path="...">`) follows the pixels into history, so an
  evicted picture stays recoverable — the window-reset residue parser reads
  the path fields back out.

### Fixed
- **A panic restores the mouse.** The panic hook now runs the full terminal
  restore (raw mode, mouse reporting, alternate screen). It is the only
  restore that runs when a panic aborts, and skipping the mouse resets left
  the emulator emitting mouse-report fragments into whatever shell inherited
  the terminal.

### Changed
- **Breaking (dependency):** `phi-agent` requirement bumped from 0.23.0 to
  0.24.0, `phi-kernel-tools` from 0.15.0 to 0.16.0 and `phi-telemetry` from
  0.9.0 to 0.10.0.

### License
- **Dual-licensed as MIT OR Apache-2.0.**

## [0.4.1] - 2026-11-16

### Fixed
- **The refused-keyboard-pop test no longer fails on Windows.** The test
  modelled the legacy console API's refusal as a failed *write*, but the
  API refuses the kitty keyboard pop *before* it is ever written — so on
  Windows the escape sequence never reached the writer and the mock could
  not see the attempt. The test now asserts the observable invariant that
  holds on every platform (the alternate screen is still left behind the
  refused pop) and adds a Windows twin that pins the console-API contract.

## [0.4.0] - 2026-11-16

### Fixed
- **The exit replay defaults to the summary.** Replaying what the session
  ended with showed every line instead of the summary the user actually
  wants to read.

- **The kitty keyboard push is best-effort, not a startup gate.** A
  terminal that does not support the keyboard protocol used to stop the
  session from starting. It now starts, and the push is skipped.

- **Ctrl+H deletes backward instead of typing `h`.** The composer read
  Ctrl+H as a character.

### Changed
- **Breaking (dependency):** `phi-agent` requirement bumped from 0.22.0
  to 0.23.0, `phi-kernel-tools` from 0.14.1 to 0.15.0 and `phi-telemetry`
  from 0.8.0 to 0.9.0, keeping the family on a single version of each
  crate.

## [0.3.0] - 2026-11-14

### Added
- **Attention lines get their own face.** A `push_notice_line` path wraps
  engine notices as amber `LineKind::Notice` lines — the counterpart of the
  red error line, so a warning that means "look at this" no longer reads as
  "something broke". An engine notice that arrives while the run is still
  settling waits for the turn to land before it is shown, so the user sees
  one settled transcript instead of a line that jumps.

### Changed
- **Breaking (dependency):** `phi-agent` requirement bumped from 0.21.0 to
  0.22.0, `phi-tui` from 0.4.0 to 0.5.0, `phi-kernel-tools` from 0.13.0 to
  0.14.0, `phi-telemetry` from 0.7.5 to 0.8.0 and `log-core` from 0.1.4 to
  0.1.5, keeping the framework on a single version of each family crate.



## [0.2.0] - 2026-11-09

### Added
- **Two death sweeps for the task rows, with their exemptions** (Rev 2026-11-04).
  The all-complete sweep fires when nothing is running and no failure is
  unacknowledged; the turn-end sweep fires at the root turn end, so a corpse
  never crosses a turn. The pinned row is exempt — the inspection freeze keeps
  the row the user is reading alive past its death point.
- **Typing takeover**: typing, Enter or paste hands the keyboard back to the
  composer, so the reply is readable on the root transcript. The list's own
  keys (↑↓/Esc/Ctrl+T/Home/End/PgUp/PgDn) never steal focus.

### Changed
- **The task face shows live rows instead of a count strip** (Rev 2026-11-04).
  The middle panel renders the rows themselves — running rows, an
  unacknowledged failure as a red remnant, and the pinned row. Rows are keyed
  by id (`FocusTarget::TaskList(id)`), so focus follows the row across a
  re-render instead of an index that a dying row shifts. The frameless live
  face is capped at 6 rows and reuses the framed row render with the files
  column stripped.

- **Character-level mouse selection.** Press and drag selects exactly the
  characters under the pointer — not whole lines. The press snaps to the
  first cell of the glyph (a wide CJK glyph selects whole, not half), a
  double click takes the word, a triple click the block, and the right-click
  menu copies the selection. Highlighting paints the selected cells, not the
  whole row.
- **A screenshot can be pasted into the composer** — the picture rides the
  wire request as an image, behind a capability gate that asks the model
  registry whether the live model can see it.
- **Input history.** The composer keeps what was sent and brings it back with
  the history keys, filtered to the current workspace.

### Changed
- **Breaking (dependency):** `phi-agent` 0.21.0, `phi-tui` 0.4.0,
  `phi-kernel-tools` 0.13.0.
- The app, the render pass and the run loop moved into directories
  (`app/`, `render/`, `run/`); internal reorganization, no API change.

## [0.1.0] — 2026-11-02

First release: the terminal-app shell extracted from phimint's TUI as a
reusable framework crate.

### Added

- `ShellSpec` (data config) + `ShellHandles` (live objects) wire-up and
  `run(spec, agent, handles)` — the product assembles its own
  `phi_agent::PhiAgent`; the shell never builds an agent.
- Event loop with input pump, turn submission discipline (Esc/Enter duality,
  queued steering, held slash commands), and periodic self-heals (terminal
  size, raw-mode).
- Transcript translation and rendering over `phi-tui`, with the mouse
  hit-testing protocol and a semantic `Theme` (class-name tokens resolved at
  render time; defaults are the reference product's palette).
- Approval/ask interaction machinery: queue, popup, timeout, Esc/Enter
  discipline, two-key consent gate. Mechanism only — grading tables and risk
  wording stay product-side (`CopyTable` / `ApprovalCopy` wording slots).
- Session picker skeleton and resume support behind `Option<SessionIo>`
  (`None` = the product is not session-based: `/resume` has no row, no
  picker, no replay).
- Panel tiers: shallow event synthesis (synthetic turns with the
  idle-only timing invariant), middle layout slots (tips band, status-band
  face), deep view modes (`task_panel`, pickers).
- Synthetic-turn delivery policies: `bg_wake` (background-task auto-wake with
  hold/batch/quiet-window/report-once) and `child_results` (child-report
  fan-in batching).
- Product hook slots (update check, tips, notices, title generation, skill
  bridge, submit/reopen/session boot/end, panel tick) — every hook runs
  behind a guard: a panicking hook degrades to a documented fallback and
  leaves a flipbook trace instead of killing the event loop.
- Flipbook instrumentation (`frame_log`), exit transcript replay
  (`exit_dump`), and Unix termios self-heal (`term_guard`).

[Unreleased]: https://github.com/hibuka-labs/phi-agent-tui/compare/v0.4.1...HEAD
[0.4.1]: https://github.com/hibuka-labs/phi-agent-tui/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/hibuka-labs/phi-agent-tui/compare/v0.3.0...v0.4.0
[0.1.0]: https://github.com/hibuka-labs/phi-agent-tui/releases/tag/v0.1.0
