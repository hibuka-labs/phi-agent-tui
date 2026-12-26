//! Syntax-token annotation for diff hunks.
//!
//! The producer (`code_intel::highlight`) runs on whole source documents so
//! cross-line strings and comments stay right; this maps its doc-level spans
//! onto the per-line runs a [`phi_tui::lines::DiffLine`] carries. Del rows read the old
//! document, Add/Context rows the new one (the column follows the file as it
//! stands after the edit).

use std::collections::HashMap;
use std::ops::Range;

use phi_tui::lines::{DiffHunk, DiffLineKind, TokenKind};

use code_intel::highlight::highlight;

/// Attach `tokens` to every diff line: kinds mapped 1:1 from the highlight
/// vocabulary, ranges rebased into the line text. A path with no grammar (or
/// an unhighlightable size) leaves the rows plain.
pub(super) fn annotate(hunks: &mut [DiffHunk], old_src: &str, new_src: &str, path: &str) {
    let old_side = side_tokens(old_src, path);
    let new_side = side_tokens(new_src, path);
    for hunk in hunks {
        for dl in &mut hunk.lines {
            let (table, line_no) = match dl.kind {
                DiffLineKind::Del => (&old_side, dl.old_line),
                DiffLineKind::Add | DiffLineKind::Context => {
                    (&new_side, dl.new_line.or(dl.old_line))
                }
            };
            if let Some(tokens) = line_no.and_then(|n| table.get(&(n as usize))) {
                dl.tokens = tokens.clone();
            }
        }
    }
}

/// Per-line (1-based) token runs for one source document.
fn side_tokens(src: &str, path: &str) -> HashMap<usize, Vec<(Range<usize>, TokenKind)>> {
    // Guard the paint: the highlighter allocates per byte, and this rides the
    // event path. Past the cap the rows stay plain (same policy as the tool's
    // diff-context detail).
    const MAX_HIGHLIGHT_BYTES: usize = 512 * 1024;
    if src.len() > MAX_HIGHLIGHT_BYTES {
        return HashMap::new();
    }
    let spans = highlight(src, path);
    if spans.is_empty() {
        return HashMap::new();
    }
    // Line start offsets (byte), 1-based line numbers downstream.
    let mut starts: Vec<usize> = Vec::new();
    let mut off = 0usize;
    for line in src.split_inclusive('\n') {
        starts.push(off);
        off += line.len();
    }
    let mut map: HashMap<usize, Vec<(Range<usize>, TokenKind)>> = HashMap::new();
    for (range, kind) in spans {
        let Some(kind) = map_kind(kind) else {
            continue;
        };
        // First line the span touches (spans can cross lines; split them).
        let mut idx = match starts.binary_search(&range.start) {
            Ok(i) => i,
            Err(i) => i - 1,
        };
        let mut cursor = range.start;
        while cursor < range.end && idx < starts.len() {
            let line_start = starts[idx];
            // The line body ends before its line break; diff lines carry the
            // text without the break (and without a CR in CRLF files).
            let mut line_end = src[line_start
                ..range
                    .end
                    .min(starts.get(idx + 1).copied().unwrap_or(src.len()))]
                .find('\n')
                .map(|p| line_start + p)
                .unwrap_or(
                    range
                        .end
                        .min(starts.get(idx + 1).copied().unwrap_or(src.len())),
                );
            if line_end > line_start && src.as_bytes()[line_end - 1] == b'\r' {
                line_end -= 1;
            }
            let seg_start = cursor.max(line_start);
            let seg_end = range.end.min(line_end);
            if seg_start < seg_end {
                map.entry(idx + 1)
                    .or_default()
                    .push((seg_start - line_start..seg_end - line_start, kind));
            }
            cursor = seg_end + 1; // step over the line break
            idx += 1;
        }
    }
    map
}

/// Highlight vocabulary → the diff-row taxonomy.
fn map_kind(kind: &str) -> Option<TokenKind> {
    Some(match kind {
        "comment" => TokenKind::Comment,
        "string" => TokenKind::String,
        "number" => TokenKind::Number,
        "constant" => TokenKind::Constant,
        "keyword.storage" => TokenKind::Storage,
        "keyword" => TokenKind::Keyword,
        "function" => TokenKind::Function,
        "type" => TokenKind::Type,
        "operator" => TokenKind::Operator,
        "variable" => TokenKind::Variable,
        "property" => TokenKind::Property,
        "attribute" => TokenKind::Attribute,
        "punctuation" => TokenKind::Punct,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use phi_tui::lines::DiffLine;

    fn hunk_of(dl: DiffLine) -> DiffHunk {
        DiffHunk {
            header: String::new(),
            edit_index: 0,
            lines: vec![dl],
        }
    }

    fn line(kind: DiffLineKind, text: &str, old: Option<u32>, new: Option<u32>) -> DiffLine {
        DiffLine {
            kind,
            text: text.to_string(),
            old_line: old,
            new_line: new,
            tokens: Vec::new(),
        }
    }

    /// protects: doc-level highlighting lands per line with in-line ranges,
    /// side-correct (del reads old, add reads new). fails_when: a `let` on a
    /// del row is untagged or the ranges point into the wrong text.
    #[test]
    fn tokens_land_per_line_with_rebased_ranges() {
        let mut hunks = vec![hunk_of(line(
            DiffLineKind::Del,
            "    let x = 1;",
            Some(2),
            None,
        ))];
        annotate(
            &mut hunks,
            "fn a() {\n    let x = 1;\n}\n",
            "fn a() {\n    let x = 2;\n}\n",
            "a.rs",
        );
        let tokens = &hunks[0].lines[0].tokens;
        let hit = |needle: &str| {
            let pos = "    let x = 1;".find(needle).unwrap();
            tokens
                .iter()
                .find(|(r, _)| r.contains(&pos))
                .map(|(_, k)| *k)
        };
        assert_eq!(hit("let"), Some(TokenKind::Storage));
        assert_eq!(hit("1"), Some(TokenKind::Number));
    }

    /// protects: no grammar → rows stay plain, never panics. fails_when: an
    /// unknown extension crashes or fabricates tokens.
    #[test]
    fn unknown_path_leaves_rows_plain() {
        let mut hunks = vec![hunk_of(line(DiffLineKind::Add, "hello", None, Some(1)))];
        annotate(&mut hunks, "", "hello\n", "a.unknownext");
        assert!(hunks[0].lines[0].tokens.is_empty());
    }
}
