//! `cairn-sim`: replay converted tapes through the engine.
//!
//! ```text
//! cairn-sim replay TAPE.jsonl [--history H.run] [--keep-going N] [--verbose] [--json]
//! cairn-sim run-all --inventory INV.jsonl --tapes DIR [--history-dir DIR] [--out FILE] [--keep-going N]
//! ```
//!
//! `replay` prints `tape_replay.py`'s result JSON (`--json`: on one line). `run-all` writes the
//! `tape-results.json` rows of `tape_run_all.py` (to stdout without `--out`).

use std::path::PathBuf;
use std::process::ExitCode;

use serde_json::Value;

fn usage() -> ExitCode {
    eprintln!(
        "usage:\n  cairn-sim replay TAPE.jsonl [--history H.run] [--keep-going N] [--verbose] [--json]\n  \
         cairn-sim run-all --inventory INV.jsonl --tapes DIR [--history-dir DIR] [--out FILE] [--keep-going N]"
    );
    ExitCode::from(2)
}

/// Python's `json.dumps(x, indent=1)` layout (key order aside).
fn pretty(v: &Value) -> String {
    let mut buf = Vec::new();
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b" ");
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, fmt);
    serde::Serialize::serialize(v, &mut ser).ok();
    String::from_utf8(buf).unwrap_or_default()
}

struct Args {
    positional: Vec<String>,
    opts: std::collections::HashMap<String, String>,
    flags: std::collections::HashSet<String>,
}

fn parse(args: &[String]) -> Option<Args> {
    let mut a = Args {
        positional: Vec::new(),
        opts: std::collections::HashMap::default(),
        flags: std::collections::HashSet::default(),
    };
    let mut it = args.iter();
    while let Some(x) = it.next() {
        match x.as_str() {
            "--verbose" | "--json" => {
                a.flags.insert(x.clone());
            }
            o if o.starts_with("--") => {
                a.opts.insert(o.to_string(), it.next()?.clone());
            }
            _ => a.positional.push(x.clone()),
        }
    }
    Some(a)
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let Some((cmd, rest)) = argv.split_first() else {
        return usage();
    };
    let Some(a) = parse(rest) else { return usage() };
    let keep_going: usize = a
        .opts
        .get("--keep-going")
        .and_then(|k| k.parse().ok())
        .unwrap_or(0);
    match cmd.as_str() {
        "replay" => {
            let [tape] = a.positional.as_slice() else {
                return usage();
            };
            let history = match a.opts.get("--history") {
                Some(h) => match std::fs::read_to_string(h)
                    .map_err(|e| e.to_string())
                    .and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))
                {
                    Ok(v) => Some(v),
                    Err(e) => {
                        eprintln!("{h}: {e}");
                        return ExitCode::from(1);
                    }
                },
                None => None,
            };
            match cairn_sim::replay(
                &PathBuf::from(tape),
                history,
                keep_going,
                a.flags.contains("--verbose"),
            ) {
                Ok(v) => {
                    if a.flags.contains("--json") {
                        println!("{v}");
                    } else {
                        println!("{}", pretty(&v));
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{e}");
                    ExitCode::from(1)
                }
            }
        }
        "run-all" => {
            let (Some(inv), Some(tapes)) = (a.opts.get("--inventory"), a.opts.get("--tapes"))
            else {
                return usage();
            };
            let text = match std::fs::read_to_string(inv) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("{inv}: {e}");
                    return ExitCode::from(1);
                }
            };
            let heads: Vec<Value> = text
                .lines()
                .filter(|l| !l.trim().is_empty())
                .filter_map(|l| serde_json::from_str(l).ok())
                .collect();
            let hist = a.opts.get("--history-dir").map(PathBuf::from);
            let results = cairn_sim::run_all::run_all(
                heads,
                &PathBuf::from(tapes),
                hist.as_deref(),
                keep_going,
            );
            let out = pretty(&Value::Array(results));
            match a.opts.get("--out") {
                Some(p) => {
                    if let Err(e) = std::fs::write(p, out) {
                        eprintln!("{p}: {e}");
                        return ExitCode::from(1);
                    }
                }
                None => println!("{out}"),
            }
            ExitCode::SUCCESS
        }
        _ => usage(),
    }
}
