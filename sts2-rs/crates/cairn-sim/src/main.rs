//! `cairn-sim`: replay converted tapes through the engine.
//!
//! ```text
//! cairn-sim replay TAPE.jsonl [--history H.run] [--keep-going N] [--verbose] [--json]
//! cairn-sim run-all --inventory INV.jsonl --tapes DIR [--history-dir DIR] [--out FILE] [--keep-going N]
//!     [--spgn DIR;DIR --tape-convert EXE [--game-history DIR;DIR] [--game-builds DIR]] [--md FILE [--triage FILE]]
//! cairn-sim check --tape-convert EXE [--game-builds DIR] --out DIR [--version V] [--history DIR;DIR] [--own-history DIR] PATH[;PATH]
//! cairn-sim why-not [HEADER.json | -]
//! cairn-sim seek TAPE.jsonl (--floor N | --record S | --list | --all OUT_DIR) [--start OUT.cairnstart.json
//!     --tape-file TAPE.spgn] [--save OUT.json] [--unlocks-from PROGRESS] [--history H.run] [--json OUT]
//! ```
//!
//! `replay` prints `tape_replay.py`'s result JSON (`--json`: on one line). `run-all` writes the
//! `tape-results.json` rows of `tape_run_all.py` (to stdout without `--out`); with `--spgn` it first reads every tape's header
//! into `--inventory` and converts the usable tapes missing from `--tapes` with tape-convert; `--md` writes
//! `tape-results.md`. `--game-builds DIR` (run-all, check): convert each tape with `DIR/<its build>/data_sts2_*_x86_64`
//! when that folder exists (one tape-convert per build), else with the inherited `STS2_DATA`. `check` is
//! `sim_check.py`, the simulator step of a test-environment check. `why-not` prints why the engine can't model the
//! tape with that header (tape-convert's inventory line), exit code 1, or nothing, exit code 0.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::Value;

fn usage() -> ExitCode {
    eprintln!(
        "usage:\n  cairn-sim replay TAPE.jsonl [--history H.run] [--keep-going N] [--verbose] [--json]\n  \
         cairn-sim run-all --inventory INV.jsonl --tapes DIR [--history-dir DIR] [--out FILE] [--keep-going N]\n    \
         [--spgn DIR;DIR --tape-convert EXE [--game-history DIR;DIR] [--game-builds DIR]] [--md FILE [--triage FILE]]\n  \
         cairn-sim check --tape-convert EXE [--game-builds DIR] --out DIR [--version V] [--history DIR;DIR] [--own-history DIR] PATH[;PATH]\n  \
         cairn-sim why-not [HEADER.json | -]\n  \
         cairn-sim seek TAPE.jsonl (--floor N | --record S | --list | --all OUT_DIR) [--start OUT --tape-file TAPE.spgn]\n    \
         [--save OUT.json] [--unlocks-from PROGRESS] [--history H.run] [--json OUT]"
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

fn parse(args: &[String], flags: &[&str]) -> Option<Args> {
    let mut a = Args {
        positional: Vec::new(),
        opts: std::collections::HashMap::default(),
        flags: std::collections::HashSet::default(),
    };
    let mut it = args.iter();
    while let Some(x) = it.next() {
        match x.as_str() {
            f if flags.contains(&f) => {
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
    let flags: &[&str] = if cmd == "seek" {
        &["--list"]
    } else {
        &["--verbose", "--json"]
    };
    let Some(a) = parse(rest, flags) else {
        return usage();
    };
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
            match run_all_cmd(&a, inv, tapes, keep_going) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("{e}");
                    ExitCode::from(1)
                }
            }
        }
        "check" => match check_cmd(&a) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(1)
            }
        },
        "why-not" => {
            let src = a.positional.first().map_or("-", String::as_str);
            let text = if src == "-" {
                let mut t = String::new();
                if let Err(e) = std::io::Read::read_to_string(&mut std::io::stdin(), &mut t) {
                    eprintln!("stdin: {e}");
                    return ExitCode::from(2);
                }
                t
            } else {
                match std::fs::read_to_string(src) {
                    Ok(t) => t,
                    Err(e) => {
                        eprintln!("{src}: {e}");
                        return ExitCode::from(2);
                    }
                }
            };
            match serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}').trim()) {
                Ok(h) if h.is_object() => match cairn_sim::run_all::why_not(&h) {
                    Some(why) => {
                        println!("{why}");
                        ExitCode::from(1)
                    }
                    None => ExitCode::SUCCESS,
                },
                Ok(_) => {
                    eprintln!("{src}: not a tape header (a JSON object)");
                    ExitCode::from(2)
                }
                Err(e) => {
                    eprintln!("{src}: {e}");
                    ExitCode::from(2)
                }
            }
        }
        "combat-dump" => {
            let [tape, out] = a.positional.as_slice() else {
                return usage();
            };
            match combat_dump_cmd(tape, out) {
                Ok(n) => {
                    println!("{n} states: {out}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("{e}");
                    ExitCode::from(1)
                }
            }
        }
        "seek" => match seek_cmd(&a) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(1)
            }
        },
        _ => usage(),
    }
}

