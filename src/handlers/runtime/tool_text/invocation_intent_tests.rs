use super::*;
use serde_json::json;

fn label(args: serde_json::Value, budget: usize) -> String {
    args_label("Shell", &args, budget, std::path::Path::new("/tmp"))
}

fn label_for(tool: &str, args: serde_json::Value, budget: usize) -> String {
    args_label(tool, &args, budget, std::path::Path::new("/tmp"))
}

/// protects: the command gets the whole row budget — the purpose no
/// longer reserves its share first (2026-12-06 revision: purpose moved
/// to its own grey row, and the old reserve starved the command).
/// fails_when: the command is middle-cut while the row had room for it
/// whole. why_new=the reserve is gone.
#[test]
fn the_command_gets_the_whole_row_budget() {
    let out = label(
        json!({
            "command": "cargo test --all-features --workspace --all-targets 2>&1 | tail -15",
            "purpose": "再次运行测试确认全绿",
        }),
        72,
    );
    let (cmd, _) = out
        .split_once("  purpose ")
        .expect("purpose rides the tail");
    assert_eq!(
        cmd,
        "cargo test --all-features --workspace --all-targets 2>&1 | tail -15"
    );
}

/// protects: a command wider than its row is cut in the MIDDLE (the tail
/// carries the verdict) and the purpose still survives as the tail
/// segment the renderer moves under the call. fails_when: the cut drops
/// the tail, or the purpose is squeezed out.
#[test]
fn a_wider_command_keeps_its_tail_and_the_purpose() {
    let out = label(
        json!({
            "command": "cargo test --all-features --workspace --all-targets 2>&1 | tail -15",
            "purpose": "再次运行测试确认全绿",
        }),
        40,
    );
    assert!(out.contains("..."), "the command must be cut: {out}");
    assert!(
        out.contains("tail -15"),
        "the verdict tail must survive: {out}"
    );
    assert!(
        out.trim_end().ends_with("purpose 再次运行测试确认全绿"),
        "the purpose must survive: {out}"
    );
}

/// protects: the caption cap — 64 cols (32 CJK chars) is a full intent
/// phrase, and past it the tail is cut (head kept: the intent opens the
/// phrase). fails_when: a phrase at the cap is cut, or an over-long one
/// loses its head. why_new=the cap moved 40 -> 64 with the row move.
#[test]
fn the_purpose_caption_cap_is_64_cols() {
    let fits = "目的".repeat(16); // 32 CJK chars = 64 cols exactly
    let out = label(json!({"command": "cargo test", "purpose": &fits}), 120);
    assert!(
        out.trim_end().ends_with(&format!("purpose {fits}")),
        "a phrase at the cap stays whole: {out}"
    );

    let long = "目的".repeat(40); // 80 cols
    let out = label(json!({"command": "cargo test", "purpose": long}), 120);
    assert!(
        out.trim_end()
            .ends_with(&format!("purpose {}...", "目的".repeat(15))),
        "head kept, tail cut: {out}"
    );
}

/// protects: the content rule's commit half — a purpose that is the
/// row's only visible argument (payload tools: code_cell's cell code
/// never inlines) is the whole label, which is the renderer's signal to
/// keep it on the call row. fails_when: the lone purpose picks up
/// padding or a trailing separator.
#[test]
fn a_purpose_alone_is_the_whole_label() {
    let out = label_for(
        "code_cell",
        json!({
            "cells": [{"purpose": "why the cell runs", "code": "print(1)"}],
            "purpose": "统计今天各文件上传完成情况",
        }),
        80,
    );
    assert_eq!(out, "purpose 统计今天各文件上传完成情况");
}

/// protects: a call without a purpose keeps the old shape — nothing to
/// show shows nothing. fails_when: an empty `purpose=` shows up.
#[test]
fn a_call_without_a_purpose_is_unchanged() {
    let out = label(json!({"command": "cargo test --all"}), 60);
    assert!(!out.contains("purpose"), "{out}");
    assert!(out.starts_with("cargo test"), "{out}");
}
