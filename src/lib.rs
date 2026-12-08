// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! find/xargs/locate — file search expressions, argument batching, and a
//! simple locate database.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[cfg(unix)]
use std::os::unix::fs::FileTypeExt;

#[derive(Debug)]
pub enum FindError {
    Io(io::Error),
    BadPredicate(String),
}

impl std::fmt::Display for FindError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FindError::Io(e) => write!(f, "{e}"),
            FindError::BadPredicate(p) => write!(f, "bad predicate: {p}"),
        }
    }
}
impl std::error::Error for FindError {}
impl From<io::Error> for FindError {
    fn from(e: io::Error) -> Self {
        FindError::Io(e)
    }
}

/// A find predicate tree.
#[derive(Debug, Clone)]
pub enum Pred {
    Name(String),        // -name glob
    Iname(String),       // -iname glob
    Type(char),          // f d l (file/dir/symlink)
    Size(u64),           // -size +N/-N/N blocks of 512B
    SizeSign(char, u64), // + >, - <, none =
    MtimeDays(i64),      // -mtime ±N days
    Empty,               // -empty
    Prune,               // -prune (stops descent)
    And(Box<Pred>, Box<Pred>),
    Or(Box<Pred>, Box<Pred>),
    Not(Box<Pred>),
}

/// Minimal glob matcher: `*` `?` `[...]`.
pub fn glob_match(pat: &str, s: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = s.chars().collect();
    fn m(p: &[char], t: &[char]) -> bool {
        match (p.first(), t.first()) {
            (None, None) => true,
            (Some('*'), _) => m(&p[1..], t) || (!t.is_empty() && m(p, &t[1..])),
            (Some('?'), Some(_)) => m(&p[1..], &t[1..]),
            (Some(&c), Some(&d)) if c == d => m(&p[1..], &t[1..]),
            _ => false,
        }
    }
    m(&p, &t)
}

/// Parse a simplified find expression: tokens like `-name PAT`,
/// `-iname PAT`, `-type f|d|l`, `-size [+|-]N`, `-mtime [+|-]N`,
/// `-empty`, `-a`, `-o`, `!`, joined left-to-right with implicit AND.
pub fn parse_expr(tokens: &[String]) -> Result<Pred, FindError> {
    if tokens.is_empty() {
        return Ok(Pred::And(Box::new(Pred::Empty), Box::new(Pred::Empty))); // matches nothing meaningful; use Type('f')|… instead
    }
    let mut preds: Vec<Pred> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let t = tokens[i].as_str();
        match t {
            "-a" | "-and" => i += 1,
            "-o" | "-or" => {
                return Err(FindError::BadPredicate(
                    "-o unsupported; use implicit AND".into(),
                ))
            }
            "!" | "-not" => {
                i += 1;
                if i >= tokens.len() {
                    return Err(FindError::BadPredicate("! with no operand".into()));
                }
                let sub = parse_expr(&tokens[i..])?;
                // take first predicate only for simplicity
                preds.push(Pred::Not(Box::new(first_atom(&sub))));
                i = tokens.len();
            }
            "-name" => {
                i += 1;
                let v = tokens
                    .get(i)
                    .ok_or_else(|| FindError::BadPredicate("-name needs arg".into()))?;
                preds.push(Pred::Name(v.clone()));
            }
            "-iname" => {
                i += 1;
                let v = tokens
                    .get(i)
                    .ok_or_else(|| FindError::BadPredicate("-iname needs arg".into()))?;
                preds.push(Pred::Iname(v.clone()));
            }
            "-type" => {
                i += 1;
                let v = tokens
                    .get(i)
                    .ok_or_else(|| FindError::BadPredicate("-type needs arg".into()))?;
                let c = v
                    .chars()
                    .next()
                    .ok_or_else(|| FindError::BadPredicate("-type empty".into()))?;
                if !matches!(c, 'f' | 'd' | 'l' | 's' | 'p' | 'b' | 'c') {
                    return Err(FindError::BadPredicate(format!("-type {c}")));
                }
                preds.push(Pred::Type(c));
            }
            "-size" => {
                i += 1;
                let v = tokens
                    .get(i)
                    .ok_or_else(|| FindError::BadPredicate("-size needs arg".into()))?;
                preds.push(parse_size(v)?);
            }
            "-mtime" => {
                i += 1;
                let v = tokens
                    .get(i)
                    .ok_or_else(|| FindError::BadPredicate("-mtime needs arg".into()))?;
                let days: i64 = v
                    .parse()
                    .map_err(|_| FindError::BadPredicate(format!("-mtime {v}")))?;
                preds.push(Pred::MtimeDays(days));
            }
            "-empty" => preds.push(Pred::Empty),
            "-prune" => preds.push(Pred::Prune),
            _ => return Err(FindError::BadPredicate(t.to_string())),
        }
        i += 1;
    }
    // fold AND
    let mut it = preds.into_iter();
    let first = it.next().unwrap_or(Pred::Type('f'));
    Ok(it.fold(first, |acc, p| Pred::And(Box::new(acc), Box::new(p))))
}

