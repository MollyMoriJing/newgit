//! Commits whose whole history the outgoing scan has passed, so the next
//! scan stops at them (#325).
//!
//! Every push, sync and merge refuses work that adds a file a tracker
//! outside Git owns, or a path this machine has held encrypted
//! ([`crate::compose::scan_outgoing`]). With nothing to start from (a
//! project with no adopted history) that is a walk of the whole history,
//! every time, though no commit in it has changed: a commit id names its
//! content and its parents for good.
//!
//! So a scan that passes records its heads here: commits whose every
//! ancestor has been judged, against the same rules. The next scan with the
//! same rules excludes them (`--not`), and judges only what is new. That
//! is sound by induction: everything a later scan reaches is either listed
//! and judged by it, or behind a recorded head, whose history a scan with
//! these rules judged whole. Nothing is skipped that was not passed.
//!
//! "The same rules" is the key: the definitions (which tracker owns what,
//! and which are outside Git), the paths held encrypted, where a tracker's
//! files sit in the view, the commits the scan was told to leave out (an
//! adopted history is exempt by design), the repo's shallow commits (a
//! deepened repo can reach history no scan has seen), and the version of
//! the verdict itself ([`crate::compose::SCAN_RULES`], raised whenever what
//! a walk refuses changes). Any of them changing is a different key, so the
//! next scan is a whole one.
//!
//! A repo whose history grafts rewrite (`info/grafts`, `GIT_GRAFT_FILE`) is
//! never recorded: what a walk reaches there is what the grafts say today.
//!
//! Only walks named plainly are recorded: full commit ids and `refs/…`
//! names, and `--not` before what is left out. Rev syntax can leave history
//! out without `--not` (`X^!`, `A..B`), and a walk that left history out
//! must never be taken for one that judged it.
//!
//! The record is a cache, and only ever narrows a walk. Lost, corrupt, or
//! naming a commit that has since been pruned, it is ignored and the scan
//! is a whole one.

use camino::{Utf8Path, Utf8PathBuf};
use sha2::{Digest, Sha256};

use crate::tracker::TrackerDefinition;
use crate::tracker_repo::HeldSealed;

/// Under the repo's Git directory, beside Git's own state.
const FILE: &str = "newgit-scanned";

/// Heads kept per key: a few branches' worth. Older ones are dropped
/// first; each only shortens a walk.
const KEEP_PER_KEY: usize = 32;

/// Lines kept in all, across keys.
const KEEP: usize = 256;

