//! A hook can run any Git: `reference-transaction` runs on every ref
//! update, even an `update-ref -d` newgit makes. One that runs `gc
//! --prune=now` deletes objects a long-lived `cat-file` read from a pack it
//! holds open; through `newgit_core::git::reads` they read as gone after.
//!
//! On its own in this file, as `tests/git_reads_pruned_pack.rs` is.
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

#[test]
fn objects_a_hook_deletes_are_read_as_gone() {
    use std::os::unix::fs::PermissionsExt as _;
    let (_temp, dir) = repo();
    commit(&dir, "a");
    write(&dir, &["checkout", "-q", "-b", "doomed"]);
    commit(&dir, "secret");
    let blob = write(&dir, &["rev-parse", "HEAD:secret"]);
    write(&dir, &["checkout", "-q", "main"]);
    write(&dir, &["repack", "-adq"]);
    write(&dir, &["reflog", "expire", "--expire=now", "--all"]);
    assert!(
        newgit_git(&dir, &["cat-file", "-e", &blob])
            .status
            .success()
    );
    let mut objects = Objects::open(&dir).expect("opens");
    assert!(objects.raw(&blob).expect("read").is_some());
    drop(objects);

    let hook = dir.join(".git/hooks/reference-transaction");
    std::fs::write(
        &hook,
        "#!/bin/sh\n[ \"$1\" = committed ] || exit 0\nunset GIT_DIR GIT_INDEX_FILE\n\
         git reflog expire --expire=now --all\ngit gc --quiet --prune=now\n",
    )
    .expect("hook written");
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    // A write the layer sees as one, and nothing more.
    write(&dir, &["update-ref", "-d", "refs/heads/doomed"]);

    assert_eq!(
        fresh_git(&dir, &["cat-file", "-e", &blob]).status.code(),
        Some(1)
    );
    same_as_git(&dir, &["cat-file", "blob", &blob]);
    same_as_git(&dir, &["cat-file", "-e", &blob]);
    let mut objects = Objects::open(&dir).expect("opens");
    assert_eq!(objects.raw(&blob).expect("read"), None, "Objects::raw");
}
