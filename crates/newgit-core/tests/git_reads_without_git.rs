//! A read `newgit_core::git::reads` answers starts no Git: a name asked of
//! the repository's long-lived `cat-file`, a merge base of two ids, a
//! listing or a config value asked again with nothing written since. A
//! write in between is asked of Git again.
//!
//! On its own in this file: a write anywhere in the process makes every
//! kept answer old, so another test writing beside it would change what it
//! counts. `tests/git_reads.rs` has what each answer is.
//!
//! New tests live in their own file per AGENTS.md's "Working in parallel".

use std::process::Output;

use camino::{Utf8Path, Utf8PathBuf};
use newgit_core::git::reads;

const IDENTITY: [(&str, &str); 4] = [
    ("GIT_AUTHOR_NAME", "test"),
    ("GIT_AUTHOR_EMAIL", "test@example.com"),
    ("GIT_COMMITTER_NAME", "test"),
    ("GIT_COMMITTER_EMAIL", "test@example.com"),
];

fn newgit_git(dir: &Utf8Path, args: &[&str]) -> Output {
    reads::answer_reads();
    newgit_core::git::command()
        .arg("-C")
        .arg(dir.as_str())
        .args(args)
        .output()
        .expect("git runs")
}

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

fn commit(dir: &Utf8Path, name: &str) -> String {
    std::fs::write(dir.join(name), format!("{name}\n")).expect("write");
    write(dir, &["add", "-A"]);
    write(dir, &["commit", "-q", "-m", name]);
    write(dir, &["rev-parse", "HEAD"])
}

#[test]
fn reads_repeated_start_no_git() {
    let temp = tempfile::tempdir().expect("tempdir");
    let dir = Utf8PathBuf::from_path_buf(temp.path().canonicalize().expect("canonical"))
        .expect("utf-8")
        .join("repo");
    std::fs::create_dir_all(&dir).expect("mkdir");
    write(&dir, &["init", "-q", "-b", "main"]);
    let first = commit(&dir, "a");
    let second = commit(&dir, "b");
    write(&dir, &["update-ref", "refs/x/one", &first]);
    let reads: [&[&str]; 8] = [
        &["rev-parse", "--verify", "refs/heads/main^{commit}"],
        &["rev-parse", "--verify", "-q", "refs/x/none^{commit}"],
        &["rev-parse", "--verify", "refs/x/none"],
        &["cat-file", "-e", &first],
        &["cat-file", "-t", &second],
        &["merge-base", &first, &second],
        &["for-each-ref", "--format=%(objectname)", "refs/x/"],
        &["config", "--get", "core.bare"],
    ];
    // Once to start the repository's `cat-file` and keep each answer.
    for args in reads {
        newgit_git(&dir, args);
    }
    let before = newgit_core::git::started_here();
    for args in reads {
        newgit_git(&dir, args);
    }
    // Both ways round, from the merge base already asked.
    newgit_git(&dir, &["merge-base", "--is-ancestor", &first, &second]);
    newgit_git(&dir, &["merge-base", "--is-ancestor", &second, &first]);
    assert_eq!(
        newgit_core::git::started_here(),
        before,
        "a read started Git"
    );

    // A write is one Git; the listing after it is asked of Git again.
    write(&dir, &["update-ref", "refs/x/one", &second]);
    let after_write = newgit_core::git::started_here();
    assert_eq!(after_write, before + 1);
    newgit_git(&dir, &["for-each-ref", "--format=%(objectname)", "refs/x/"]);
    assert_eq!(newgit_core::git::started_here(), after_write + 1);
    // What only names an object, or where things are kept, is not.
    newgit_git(&dir, &["rev-parse", "--verify", "refs/x/one^{commit}"]);
    newgit_git(&dir, &["merge-base", &first, &second]);
    assert_eq!(newgit_core::git::started_here(), after_write + 1);
}
