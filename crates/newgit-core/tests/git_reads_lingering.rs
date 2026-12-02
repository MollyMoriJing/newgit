//! A process newgit starts and leaves running (a resource's server, through
//! `Supervisor::start`) may run any Git at any time, so from then on
//! `newgit_core::git::reads` answers nothing: every read is Git's own,
//! asked then.
//!
//! On its own in this file: it turns answering off for the whole process.
//!
//! New tests live in their own file per AGENTS.md's "Working in parallel".

use std::process::{Command, Output};

use camino::{Utf8Path, Utf8PathBuf};
use newgit_core::git::reads;

fn newgit_git(dir: &Utf8Path, args: &[&str]) -> Output {
    newgit_core::git::command()
        .arg("-C")
        .arg(dir.as_str())
        .args(args)
        .output()
        .expect("git runs")
}

fn git(dir: &Utf8Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir.as_str())
        .args(args)
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .output()
        .expect("git runs");
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

#[test]
fn after_a_lingering_process_every_read_is_gits() {
    let temp = tempfile::tempdir().expect("tempdir");
    let dir =
        Utf8PathBuf::from_path_buf(temp.path().canonicalize().expect("canonical")).expect("utf-8");
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["commit", "-q", "--allow-empty", "-m", "a"]);
    let first = git(&dir, &["rev-parse", "HEAD"]);
    git(&dir, &["commit", "-q", "--allow-empty", "-m", "b"]);
    let second = git(&dir, &["rev-parse", "HEAD"]);
    reads::answer_reads();
    let listing = ["for-each-ref", "--format=%(objectname)", "refs/heads/"];
    newgit_git(&dir, &listing);
    newgit_git(&dir, &listing);

    let supervisor = newgit_core::supervisor::Supervisor::new(dir.join("state"));
    supervisor
        .start("server", "sleep 30", &dir, &[], &dir.join("server.log"))
        .expect("started");
    assert!(!reads::answering());
    // What the process left running does, unseen here.
    git(&dir, &["update-ref", "refs/heads/main", &first]);
    let before = newgit_core::git::started_here();
    let listed = newgit_git(&dir, &listing);
    assert_eq!(String::from_utf8_lossy(&listed.stdout).trim(), first);
    let resolved = newgit_git(&dir, &["rev-parse", "--verify", "refs/heads/main^{commit}"]);
    assert_eq!(String::from_utf8_lossy(&resolved.stdout).trim(), first);
    assert_eq!(
        newgit_core::git::started_here(),
        before + 2,
        "each read asked Git"
    );
    supervisor.stop("server", "TERM").expect("stopped");
    let _ = second;
}
