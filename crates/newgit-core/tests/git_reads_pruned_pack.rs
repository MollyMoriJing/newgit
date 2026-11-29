//! An object newgit's own `gc` deletes reads as gone through
//! `newgit_core::git::reads`, even one a long-lived `cat-file` read from a
//! pack it still holds open.
//!
//! On its own in this file: another test's `gc` would restart that
//! `cat-file` too, and pass it whether this one's does or not.
//! `tests/git_reads.rs` has the rest.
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

/// A packed commit read through the layer, then deleted by newgit's own
/// `gc` (as `prune_unreferenced` deletes forgotten tracker content): every
/// read after says it is gone, as Git does. The `cat-file` that read the
/// pack keeps it open, so it is started again.
#[test]
fn a_packed_object_newgit_prunes_is_gone() {
    let (_temp, dir) = repo();
    commit(&dir, "a");
    write(&dir, &["checkout", "-q", "-b", "doomed"]);
    let doomed = commit(&dir, "secret");
    write(&dir, &["checkout", "-q", "main"]);
    write(&dir, &["repack", "-adq"]);
    let peeled = format!("{doomed}^{{commit}}");
    let mut objects = Objects::open(&dir).expect("opens");
    assert!(objects.has_commit(&doomed).expect("read"));
    assert!(
        newgit_git(&dir, &["cat-file", "-e", &doomed])
            .status
            .success()
    );
    drop(objects);

    write(&dir, &["branch", "-D", "doomed"]);
    write(&dir, &["reflog", "expire", "--expire=now", "--all"]);
    write(&dir, &["gc", "--quiet", "--prune=now"]);
    assert_eq!(
        fresh_git(&dir, &["cat-file", "-e", &doomed]).status.code(),
        Some(1)
    );

    let mut objects = Objects::open(&dir).expect("opens");
    assert!(!objects.has_commit(&doomed).expect("read"), "has_commit");
    assert!(!objects.contains(&doomed).expect("read"), "contains");
    for args in [
        vec!["cat-file", "-e", doomed.as_str()],
        vec!["rev-parse", "--verify", "-q", peeled.as_str()],
        vec!["rev-parse", "--verify", peeled.as_str()],
        vec!["cat-file", "commit", doomed.as_str()],
    ] {
        same_as_git(&dir, &args);
    }
}