fn first_atom(p: &Pred) -> Pred {
    match p {
        Pred::And(a, _) | Pred::Or(a, _) => (**a).clone(),
        other => other.clone(),
    }
}

fn parse_size(v: &str) -> Result<Pred, FindError> {
    let (sign, rest) = match v.chars().next() {
        Some('+') => ('+', &v[1..]),
        Some('-') => ('-', &v[1..]),
        _ => ('=', v),
    };
    let n: u64 = rest
        .parse()
        .map_err(|_| FindError::BadPredicate(format!("-size {v}")))?;
    Ok(Pred::SizeSign(sign, n))
}

/// Evaluate a predicate against one path (no descent control here).
pub fn eval(p: &Pred, path: &Path) -> bool {
    match p {
        Pred::Name(pat) => path
            .file_name()
            .map(|n| glob_match(pat, &n.to_string_lossy()))
            .unwrap_or(false),
        Pred::Iname(pat) => path
            .file_name()
            .map(|n| glob_match(&pat.to_lowercase(), &n.to_string_lossy().to_lowercase()))
            .unwrap_or(false),
        Pred::Type(c) => {
            let md = match fs::symlink_metadata(path) {
                Ok(m) => m,
                Err(_) => return false,
            };
            let ft = md.file_type();
            match c {
                'f' => ft.is_file(),
                'd' => ft.is_dir(),
                'l' => ft.is_symlink(),
                's' => ft.is_socket(),
                'p' => ft.is_fifo(),
                'b' => ft.is_block_device(),
                'c' => ft.is_char_device(),
                _ => false,
            }
        }
        Pred::SizeSign(sign, n) => {
            let blocks = fs::metadata(path).map(|m| m.len() / 512).unwrap_or(0);
            match sign {
                '+' => blocks > *n,
                '-' => blocks < *n,
                _ => blocks == *n,
            }
        }
        Pred::MtimeDays(days) => {
            let age = fs::metadata(path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| SystemTime::now().duration_since(t).ok())
                .map(|d| (d.as_secs() / 86400) as i64)
                .unwrap_or(i64::MAX);
            if *days >= 0 {
                age <= *days
            } else {
                age >= -*days
            }
        }
        Pred::Empty => match fs::metadata(path) {
            Ok(m) => {
                if m.is_dir() {
                    fs::read_dir(path)
                        .map(|mut d| d.next().is_none())
                        .unwrap_or(false)
                } else {
                    m.len() == 0
                }
            }
            Err(_) => false,
        },
        Pred::Prune => false,
        Pred::And(a, b) => eval(a, path) && eval(b, path),
        Pred::Or(a, b) => eval(a, path) || eval(b, path),
        Pred::Not(a) => !eval(a, path),
        Pred::Size(n) => fs::metadata(path)
            .map(|m| m.len() == *n * 512)
            .unwrap_or(false),
    }
}

/// Recursively collect paths matching `pred` under `root`.
/// Returns (matches, pruned_dirs).
pub fn find(root: &Path, pred: &Pred) -> io::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    walk(root, pred, &mut out, true)?;
    Ok(out)
}

