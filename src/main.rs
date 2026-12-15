// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! sigmaos-find / sigmaos-xargs / sigmaos-locate — file search,
//! argument batching, and name database queries.

use std::env;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use sigmaos_find::{batch_args, find, locate_index, locate_query, parse_expr};

const USAGE: &str = "usage:\n\
         \x20 sigmaos-find <path>... [predicate...]   find files\n\
         \x20   predicates: -name P -iname P -type f|d|l -size [+|-]N\n\
         \x20               -mtime [+|-]N -empty -not P -a\n\
         \x20 sigmaos-xargs [options] <cmd> [args...]   batch stdin into argv\n\
         \x20   options: -n N (max args, default 128) -0 (NUL input) -I{{}} replace\n\
         \x20 sigmaos-locate <needle>                   query locate db\n\
         \x20 sigmaos-updatedb <path>...                rebuild locate db\n\
         \x20 locate db: $SIGMAOS_LOCATE_DB or ~/.local/state/sigmaos/locate.db";

fn usage() -> ! {
    eprintln!("{USAGE}");
    std::process::exit(2);
}

fn help() -> ! {
    println!("{USAGE}");
    std::process::exit(0);
}

fn locate_db_path() -> PathBuf {
    if let Ok(p) = env::var("SIGMAOS_LOCATE_DB") {
        return PathBuf::from(p);
    }
    let base = env::var("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            env::var("HOME")
                .map(|h| PathBuf::from(h).join(".local/state"))
                .unwrap_or_else(|_| PathBuf::from("/tmp"))
        });
    base.join("sigmaos/locate.db")
}

fn run_find(args: &[String]) -> ExitCode {
    // split paths from predicates: leading non-dash args are paths
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut pred_start = 0;
    for (i, a) in args.iter().enumerate() {
        if a.starts_with('-') {
            pred_start = i;
            break;
        }
        paths.push(PathBuf::from(a));
    }
    if paths.is_empty() {
        paths.push(PathBuf::from("."));
    }
    let tokens: Vec<String> = args[pred_start.min(args.len())..].to_vec();
    let pred = match parse_expr(&tokens) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("sigmaos-find: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut count = 0u64;
    for root in &paths {
        match find(root, &pred) {
            Ok(hits) => {
                for h in hits {
                    println!("{}", h.display());
                    count += 1;
                }
            }
            Err(e) => {
                eprintln!("sigmaos-find: {e}");
                return ExitCode::FAILURE;
            }
        }
    }
    if count == 0 {
        ExitCode::from(1) // find returns 1 on no matches in some modes; harmless
    } else {
        ExitCode::SUCCESS
    }
}

fn run_xargs(args: &[String]) -> ExitCode {
    // find command separator: first non-flag arg after options
    let mut max_args = 128usize;
    let mut nul = false;
    let mut replace: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-n" => {
                i += 1;
                max_args = args.get(i).and_then(|s| s.parse().ok()).unwrap_or(128);
            }
            "-0" | "--null" => nul = true,
            "-I" => {
                i += 1;
                replace = args.get(i).cloned();
            }
            a if a.starts_with("-I") && a.len() > 2 => replace = Some(a[2..].to_string()),
            a if a.starts_with("-n") && a.len() > 2 => {
                max_args = a[2..].parse().unwrap_or(128);
            }
            _ => break,
        }
        i += 1;
    }
    let cmd_args = &args[i..];
    if cmd_args.is_empty() {
        eprintln!("sigmaos-xargs: missing command");
        return ExitCode::FAILURE;
    }

    // read stdin
    let stdin = io::stdin();
    let mut items: Vec<String> = Vec::new();
    if nul {
        let mut buf = Vec::new();
        use std::io::Read;
        if stdin.lock().read_to_end(&mut buf).is_err() {
            return ExitCode::FAILURE;
        }
        items = buf
            .split(|&b| b == 0)
            .map(|s| String::from_utf8_lossy(s).into_owned())
            .filter(|s| !s.is_empty())
            .collect();
    } else {
        for line in stdin.lock().lines() {
            match line {
                Ok(l) => {
                    for tok in l.split_whitespace() {
                        items.push(tok.to_string());
                    }
                }
                Err(_) => break,
            }
        }
    }

    let batches = batch_args(&items, max_args, None);
    let mut status = ExitCode::SUCCESS;
    for batch in batches {
        let mut argv: Vec<String> = cmd_args.to_vec();
        if let Some(r) = &replace {
            argv = argv
                .iter()
                .map(|a| {
                    if a.contains(r.as_str()) {
                        batch.join(" ").replace(r.as_str(), &batch.join(" "))
                    } else {
                        a.clone()
                    }
                })
                .collect();
            // -I replaces each occurrence per-item in GNU; our batch join is a simplification
        } else {
            argv.extend(batch);
        }
        match Command::new(&argv[0]).args(&argv[1..]).status() {
            Ok(s) if s.success() => {}
            Ok(s) => {
                status = ExitCode::from(s.code().unwrap_or(1) as u8);
            }
            Err(e) => {
                eprintln!("sigmaos-xargs: {}: {e}", argv[0]);
                return ExitCode::FAILURE;
            }
        }
    }
    status
}

