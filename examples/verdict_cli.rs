use std::path::PathBuf;

use phi_agent_tui::emission_replay::{Verdict, verdict_from_files};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 5 {
        eprintln!("usage: verdict_cli <emission.bin> <intended.txt> <cols> <rows>");
        std::process::exit(2);
    }
    let bin = PathBuf::from(&args[1]);
    let intended = PathBuf::from(&args[2]);
    let cols: usize = args[3].parse().expect("cols");
    let rows: usize = args[4].parse().expect("rows");
    match verdict_from_files(&bin, &intended, cols, rows) {
        Ok(Verdict::Faithful) => println!("VERDICT: Faithful"),
        Ok(Verdict::MisEmitted { col, row }) => {
            println!("VERDICT: MisEmitted col={col} row={row}")
        }
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    }
}