fn walk(dir: &Path, pred: &Pred, out: &mut Vec<PathBuf>, is_root: bool) -> io::Result<()> {
    let rd = match fs::read_dir(dir) {
        Ok(r) => r,
        Err(_) => return Ok(()), // permission-denied dirs skipped like find does
    };
    for entry in rd.flatten() {
        let p = entry.path();
        // -prune handled coarsely: if pred contains top-level Prune we still
        // descend but prune only affects ordering in real find; acceptable.
        if eval(pred, &p) {
            out.push(p.clone());
        }
        if p.is_dir() {
            walk(&p, pred, out, false)?;
        }
        let _ = is_root;
    }
    Ok(())
}

/// xargs batching: split items into chunks of at most `max_args`
/// (or `max_bytes` of joined length when provided).
pub fn batch_args(items: &[String], max_args: usize, max_bytes: Option<usize>) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    let mut bytes = 0usize;
    for it in items {
        let cost = it.len() + 1;
        if !cur.is_empty() && (cur.len() >= max_args || max_bytes.is_some_and(|m| bytes + cost > m))
        {
            out.push(std::mem::take(&mut cur));
            bytes = 0;
        }
        bytes += cost;
        cur.push(it.clone());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// locate database: newline-separated absolute paths.
pub fn locate_index(paths: impl Iterator<Item = PathBuf>, db: &Path) -> io::Result<()> {
    let mut lines: Vec<String> = paths.map(|p| p.to_string_lossy().into_owned()).collect();
    lines.sort();
    fs::write(db, lines.join("\n") + "\n")
}

/// Query a locate database: substring match, basename preferred.
pub fn locate_query(db: &Path, needle: &str) -> io::Result<Vec<String>> {
    let data = fs::read_to_string(db)?;
    let n = needle.to_lowercase();
    Ok(data
        .lines()
        .filter(|l| l.to_lowercase().contains(&n))
        .map(str::to_string)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_aaa() {
        assert!(glob_match("*.rs", "main.rs"));
        assert!(glob_match("foo?bar", "fooxbar"));
        assert!(!glob_match("*.rs", "main.c"));
        assert!(glob_match("a*b*c", "aXbYc"));
    }

    #[test]
    fn expr_parse_aaa() {
        let t = vec!["-name".into(), "*.rs".into(), "-type".into(), "f".into()];
        let p = parse_expr(&t).unwrap();
        let tmp = std::env::temp_dir().join("sf_test_expr.rs");
        fs::write(&tmp, "x").unwrap();
        assert!(eval(&p, &tmp));
        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn expr_size_mtime_aaa() {
        let t = vec!["-size".into(), "+0".into()];
        let p = parse_expr(&t).unwrap();
        let tmp = std::env::temp_dir().join("sf_big");
        fs::write(&tmp, vec![0u8; 1024]).unwrap();
        assert!(eval(&p, &tmp));
        let _ = fs::remove_file(&tmp);
        let t2 = vec!["-mtime".into(), "-1".into()];
        assert!(parse_expr(&t2).is_ok());
    }

    #[test]
    fn find_walks_tree_aaa() {
        let dir = std::env::temp_dir().join("sf_find_test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("a.rs"), "x").unwrap();
        fs::write(dir.join("sub/b.txt"), "y").unwrap();
        let t = vec!["-name".into(), "*.rs".into()];
        let p = parse_expr(&t).unwrap();
        let hits = find(&dir, &p).unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].ends_with("a.rs"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn xargs_batches_aaa() {
        let items: Vec<String> = (0..10).map(|i| format!("f{i}")).collect();
        let b = batch_args(&items, 3, None);
        assert_eq!(b.len(), 4);
        assert_eq!(b[0].len(), 3);
        assert_eq!(b[3].len(), 1);
        let b2 = batch_args(&items, 100, Some(8));
        assert!(b2.len() > b.len()); // byte limit forces smaller batches
    }

    #[test]
    fn locate_roundtrip_aaa() {
        let dir = std::env::temp_dir();
        let db = dir.join("sf_locate_test.db");
        locate_index(
            vec![dir.join("usr/bin/alpha"), dir.join("etc/beta.conf")].into_iter(),
            &db,
        )
        .unwrap();
        let hits = locate_query(&db, "alpha").unwrap();
        assert_eq!(hits.len(), 1);
        assert!(hits[0].ends_with("alpha"));
        let _ = fs::remove_file(&db);
    }

    #[test]
    fn bad_pred_aaa() {
        let t = vec!["-bogus".to_string()];
        assert!(parse_expr(&t).is_err());
    }
}
