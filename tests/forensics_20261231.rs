//! One-shot forensics runner for session 20261231_6c77118a (composer garble).
//! Not a regression test — run manually:
//!   cargo test -p phi-agent-tui --test forensics_20261231 -- --nocapture

use std::path::Path;

use phi_agent_tui::emission_replay::{Replay, verdict_from_files};

#[test]
fn verdict_for_20261231_6c77118a_heal_capture() {
    let dir = Path::new(&std::env::var("HOME").unwrap())
        .join(".phimint/sessions/20261231_6c77118a/forensics");
    let bin = dir.join("20261231T054042-emission-heal.bin");
    let intended = dir.join("20261231T054042-heal-intended.txt");
    let (cols, rows) = (211, 58);
    if !bin.exists() || !intended.exists() {
        eprintln!("skip: session 20261231_6c77118a capture not on this machine");
        return;
    }

    let v = verdict_from_files(&bin, &intended, cols, rows).unwrap();
    println!("VERDICT: {v:?}");

    let bytes = std::fs::read(&bin).unwrap();
    let text = std::fs::read_to_string(&intended).unwrap();
    let intended_rows: Vec<&str> = text.lines().collect();
    let mut r = Replay::new(cols, rows);
    r.feed(&bytes);
    let divs = r.written_divergences(&intended_rows);
    println!("written divergences: {}", divs.len());
    for (col, row, got, want) in divs.iter().take(40) {
        println!("  row {row} col {col}: got {got:?} want {want:?}");
    }
    // The composer band lives at the bottom rows (53..58 per heal-meta caret).
    for y in 50..rows {
        println!("replayed row {y}: {:?}", r.row_text(y));
        println!(
            "intended row {y}: {:?}",
            intended_rows.get(y).unwrap_or(&"")
        );
    }
}
