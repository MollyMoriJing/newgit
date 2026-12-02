//! An object another process deletes reads as gone through
//! `newgit_core::git::reads`, even one a long-lived `cat-file` read from a
//! pack it still holds open, or one read before while loose.
//!
//! On its own in this file: another test's `gc` would restart that
//! `cat-file` too, and pass it whether watching the packs does or not.
//!
//! New tests live in their own file per AGENTS.md's "Working in parallel".

#![allow(dead_code, unused_imports)]

use std::io::Write as _;
use std::process::{Command, Output, Stdio};

use camino::{Utf8Path, Utf8PathBuf};
use newgit_core::git::reads;
use newgit_core::objects::Objects;

const IDENTITY: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "test"),
    ("GIT_AUTHOR_EMAIL", "test@example.com"),
    ("GIT_COMMITTER_NAME", "test"),
    ("GIT_COMMITTER_EMAIL", "test@example.com"),
];

/// Git as newgit runs it, reads answered.
fn newgit_git(dir: &Utf8Path, args: &[&str]) -> Output {
    reads::answer_reads();
    newgit_core::git::command()
        .arg("-C")
        .arg(dir.as_str())
        .args(args)
        .output()
        .expect("git runs")
}

/// A write as newgit makes one.
fn write(dir: &Utf8Path, args: &[&str]) -> String {
    let output = newgit_core::git::command()
        .arg("-C")
        .arg(dir.as_str())
        .args(args)
        .envs(IDENTITY)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// What a Git of its own says.
fn fresh_git(dir: &Utf8Path, args: &[&str]) -> Output {
    Command::new("git")
        .env("LC_ALL", "C")
        .env_remove("LANGUAGE")
        .arg("-C")
        .arg(dir.as_str())
        .args(args)
        .output()
        .expect("git runs")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

/// A repository to read, with reads answered: on for the whole process,
/// and said here so no test depends on another having said it first.
fn repo() -> (tempfile::TempDir, Utf8PathBuf) {
    reads::answer_reads();
    let temp = tempfile::tempdir().expect("tempdir");
    let dir = Utf8PathBuf::from_path_buf(temp.path().canonicalize().expect("canonical"))
        .expect("utf-8")
        .join("repo");
    std::fs::create_dir_all(&dir).expect("mkdir");
    write(&dir, &["init", "-q", "-b", "main"]);
    (temp, dir)
}

fn commit(dir: &Utf8Path, name: &str) -> String {
    std::fs::write(dir.join(name), format!("{name}\n")).expect("write");
    write(dir, &["add", "-A"]);
    write(dir, &["commit", "-q", "-m", name]);
    write(dir, &["rev-parse", "HEAD"])
}

/// The same status, stdout and stderr as Git's own.
fn same_as_git(dir: &Utf8Path, args: &[&str]) {
    let ours = newgit_git(dir, args);
    let theirs = fresh_git(dir, args);
    assert_eq!(
        (ours.status.code(), &ours.stdout, &ours.stderr),
        (theirs.status.code(), &theirs.stdout, &theirs.stderr),
        "git {args:?}: ours {:?} / {:?}, Git's {:?} / {:?}",
        String::from_utf8_lossy(&ours.stdout),
        String::from_utf8_lossy(&ours.stderr),
        String::from_utf8_lossy(&theirs.stdout),
        String::from_utf8_lossy(&theirs.stderr),
    );
}

/// A commit on a branch, and the blob it adds, packed or loose.
fn doomed(dir: &Utf8Path, packed: bool) -> (String, String) {
    commit(dir, "a");
    write(dir, &["checkout", "-q", "-b", "doomed"]);
    let doomed = commit(dir, "secret");
    let blob = write(dir, &["rev-parse", "HEAD:secret"]);
    write(dir, &["checkout", "-q", "main"]);
    if packed {
        write(dir, &["repack", "-adq"]);
    }
    (doomed, blob)
}

/// Every way the layer reads `commit` and `blob` says they are gone, as a
/// Git of its own does.
fn gone(dir: &Utf8Path, commit: &str, blob: &str) {
    assert_eq!(
        fresh_git(dir, &["cat-file", "-e", blob]).status.code(),
        Some(1)
    );
    let mut objects = Objects::open(dir).expect("opens");
    assert_eq!(objects.raw(blob).expect("read"), None, "Objects::raw");
    assert!(!objects.has_commit(commit).expect("read"), "has_commit");
    let peeled = format!("{commit}^{{commit}}");
    for args in [
        vec!["cat-file", "blob", blob],
        vec!["cat-file", "-e", blob],
        vec!["cat-file", "-e", commit],
        vec!["rev-parse", "--verify", "-q", peeled.as_str()],
    ] {
        same_as_git(dir, &args);
    }
}

#[test]
fn a_pack_another_process_deletes_is_read_as_gone() {
    let (_temp, dir) = repo();
    let (commit, blob) = doomed(&dir, true);
    // Read through the layer: the `cat-file` opens the pack.
    assert!(
        newgit_git(&dir, &["cat-file", "-e", &commit])
            .status
            .success()
    );
    let mut objects = Objects::open(&dir).expect("opens");
    assert!(objects.raw(&blob).expect("read").is_some());
    drop(objects);
    // Another process, unseen here; no lock taken after it.
    for args in [
        vec!["branch", "-D", "doomed"],
        vec!["reflog", "expire", "--expire=now", "--all"],
        vec!["gc", "--quiet", "--prune=now"],
    ] {
        assert!(fresh_git(&dir, &args).status.success(), "{args:?}");
    }
    gone(&dir, &commit, &blob);
}

#[test]
fn a_loose_object_another_process_deletes_is_read_as_gone() {
    let (_temp, dir) = repo();
    let (commit, blob) = doomed(&dir, false);
    let mut objects = Objects::open(&dir).expect("opens");
    assert!(objects.raw(&blob).expect("read").is_some());
    assert!(objects.has_commit(&commit).expect("read"));
    drop(objects);
    // Loose objects only: the packs stay as they were.
    for args in [
        vec!["branch", "-D", "doomed"],
        vec!["reflog", "expire", "--expire=now", "--all"],
        vec!["prune", "--expire=now"],
    ] {
        assert!(fresh_git(&dir, &args).status.success(), "{args:?}");
    }
    gone(&dir, &commit, &blob);
}