/// The rules a scan of `rev_list` in `repo` judges by, as a key; `None`
/// when the scan cannot be recorded: the history is grafted, a rev is anything but a full commit id
/// or a plain `refs/…` name (rev syntax can leave history out), what it
/// excludes is not fixed commits (`--all`, a ref name), or it reads objects
/// from somewhere else (`env`).
pub fn key(
    repo: &Utf8Path,
    rev_list: &[&str],
    env: &[(String, String)],
    all: &[TrackerDefinition],
    held: &HeldSealed,
    mount: Option<&Utf8Path>,
) -> Option<String> {
    if !env.is_empty() || grafted(repo) {
        return None;
    }
    let mut excluding = false;
    let mut excluded: Vec<&str> = Vec::new();
    for token in rev_list {
        if *token == "--not" {
            if excluding {
                return None;
            }
            excluding = true;
            continue;
        }
        if excluding {
            if !is_commit_id(token) {
                return None;
            }
            excluded.push(token);
        } else if !is_commit_id(token) && !is_plain_ref(token) {
            return None;
        }
    }
    excluded.sort_unstable();
    let shallow = crate::snapshots::shallow_commits(&["-C", repo.as_str()]).ok()?;
    let mut hasher = Sha256::new();
    hasher.update(
        format!(
            "outgoing scan, -m, rules {}\n{mount:?}\n{all:?}\n{held:?}\n{shallow:?}\n{excluded:?}\n",
            crate::compose::SCAN_RULES
        )
        .as_bytes(),
    );
    Some(
        hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

/// The heads recorded under `key` in `repo`, newest last.
pub fn heads(repo: &Utf8Path, key: &str) -> Vec<String> {
    let Some(file) = file(repo) else {
        return Vec::new();
    };
    let mut heads: Vec<String> = read(&file)
        .into_iter()
        .filter(|(recorded, _)| recorded == key)
        .map(|(_, head)| head)
        .collect();
    let drop = heads.len().saturating_sub(KEEP_PER_KEY);
    heads.drain(..drop);
    heads
}

/// Record `heads` as passed under `key`. A failure to write is no failure:
/// the next scan is a whole one.
pub fn record(repo: &Utf8Path, key: &str, heads: &[String]) {
    if heads.is_empty() {
        return;
    }
    let Some(file) = file(repo) else {
        return;
    };
    let mut lines = read(&file);
    for head in heads.iter().filter(|head| is_commit_id(head)) {
        if !lines.iter().any(|(k, h)| k == key && h == head) {
            lines.push((key.to_owned(), head.clone()));
        }
    }
    // Per key, then in all, the oldest go first.
    let mut kept: Vec<(String, String)> = Vec::with_capacity(lines.len());
    for (index, (k, h)) in lines.iter().enumerate() {
        let later = lines[index + 1..]
            .iter()
            .filter(|(other, _)| other == k)
            .count();
        if later < KEEP_PER_KEY {
            kept.push((k.clone(), h.clone()));
        }
    }
    let drop = kept.len().saturating_sub(KEEP);
    kept.drain(..drop);
    let text: String = kept.iter().map(|(k, h)| format!("{k} {h}\n")).collect();
    // Written whole and renamed into place, so a reader never sees half.
    let temp = file.with_extension(format!("tmp-{}", std::process::id()));
    if std::fs::write(&temp, text).is_ok() && std::fs::rename(&temp, &file).is_err() {
        let _ = std::fs::remove_file(&temp);
    }
}

/// Forget everything recorded in `repo`: a recorded head is gone.
pub fn forget(repo: &Utf8Path) {
    if let Some(file) = file(repo) {
        let _ = std::fs::remove_file(file);
    }
}

/// Whether `repo`'s history is rewritten by grafts (`info/grafts`, or a file
/// `GIT_GRAFT_FILE` names): what a walk reaches then is what the grafts say
/// today, and a head it passed may have history behind it no walk saw once
/// they change. Such a walk is judged, never recorded.
fn grafted(repo: &Utf8Path) -> bool {
    if std::env::var_os("GIT_GRAFT_FILE").is_some() {
        return true;
    }
    match crate::local_refs::git_dir_of(repo) {
        Some(git_dir) => git_dir.join("info/grafts").exists(),
        // Not a repo newgit can read as one: never recorded.
        None => true,
    }
}

fn file(repo: &Utf8Path) -> Option<Utf8PathBuf> {
    crate::local_refs::git_dir_of(repo).map(|git_dir| git_dir.join(FILE))
}

fn read(file: &Utf8Path) -> Vec<(String, String)> {
    std::fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.split_once(' '))
        .filter(|(key, head)| key.len() == 64 && is_commit_id(head))
        .map(|(key, head)| (key.to_owned(), head.to_owned()))
        .collect()
}

/// A ref by its full name and nothing more: no rev syntax (`^`, `~`, `..`,
/// `@{`, `:`), no pattern, nothing Git would read as other than the ref.
fn is_plain_ref(text: &str) -> bool {
    text.starts_with("refs/")
        && !text.ends_with('/')
        && !text.ends_with('.')
        && !text.ends_with(".lock")
        && !text.contains("..")
        && !text.contains("@{")
        && !text.contains("//")
        && !text.bytes().any(|byte| {
            byte.is_ascii_control()
                || matches!(byte, b' ' | b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\')
        })
}

fn is_commit_id(text: &str) -> bool {
    matches!(text.len(), 40 | 64) && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}