fn run_locate(args: &[String]) -> ExitCode {
    let Some(needle) = args.first() else {
        usage();
    };
    let db = locate_db_path();
    match locate_query(&db, needle) {
        Ok(hits) => {
            for h in hits {
                println!("{h}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("sigmaos-locate: cannot read {}: {e}", db.display());
            ExitCode::FAILURE
        }
    }
}

fn run_updatedb(args: &[String]) -> ExitCode {
    let roots: Vec<PathBuf> = if args.is_empty() {
        vec![
            PathBuf::from("/usr"),
            PathBuf::from("/etc"),
            PathBuf::from("/opt"),
        ]
    } else {
        args.iter().map(PathBuf::from).collect()
    };
    let db = locate_db_path();
    if let Some(parent) = db.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut paths = Vec::new();
    for root in &roots {
        // bounded walk: files only, depth-limited for speed
        collect_files(root, &mut paths, 0, 12);
    }
    let count = paths.len();
    match locate_index(paths.into_iter(), &db) {
        Ok(()) => {
            println!("indexed {count} paths -> {}", db.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("sigmaos-updatedb: {e}");
            ExitCode::FAILURE
        }
    }
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>, depth: usize, max_depth: usize) {
    if depth > max_depth {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let ft = match e.file_type() {
            Ok(t) => t,
            Err(_) => continue,
        };
        if ft.is_dir() {
            // skip noisy dirs
            let name = e.file_name();
            if name == "node_modules" || name == ".git" || name == "target" {
                continue;
            }
            collect_files(&p, out, depth + 1, max_depth);
        } else if ft.is_file() || ft.is_symlink() {
            out.push(p);
        }
    }
}

fn main() -> ExitCode {
    let argv: Vec<String> = env::args().collect();
    let exe = Path::new(&argv[0])
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    // argv[0] dispatch (find/xargs/locate/updatedb symlinks) or explicit
    // subcommand as first argument.
    let (prog, rest): (String, &[String]) = match exe.as_str() {
        "find" | "sigmaos-find" | "xargs" | "sigmaos-xargs" | "locate" | "sigmaos-locate"
        | "updatedb" | "sigmaos-updatedb" => (exe, &argv[1..]),
        _ => match argv.get(1) {
            Some(p) => (p.clone(), &argv[2..]),
            None => usage(),
        },
    };
    let _ = io::stdout().flush();
    match prog.as_str() {
        "find" | "sigmaos-find" => run_find(rest),
        "xargs" | "sigmaos-xargs" => run_xargs(rest),
        "locate" | "sigmaos-locate" => run_locate(rest),
        "updatedb" | "sigmaos-updatedb" => run_updatedb(rest),
        "-h" | "--help" | "help" => help(),
        other => {
            eprintln!("sigmaos-findutils: unknown subcommand {other}");
            usage();
        }
    }
}