/// `;`-separated paths.
fn paths(s: Option<&String>) -> Vec<PathBuf> {
    s.map(|s| {
        s.split(';')
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .map(PathBuf::from)
            .collect()
    })
    .unwrap_or_default()
}

/// `cairn-sim run-all`: `tape_run_all.py`.
fn run_all_cmd(a: &Args, inv: &str, tapes: &str, keep_going: usize) -> Result<(), String> {
    use cairn_sim::run_all;
    let hist = a.opts.get("--history-dir").map(PathBuf::from);
    let results = if let Some(spgn) = a.opts.get("--spgn") {
        let (Some(exe), Some(hist)) = (a.opts.get("--tape-convert"), hist.as_deref()) else {
            return Err("--spgn needs --tape-convert EXE and --history-dir DIR".into());
        };
        run_all::run_spgn(&run_all::SpgnRun {
            dirs: paths(Some(spgn)),
            tape_convert: Path::new(exe),
            inventory: Path::new(inv),
            jsonl_dir: Path::new(tapes),
            history_dir: hist,
            game_history: paths(a.opts.get("--game-history")),
            game_builds: a.opts.get("--game-builds").map(Path::new),
            keep_going,
        })?
    } else {
        let text = std::fs::read_to_string(inv).map_err(|e| format!("{inv}: {e}"))?;
        let heads: Vec<Value> = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect();
        run_all::run_all(heads, &PathBuf::from(tapes), hist.as_deref(), keep_going)
    };
    if let Some(md) = a.opts.get("--md") {
        let triage: Vec<run_all::Triage> = match a.opts.get("--triage") {
            Some(t) => serde_json::from_value(read_json(t)?).map_err(|e| format!("{t}: {e}"))?,
            None => Vec::new(),
        };
        write(Path::new(md), &run_all::results_md(&results, &triage))?;
    }
    let out = cairn_sim::pretty_ascii(&Value::Array(results));
    match a.opts.get("--out") {
        Some(p) => write(Path::new(p), &out)?,
        None => println!("{out}"),
    }
    Ok(())
}

