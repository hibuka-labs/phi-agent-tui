use super::conclusion_label;

/// protects: the four high-frequency conclusion labels re-read the real
/// result heads as sentences (design §4). fails_when: a label drifts
/// from the pinned form. no_claim: the payload's body.
#[test]
fn labels_re_read_the_real_heads() {
    assert_eq!(
        conclusion_label(
            "Read",
            "File: /a/b/phimint-code-review.md (lines 1-29 of 29)\n     1|---"
        ),
        Some("read phimint-code-review.md (29 lines)".to_string())
    );
    assert_eq!(
        conclusion_label(
            "search",
            "20 match(es) for 'VerifyGate|ledger':\nsrc/x.rs:1: hit"
        ),
        Some("found 20 matches (VerifyGate|ledger)".to_string())
    );
    assert_eq!(
        conclusion_label("ListFiles", "Listing '.' (19 files, 20 dirs):\n  .git/"),
        Some("listed 19 files (.)".to_string())
    );
    assert_eq!(
        conclusion_label("RepoMap", "Repository layout (1 module, 126 files):\n  ./"),
        Some("repo map (1 module, 126 files)".to_string())
    );
}

/// protects: an unrecognised head (or a tail tool) falls back to the
/// caller's stock display instead of guessing (unrecognised heads fall back untouched).
/// fails_when: the label fn fabricates a sentence out of noise.
#[test]
fn unknown_heads_fall_back() {
    assert_eq!(
        conclusion_label("Diagnostics", "No LSP server is registered"),
        None
    );
    assert_eq!(conclusion_label("Read", "weird shape here"), None);
    assert_eq!(conclusion_label("ToolSearch", "any text"), None);
}
