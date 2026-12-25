//! The invocation line's argument projection — tool name plus readable
//! arguments (the transcript's "rule 3"). JSON syntax, full paths and payload
//! bodies never spend the row's columns; values that merely spell a schema
//! default are dropped entirely. Split from `tool_text.rs` under the
//! 1000-line rule: what the row spends its columns on is one responsibility.

use phi_tui::wrap::{Elide, elide, elide_head_tail};

/// Basename of a filesystem path for an invocation line.
///
/// The file name is what identifies the call; the parent directories are the
/// same `/Users/…/projects/-Users-…/memory/` prefix repeated on every row.
/// The full path is still in `session.log` and in the tool result.
fn path_label(path: &str) -> String {
    let name = std::path::Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(path);
    // Flatten: every row value is single-spaced so the `  ` separators stay
    // unambiguous (the renderer splits the purpose tail on them).
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `(tool, key)` pairs whose schema default is `false` — a flag that only
/// carries information when it is `true`.
const FALSE_DEFAULT_FLAGS: &[(&str, &str)] = &[
    ("Shell", "background"),
    ("Edit", "replace_all"),
    ("history_list_items", "recent_first"),
    ("history_list_windows", "recent_first"),
    ("ListFiles", "recursive"),
    ("Task", "wait"),
    ("TaskOutput", "wait"),
];

/// `(tool, key, default)` numeric knobs at their schema-documented default.
/// `Shell.timeout_ms` is conditional on `background` and lives in
/// [`is_default_noise`].
const DEFAULT_NUMBERS: &[(&str, &str, u64)] = &[
    ("history_list_items", "limit", 50),
    ("history_list_windows", "limit", 20),
    ("history_read_item", "limit_chars", 3_000),
    ("history_read_item", "offset_chars", 0),
    ("history_search_contents", "limit", 10),
    ("ListFiles", "limit", 500),
    ("notes_list_files", "max_results", 50),
    ("Notes", "start_line", 1),
    ("NotesRead", "start_line", 1),
    ("notes_search_contents", "max_files", 20),
    ("notes_search_contents", "max_matches", 5),
    ("Read", "limit", 2_000),
    ("search", "max_results", 20),
    ("Task", "timeout_ms", 120_000),
    ("TaskOutput", "timeout_ms", 120_000),
];

/// The schema default for `(tool_name, key)`, when the knob has one.
fn default_number(tool_name: &str, key: &str) -> Option<u64> {
    DEFAULT_NUMBERS
        .iter()
        .find(|(t, k, _)| *t == tool_name && *k == key)
        .map(|&(_, _, d)| d)
}

/// Whether `(key, value)` only spells out the tool's schema default.
///
/// Models routinely pass every knob they see — `{"background": false,
/// "timeout_ms": 120000, "command": "cargo build"}` is one fact wearing two
/// decorations. The call still executes with those values and the raw JSON
/// stays in `session.log`; the projection only decides what the row spends
/// its columns on. "Default" means the one the schema documents (the model's
/// notion of leaving a knob alone), so `working_dir` at the workspace the
/// process runs in counts too. A real choice — `background=true`,
/// `limit=100` — is the call and always stays.
fn is_default_noise(
    tool_name: &str,
    key: &str,
    v: &serde_json::Value,
    background: bool,
    workspace_root: &std::path::Path,
) -> bool {
    match v {
        serde_json::Value::Bool(false) => FALSE_DEFAULT_FLAGS.contains(&(tool_name, key)),
        serde_json::Value::Number(n) => {
            let default = if (tool_name, key) == ("Shell", "timeout_ms") {
                // Foreground dies at the tool timeout (schema: 120000);
                // background runs until it ends (0 = never kill).
                Some(if background { 0 } else { 120_000 })
            } else {
                default_number(tool_name, key)
            };
            default.is_some_and(|d| n.as_u64() == Some(d))
        }
        serde_json::Value::String(s) => match (tool_name, key) {
            // "Wherever the tool already is": the workspace the process runs
            // in, spelled absolute or as `.`.
            ("Shell", "working_dir") | ("ListFiles", "path") | ("search", "path") => {
                let s = s.trim();
                s == "." || std::path::Path::new(s) == workspace_root
            }
            // `replace` is the Edit schema default — only a real choice
            // (`write`/`patch`) identifies the call.
            ("Edit", "mode") => s == "replace",
            _ => false,
        },
        _ => false,
    }
}

/// Argument values that identify a call, with the JSON syntax dropped.
///
/// `args_json` is a syntax dump — `{"limit": 60, "path": "/Users/…/x.md"}` —
/// whose braces, quoted keys and full paths eat the line budget while adding
/// nothing the tool name doesn't already say. The transcript shows the values
/// (rule 3: tool name + readable arguments); the raw JSON stays in the log. Values that
/// merely spell out a schema default are dropped entirely — see
/// [`is_default_noise`].
///
/// Content payloads (`content`, `old_string`/`new_string`, `old_text`/`new_text`,
/// `edits`, `patch`, `task`) are never inlined here — they are either multi-KB
/// or already rendered as the tool's structured block.
///
/// `budget` is the display columns the joined label may occupy — the room the
/// terminal actually has after the `* {tool}  ` gutter. Each value elides to
/// the columns still left, so a lone `command` fills the line instead of a
/// fixed char count truncating it while the row is still empty. Eliding
/// flattens whitespace first (`split_whitespace`), matching the old
/// `one_line` single-row contract.
pub(super) fn args_label(
    tool_name: &str,
    args: &serde_json::Value,
    budget: usize,
    workspace_root: &std::path::Path,
) -> String {
    // Payload keys shown elsewhere (structured block) or too long to inline.
    const SKIP: &[&str] = &[
        "content",
        "old_text",
        "new_text",
        "old_string",
        "new_string",
        "patch",
        "edits",
        "task",
        "description",
        "prompt",
    ];
    // Path-shaped keys: show the basename only.
    const PATHISH: &[&str] = &["path", "file", "file_path", "dir", "directory", "target"];

    let obj = match args.as_object() {
        Some(o) => o,
        None => return String::new(),
    };

    // Read's identifying detail is the range, not just the name.
    if tool_name == "Read" {
        let mut out = match obj.get("path").and_then(|v| v.as_str()) {
            Some(p) => path_label(p),
            None => String::new(),
        };
        let offset = obj.get("offset").and_then(|v| v.as_u64()).unwrap_or(0);
        let limit = obj.get("limit").and_then(|v| v.as_u64());
        // The defaults read on from the top of the file; only an explicit
        // window is a fact about this call.
        if offset > 0 {
            out.push_str(&format!(" from L{}", offset + 1));
        }
        if let Some(end) = limit
            .filter(|l| Some(*l) != default_number("Read", "limit"))
            .map(|l| offset + l)
        {
            out.push_str(&format!(" to L{end}"));
        }
        return out;
    }

    let background = obj
        .get("background")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let mut parts: Vec<String> = Vec::new();
    let mut remaining = budget;

    // The purpose is the call's intent (C 域 §3.1) — the one part of the
    // row that says WHY. Since the 2026-12-06 revision it no longer fights
    // the command for row columns: the command gets the whole row, and the
    // purpose rides a trailing `  purpose …` segment that the renderer moves
    // onto its own grey row (or keeps inline when it is the row's only
    // visible content — see `split_purpose_tail` in render/lines.rs). The
    // label is a caption, not a `key=value` argument (the `=` is exactly
    // what made it read like one). The cap is the caption's: a phrase, not
    // a paragraph (the audit keeps 200 chars; the contract is one line).
    const PURPOSE_MAX_COLS: usize = 64;
    let purpose_text = obj
        .get("purpose")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        // No call-level slot? Read the label where the tool keeps it:
        // code_cell's merged face stores `purpose` inside the cell (the
        // legacy `intent` alias stays readable), so its row keeps its
        // identifying phrase instead of going anonymous.
        .or_else(|| {
            let first = obj.get("cells")?.as_array()?.first()?;
            ["purpose", "intent"]
                .iter()
                .find_map(|key| first.get(*key).and_then(serde_json::Value::as_str))
                .map(str::trim)
                .filter(|s| !s.is_empty())
        });

    // `command` leads, bare: it IS the call (every other knob decorates it),
    // and putting it first spends the row's columns on the payload instead of
    // on flags. The rest keeps JSON (alphabetical) order.
    if let Some(serde_json::Value::String(s)) = obj.get("command") {
        let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
        if !flat.is_empty() {
            // Middle cut: a command's tail (`| tail -15`, `2>&1`) carries
            // meaning that a head-only cut drops.
            let shown = elide_middle(&flat, remaining);
            remaining = remaining.saturating_sub(phi_tui::width::str_width(&shown) + 2);
            parts.push(shown);
        }
    }
    for (k, v) in obj {
        if k == "command" || k == "purpose" {
            continue;
        }
        if SKIP.contains(&k.as_str()) {
            continue;
        }
        if is_default_noise(tool_name, k, v, background, workspace_root) {
            continue;
        }
        if PATHISH.contains(&k.as_str()) {
            if let Some(p) = v.as_str() {
                let label = path_label(p);
                if !label.is_empty() {
                    remaining = remaining.saturating_sub(phi_tui::width::str_width(&label) + 2);
                    parts.push(label);
                }
            }
            continue;
        }
        match v {
            serde_json::Value::String(s) if s.is_empty() => {}
            serde_json::Value::String(s) => {
                // A command or a pattern is worth showing whole-ish; a bare name
                // reads better without its key. `task_id` is a call's handle
                // (`bg_…`), self-identifying by shape like a basename.
                let bare = k == "name" || k == "pattern" || k == "task_id";
                let kv = if bare { String::new() } else { format!("{k}=") };
                let avail = remaining.saturating_sub(phi_tui::width::str_width(&kv));
                let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
                let shown = elide(&flat, avail, Elide::Head);
                remaining = remaining.saturating_sub(
                    phi_tui::width::str_width(&kv) + phi_tui::width::str_width(&shown) + 2,
                );
                if bare {
                    parts.push(shown);
                } else {
                    parts.push(format!("{kv}{shown}"));
                }
            }
            serde_json::Value::Number(n) => {
                // Durations speak seconds/minutes, not raw milliseconds —
                // `timeout_ms=180000` is machine talk on a human-facing row.
                if let Some(stem) = k.strip_suffix("_ms") {
                    let pretty = n.as_u64().map(fmt_ms).unwrap_or_else(|| n.to_string());
                    parts.push(format!("{stem}={pretty}"));
                } else {
                    parts.push(format!("{k}={n}"));
                }
            }
            // A flag carries information only when set — bare reads as the
            // adjective it is (`background`, `wait`), never `flag=true`.
            serde_json::Value::Bool(true) => parts.push(k.clone()),
            serde_json::Value::Bool(false) => parts.push(format!("{k}=false")),
            serde_json::Value::Null => {}
            // Objects/arrays are structure, not values — they live in the
            // structured block or the log.
            _ => {}
        }
    }
    let mut label = parts.join("  ");
    if let Some(purpose) = purpose_text {
        // Flatten first: the `  `-separator split only works because no value
        // contains a double space (see `split_purpose_tail`), and a multi-line
        // purpose must not break the row's one-line text. Head kept, tail cut
        // — the intent opens the phrase.
        let flat = purpose.split_whitespace().collect::<Vec<_>>().join(" ");
        let shown = elide(&flat, PURPOSE_MAX_COLS, Elide::Head);
        if !label.is_empty() {
            label.push_str("  ");
        }
        label.push_str("purpose ");
        label.push_str(&shown);
    }
    label
}

/// Middle truncation inside a column budget: keep the head and the tail, cut
/// the middle (phi-tui's `elide_head_tail`, budget-corrected — the helper
/// may return three columns wider than head+tail).
///
/// The tail gets about a third of the budget: a command's tail (`| tail -15`,
/// `2>&1`) says what the command really did, while the head only says which
/// program ran.
pub(super) fn elide_middle(s: &str, max_cols: usize) -> String {
    if phi_tui::width::str_width(s) <= max_cols {
        return s.to_string();
    }
    if max_cols <= 3 {
        return ".".repeat(max_cols);
    }
    let tail_cols = ((max_cols - 3) / 3).max(4).min(max_cols - 3);
    let head_cols = max_cols - 3 - tail_cols;
    elide_head_tail(s, head_cols, tail_cols)
}

/// Milliseconds in the unit a human would say: `180000` → `3m`, `12000` →
/// `12s`. Sub-second stays raw (`500ms`) — rounding there would lie.
pub(super) fn fmt_ms(ms: u64) -> String {
    if ms >= 60_000 && ms.is_multiple_of(60_000) {
        format!("{}m", ms / 60_000)
    } else if ms >= 1_000 && ms.is_multiple_of(1_000) {
        format!("{}s", ms / 1_000)
    } else {
        format!("{ms}ms")
    }
}

#[cfg(test)]
mod wire_face_tests {
    use super::args_label;
    use serde_json::json;
    use std::path::Path;

    fn label(tool: &str, args: serde_json::Value) -> String {
        args_label(tool, &args, 120, Path::new("/tmp"))
    }

    /// protects: the `Edit` payload keys (`old_string`/`new_string`/`content`/
    /// `edits`/`patch`) never inline — the diff block or the fold shows them.
    /// fails_when: a replacement body leaks `old_string=…` onto the row.
    #[test]
    fn edit_payload_never_inlines() {
        let out = label(
            "Edit",
            json!({
                "path": "src/main.rs",
                "mode": "replace",
                "old_string": "fn main() {}",
                "new_string": "fn main() { run(); }",
                "purpose": "wire the entry point",
            }),
        );
        assert!(!out.contains("old_string"), "{out}");
        assert!(!out.contains("new_string"), "{out}");
        assert!(out.contains("main.rs"), "{out}");
        assert!(
            out.trim_end().ends_with("purpose wire the entry point"),
            "{out}"
        );

        let batch = label(
            "Edit",
            json!({
                "path": "a.rs",
                "mode": "replace",
                "edits": [{"old_text": "a", "new_text": "b"}],
            }),
        );
        assert!(!batch.contains("edits"), "{batch}");
        assert!(!batch.contains("old_text"), "{batch}");
    }

    /// protects: `mode` only spends the row when it is a choice — `replace`
    /// is the schema default and vanishes; `write`/`patch` identify the call.
    /// fails_when: `mode=replace` decorates every replace row.
    #[test]
    fn edit_mode_only_shows_when_it_is_a_choice() {
        let replace = label(
            "Edit",
            json!({"path": "a.rs", "mode": "replace", "purpose": "p"}),
        );
        assert!(!replace.contains("mode="), "{replace}");
        let write = label(
            "Edit",
            json!({"path": "a.rs", "mode": "write", "content": "x", "purpose": "p"}),
        );
        assert!(write.contains("mode=write"), "{write}");
    }

    /// protects: `Read`'s identifying detail is the window, spelled in lines
    /// (`from L101`), with the default page (top, 2000 lines) dropped.
    /// fails_when: a paged read shows `offset=100`-style machine numbers.
    #[test]
    fn read_window_spells_lines_and_drops_defaults() {
        let paged = label(
            "Read",
            json!({"path": "/tmp/x.rs", "offset": 100, "limit": 50}),
        );
        assert!(paged.contains("x.rs"), "{paged}");
        assert!(paged.contains("from L101"), "{paged}");
        assert!(paged.contains("to L150"), "{paged}");

        let top = label("Read", json!({"path": "/tmp/x.rs", "limit": 2000}));
        assert!(!top.contains("from L"), "{top}");
        assert!(!top.contains("to L"), "{top}");

        let short = label("Read", json!({"path": "/tmp/x.rs", "limit": 10}));
        assert!(short.contains("to L10"), "{short}");
    }

    /// protects: `Shell` knobs at their schema default vanish — the command
    /// leads bare, and `background=false`/`timeout_ms=120000`/the workspace
    /// `working_dir` add nothing. fails_when: default knobs decorate the row.
    #[test]
    fn shell_default_knobs_vanish() {
        let out = label(
            "Shell",
            json!({
                "command": "cargo test",
                "background": false,
                "timeout_ms": 120000,
                "working_dir": "/tmp",
            }),
        );
        assert!(out.starts_with("cargo test"), "{out}");
        assert!(!out.contains("background"), "{out}");
        assert!(!out.contains("timeout"), "{out}");
        assert!(!out.contains("working_dir"), "{out}");
    }
}