/// `cairn-sim check`: `sim_check.py`. Writes one JSON file per recording and `summary.json` to `--out`, and prints
/// one line per recording.
fn check_cmd(a: &Args) -> Result<(), String> {
    use cairn_sim::check;
    let [target] = a.positional.as_slice() else {
        return Err("check needs one PATH[;PATH...] (files or folders of recordings)".into());
    };
    let (Some(exe), Some(out)) = (a.opts.get("--tape-convert"), a.opts.get("--out")) else {
        return Err("check needs --tape-convert EXE and --out DIR".into());
    };
    let out = PathBuf::from(out);
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let me = std::env::current_exe().map_err(|e| format!("cairn-sim: {e}"))?;
    let scratch = std::env::temp_dir().join(format!("cairn-sim-check-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).map_err(|e| format!("{}: {e}", scratch.display()))?;
    let own = a.opts.get("--own-history").map(PathBuf::from);
    let o = check::Options {
        tape_convert: Path::new(exe),
        cairn_sim: &me,
        history_dirs: check::history_dirs(
            target,
            a.opts.get("--history").map_or("", String::as_str),
            own.as_deref(),
        ),
        scratch: &scratch,
        game_builds: a.opts.get("--game-builds").map(Path::new),
    };
    let mut summary = Vec::new();
    let mut failed = None;
    check::check(target, &o, |f, res| {
        let stem = f
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if let Err(e) = write(
            &out.join(format!("{stem}.json")),
            &cairn_sim::pretty_ascii(res),
        ) {
            failed.get_or_insert(e);
        }
        let (row, line) = check::summary_line(f, res);
        summary.push(row);
        println!("{line}");
    });
    std::fs::remove_dir_all(&scratch).ok();
    if let Some(e) = failed {
        return Err(e);
    }
    let version = a.opts.get("--version").map_or("", String::as_str);
    write(
        &out.join("summary.json"),
        &cairn_sim::pretty_ascii(&serde_json::json!({"version": version, "results": summary})),
    )
}

fn read_json(path: &str) -> Result<Value, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| format!("{path}: {e}"))
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// `os.path.relpath(target, start).replace("\\", "/")`.
fn relpath(target: &Path, start: &Path) -> String {
    let abs = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let (t, s) = (abs(target), abs(start));
    let tc: Vec<_> = t.components().collect();
    let sc: Vec<_> = s.components().collect();
    let common = tc.iter().zip(&sc).take_while(|(a, b)| a == b).count();
    if common == 0 {
        return t.display().to_string().replace('\\', "/");
    }
    let mut parts: Vec<String> = vec!["..".into(); sc.len() - common];
    parts.extend(
        tc[common..]
            .iter()
            .map(|c| c.as_os_str().to_string_lossy().into_owned()),
    );
    parts.join("/")
}

/// `cairn-sim seek`: seek.py's command line.
fn seek_cmd(a: &Args) -> Result<(), String> {
    use cairn_sim::seek;
    let [tape_path] = a.positional.as_slice() else {
        return Err("seek needs one TAPE.jsonl".into());
    };
    let tape = cairn_sim::tape::load(Path::new(tape_path))?;
    if let Some(why) = seek::why_not(&tape) {
        return Err(format!("the engine can't model this tape: {why}"));
    }
    let history = a.opts.get("--history").map(|h| read_json(h)).transpose()?;
    let unlocks = a
        .opts
        .get("--unlocks-from")
        .map(|h| read_json(h))
        .transpose()?;
    let points = seek::handoff_points(&tape.rows);
    let tape_file = a.opts.get("--tape-file").map(PathBuf::from);
    let out = if let Some(dir) = a.opts.get("--all") {
        let dir = PathBuf::from(dir);
        let tape_file = tape_file.unwrap_or_else(|| PathBuf::from(tape_path));
        let (seed, build) = (tape.seed.clone(), tape.build.clone());
        let (saves, res, seconds) = seek::seek_all(tape, history)?;
        let source = format!(
            "Spire Mentor {} via cairn-sim seek --all",
            seek::engine_commit()
        );
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let rel = relpath(&tape_file, &dir);
        let mut written = Vec::new();
        for c in saves {
            let Some(p) = points.iter().find(|p| p["floor"] == c.floor) else {
                continue;
            };
            let name = format!(
                "{}_floor{}.cairnstart.json",
                cairn_sim::py::py_str(&seed),
                c.floor
            );
            let mut save = c.save;
            let mut note = c.note;
            if unlocks.is_some() {
                cairn_sim::save::apply_unlocks(&mut save, unlocks.as_ref(), &mut note);
            }
            let gaps = cairn_sim::py::items(&note["gaps"]).to_vec();
            let start = seek::start_file(
                &rel,
                &p["resume_record"],
                &source,
                &gaps,
                &c.divergences,
                &save,
            );
            write(&dir.join(&name), &pretty(&start))?;
            written.push(
                serde_json::json!({"floor": c.floor, "record": p["resume_record"], "file": name,
                "gaps": gaps.len(), "divergences_before": c.divergences.len()}),
            );
        }
        serde_json::json!({"seed": seed, "build": build, "simulated_seconds": (seconds * 1000.0).round() / 1000.0,
                           "divergences": res.divergences, "start_files": written})
    } else if a.flags.contains("--list") {
        serde_json::json!({"seed": tape.seed, "build": tape.build, "handoffs": points})
    } else {
        let target = match (a.opts.get("--floor"), a.opts.get("--record")) {
            (Some(f), None) => seek::Target::Floor(f.parse().map_err(|_| format!("--floor {f}"))?),
            (None, Some(r)) => {
                seek::Target::Record(r.parse().map_err(|_| format!("--record {r}"))?)
            }
            _ => return Err("pass one of --floor N, --record S, --list, --all OUT_DIR".into()),
        };
        let handoff = seek::pick(&points, target)?;
        let header = tape.clone();
        let mut out = seek::seek(tape, &handoff, history)?;
        let mut report = out.report(&header);
        if let (Some(save), Some(note)) = (out.save.as_mut(), out.note.as_mut()) {
            if let Some(p) = a.opts.get("--save") {
                cairn_sim::save::apply_unlocks(save, unlocks.as_ref(), note);
                report["export_gaps"] = note["gaps"].clone();
                write(Path::new(p), &pretty(save))?;
                report["save"] = Value::from(p.as_str());
            }
            if let Some(sp) = a.opts.get("--start") {
                let Some(tf) = &tape_file else {
                    return Err("--start needs --tape-file TAPE.spgn (Playback replays the tape, not its conversion)".into());
                };
                let sp = PathBuf::from(sp);
                let dir = sp
                    .parent()
                    .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
                let source = format!("Spire Mentor {} via cairn-sim seek", seek::engine_commit());
                let start = seek::start_file(
                    &relpath(tf, &dir),
                    &handoff["resume_record"],
                    &source,
                    cairn_sim::py::items(&note["gaps"]),
                    &out.res.divergences,
                    save,
                );
                write(&sp, &pretty(&start))?;
                report["start_file"] = Value::from(sp.display().to_string());
            }
        }
        report
    };
    let text = pretty(&out);
    match a.opts.get("--json") {
        Some(p) => {
            write(Path::new(p), &text)?;
            let status = out
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("listed");
            println!("{status}: {p}");
        }
        None => println!("{text}"),
    }
    Ok(())
}

/// `combat-dump TAPE OUT`: the engine's combat state before every in-combat decision, one JSON line each.
fn combat_dump_cmd(tape: &str, out: &str) -> Result<usize, String> {
    let t = cairn_sim::tape::load(Path::new(tape))?;
    let mut d = cairn_sim::driver::TapeDriver::new(t, false, 1_000_000, None)?;
    let dump = cairn_sim::combat_dump::attach(&mut d);
    let started = std::time::Instant::now();
    d.run();
    let secs = started.elapsed().as_secs_f64();
    let rows = std::mem::take(&mut dump.borrow_mut().rows);
    let mut text = String::new();
    for r in &rows {
        text.push_str(&r.to_string());
        text.push('\n');
    }
    std::fs::write(out, text).map_err(|e| format!("{out}: {e}"))?;
    eprintln!(
        "status {}, {} divergences, {secs:.2} s",
        d.res.status,
        d.res.divergences.len()
    );
    Ok(rows.len())
}
