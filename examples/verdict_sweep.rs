use std::collections::BTreeMap;
use std::path::PathBuf;

use phi_agent_tui::emission_replay::Replay;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 5 {
        eprintln!("usage: verdict_sweep <emission.bin> <intended.txt> <cols> <rows>");
        std::process::exit(2);
    }
    let bin = PathBuf::from(&args[1]);
    let intended_path = PathBuf::from(&args[2]);
    let cols: usize = args[3].parse().expect("cols");
    let rows: usize = args[4].parse().expect("rows");

    let bytes = std::fs::read(&bin).expect("bin");
    let text = std::fs::read_to_string(&intended_path).expect("intended");
    let intended: Vec<&str> = text.lines().collect();

    let mut r = Replay::new(cols, rows);
    r.feed(&bytes);

    let hits = r.written_divergences(&intended);
    println!("total_divergences={}", hits.len());
    let mut by_row: BTreeMap<usize, Vec<(usize, char, char)>> = BTreeMap::new();
    for (x, y, got, want) in hits {
        by_row.entry(y).or_default().push((x, got, want));
    }
    for (y, cells) in &by_row {
        let mut show = cells.clone();
        show.truncate(24);
        let face: String = show
            .iter()
            .map(|(x, g, w)| format!("@{x} '{g}'≠'{w}'"))
            .collect::<Vec<_>>()
            .join(" ");
        println!("row {y} ({} cells): {face}", cells.len());
    }
}
