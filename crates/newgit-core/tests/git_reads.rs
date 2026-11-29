//! What `newgit_core::git::reads` answers in place of a Git process is what
//! that Git would have said, and a write newgit makes during a command is
//! seen by every read after it.
//!
//! Writes here go through `newgit_core::git::command()`, as newgit's own
//! do; the Git each answer is checked against is started directly, which
//! nothing in `reads` sees.
//!
//! New tests live in their own file per AGENTS.md's "Working in parallel".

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
fn answers_are_what_git_says() {
    let (_temp, dir) = repo();
    let first = commit(&dir, "a");
    let second = commit(&dir, "b");
    write(&dir, &["checkout", "-q", "-b", "side", &first]);
    let side = commit(&dir, "c");
    write(&dir, &["tag", "-a", "-m", "t", "v1", &second]);
    let tree = stdout(&fresh_git(
        &dir,
        &["rev-parse", &format!("{second}^{{tree}}")],
    ));
    let absent = "0123456789012345678901234567890123456789";
    for args in [
        vec!["rev-parse", "--verify", "refs/heads/main^{commit}"],
        vec!["rev-parse", "--verify", "-q", "refs/heads/main"],
        vec!["rev-parse", "--verify", "--quiet", "refs/heads/nothing"],
        vec!["rev-parse", "--verify", "-q", "refs/heads/nothing^{commit}"],
        vec!["rev-parse", "--verify", "refs/heads/nothing"],
        vec!["rev-parse", "--verify", "refs/heads/nothing^{commit}"],
        vec!["rev-parse", "--verify", "-q", absent],
        vec!["rev-parse", "--verify", absent],
        vec![
            "rev-parse",
            "--verify",
            "-q",
            &format!("{absent}^{{commit}}"),
        ],
        vec!["rev-parse", "--verify", &format!("{tree}^{{commit}}")],
        vec![
            "rev-parse",
            "--verify",
            &format!("{second}^{{commit}}^{{commit}}"),
        ],
        vec!["rev-parse", "--verify", "-q", "v1"],
        vec!["rev-parse", "--verify", "-q", "v1^{commit}"],
        vec!["rev-parse", &format!("{second}^{{tree}}")],
        vec!["rev-parse", "HEAD"],
        vec!["rev-parse", "nothing"],
        vec!["rev-parse", "--symbolic-full-name", "HEAD"],
        vec![
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "objects",
        ],
        vec!["rev-parse", "--show-object-format", "--git-path", "objects"],
        vec!["cat-file", "-e", &second],
        vec!["cat-file", "-e", absent],
        vec!["cat-file", "-e", "nothing"],
        vec!["cat-file", "-t", "v1"],
        vec!["cat-file", "-s", &tree],
        vec!["cat-file", "commit", &second],
        vec!["cat-file", "commit", "v1"],
        vec!["merge-base", &second, &side],
        vec!["merge-base", "--is-ancestor", &first, &second],
        vec!["merge-base", "--is-ancestor", &second, &first],
        vec!["merge-base", "--is-ancestor", absent, &first],
        vec![
            "for-each-ref",
            "--format=%(objectname) %(refname)",
            "refs/heads/",
        ],
        vec!["config", "--get", "core.bare"],
        vec!["config", "--get", "nothing.here"],
        vec!["config", "--bool", "--get", "core.bare"],
    ] {
        // Twice: the second may be one kept from the first.
        same_as_git(&dir, &args);
        same_as_git(&dir, &args);
    }
}

#[test]
fn ancestry_read_from_a_merge_base_is_gits() {
    let (_temp, dir) = repo();
    let first = commit(&dir, "a");
    let second = commit(&dir, "b");
    write(&dir, &["checkout", "-q", "-b", "side", &first]);
    let side = commit(&dir, "c");
    for (a, b) in [
        (&first, &second),
        (&second, &first),
        (&second, &side),
        (&first, &first),
    ] {
        same_as_git(&dir, &["merge-base", a, b]);
        same_as_git(&dir, &["merge-base", "--is-ancestor", a, b]);
        same_as_git(&dir, &["merge-base", "--is-ancestor", b, a]);
    }
}

#[test]
fn a_ref_newgit_moves_is_read_where_it_moved() {
    let (_temp, dir) = repo();
    let first = commit(&dir, "a");
    let second = commit(&dir, "b");
    write(&dir, &["update-ref", "refs/x/one", &first]);
    let listing = [
        "for-each-ref",
        "--format=%(objectname) %(refname)",
        "refs/x/",
    ];
    let resolve = ["rev-parse", "--verify", "-q", "refs/x/one^{commit}"];
    for _ in 0..2 {
        assert_eq!(
            stdout(&newgit_git(&dir, &listing)),
            format!("{first} refs/x/one")
        );
        assert_eq!(stdout(&newgit_git(&dir, &resolve)), first);
    }
    write(&dir, &["update-ref", "refs/x/one", &second]);
    assert_eq!(
        stdout(&newgit_git(&dir, &listing)),
        format!("{second} refs/x/one")
    );
    assert_eq!(stdout(&newgit_git(&dir, &resolve)), second);

    // Moved in a transaction on stdin, as `local_refs::update_refs` does.
    let mut update = newgit_core::git::command();
    update
        .arg("-C")
        .arg(dir.as_str())
        .args(["update-ref", "--stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = update.spawn().expect("update-ref starts");
    let mut stdin = child.stdin.take().expect("piped");
    // Read while the write is under way: what this sees must not be kept.
    assert_eq!(
        stdout(&newgit_git(&dir, &listing)),
        format!("{second} refs/x/one")
    );
    writeln!(stdin, "update refs/x/one {first}").expect("written");
    writeln!(stdin, "create refs/x/two {second}").expect("written");
    drop(stdin);
    assert!(child.wait().expect("waited").success());
    assert_eq!(
        stdout(&newgit_git(&dir, &listing)),
        format!("{first} refs/x/one\n{second} refs/x/two")
    );
    assert_eq!(stdout(&newgit_git(&dir, &resolve)), first);

    write(&dir, &["update-ref", "-d", "refs/x/one"]);
    assert!(!newgit_git(&dir, &resolve).status.success());
    assert_eq!(
        stdout(&newgit_git(&dir, &listing)),
        format!("{second} refs/x/two")
    );
}

#[test]
fn config_newgit_writes_is_read_as_written() {
    let (_temp, dir) = repo();
    commit(&dir, "a");
    let get = ["config", "--get", "newgit.test"];
    let listing = ["config", "-z", "--get-regexp", "^newgit\\."];
    for _ in 0..2 {
        assert_eq!(newgit_git(&dir, &get).status.code(), Some(1));
        assert_eq!(stdout(&newgit_git(&dir, &listing)), "");
    }
    write(&dir, &["config", "newgit.test", "one"]);
    assert_eq!(stdout(&newgit_git(&dir, &get)), "one");
    write(&dir, &["config", "--replace-all", "newgit.test", "two"]);
    assert_eq!(stdout(&newgit_git(&dir, &get)), "two");
    assert_eq!(
        stdout(&newgit_git(&dir, &listing)),
        "newgit.test\ntwo\0".trim()
    );
    write(&dir, &["config", "--unset", "newgit.test"]);
    assert_eq!(newgit_git(&dir, &get).status.code(), Some(1));
}

#[test]
fn objects_newgit_writes_itself_are_found() {
    let (_temp, dir) = repo();
    commit(&dir, "a");
    let mut objects = Objects::open(&dir).expect("opens");
    let id = newgit_core::objects::hash("blob", b"made here\n");
    let exists = ["cat-file", "-e", id.as_str()];
    let peeled = format!("{id}^{{blob}}");
    let resolve = ["rev-parse", "--verify", "-q", peeled.as_str()];
    assert_eq!(newgit_git(&dir, &exists).status.code(), Some(1));
    assert!(!newgit_git(&dir, &resolve).status.success());
    assert_eq!(objects.make_blob(b"made here\n"), id);
    objects.flush().expect("written");
    assert!(newgit_git(&dir, &exists).status.success());
    assert_eq!(stdout(&newgit_git(&dir, &resolve)), id);
    assert_eq!(
        Objects::open(&dir).expect("opens").blob(&id).expect("read"),
        b"made here\n"
    );
}

#[test]
fn a_repository_made_again_at_its_path_is_read_anew() {
    let (_temp, dir) = repo();
    let before = commit(&dir, "a");
    assert_eq!(
        stdout(&newgit_git(&dir, &["rev-parse", "--verify", "HEAD"])),
        before
    );
    assert!(
        Objects::open(&dir)
            .expect("opens")
            .try_commit(&before)
            .expect("read")
            .is_some()
    );
    // Removed and made again without a Git newgit sees remove it.
    std::fs::remove_dir_all(&dir).expect("removed");
    std::fs::create_dir_all(&dir).expect("mkdir");
    write(&dir, &["init", "-q", "-b", "main"]);
    let after = commit(&dir, "b");
    assert_ne!(before, after);
    assert_eq!(
        stdout(&newgit_git(&dir, &["rev-parse", "--verify", "HEAD"])),
        after
    );
    assert_eq!(
        newgit_git(&dir, &["cat-file", "-e", &before]).status.code(),
        Some(1)
    );
    assert!(
        Objects::open(&dir)
            .expect("opens")
            .try_commit(&before)
            .expect("read")
            .is_none(),
        "a commit read from the repository removed is read from the new one"
    );
}

#[test]
fn an_object_pruned_is_not_read_as_there() {
    let (_temp, dir) = repo();
    commit(&dir, "a");
    let dangling = commit(&dir, "b");
    assert!(
        Objects::open(&dir)
            .expect("opens")
            .try_commit(&dangling)
            .expect("read")
            .is_some()
    );
    write(&dir, &["reset", "-q", "--hard", "HEAD^"]);
    write(&dir, &["reflog", "expire", "--expire=now", "--all"]);
    write(&dir, &["gc", "--quiet", "--prune=now"]);
    assert_eq!(
        fresh_git(&dir, &["cat-file", "-e", &dangling])
            .status
            .code(),
        Some(1)
    );
    assert!(
        Objects::open(&dir)
            .expect("opens")
            .try_commit(&dangling)
            .expect("read")
            .is_none(),
        "a commit gc removed is read as there"
    );
}

/// `merge-base` peels a tag's id to its commit; the merge base it names is
/// then not the tag, so it cannot answer `--is-ancestor` of the tag.
#[test]
fn ancestry_of_a_tag_id_is_gits() {
    let (_temp, dir) = repo();
    let first = commit(&dir, "a");
    let second = commit(&dir, "b");
    write(&dir, &["tag", "-a", "-m", "t", "v1", &first]);
    let tag = write(&dir, &["rev-parse", "v1"]);
    assert_ne!(tag, first);
    for (a, b) in [(&tag, &second), (&second, &tag), (&tag, &tag)] {
        same_as_git(&dir, &["merge-base", a, b]);
        same_as_git(&dir, &["merge-base", "--is-ancestor", a, b]);
        same_as_git(&dir, &["merge-base", "--is-ancestor", b, a]);
    }
}

/// `objects/info/alternates` written without a Git, as `ensure_outbox`
/// writes it: a `cat-file` started before read the old list, so it goes.
#[test]
fn alternates_newgit_writes_itself_are_followed() {
    let (_temp, source) = repo();
    let id = commit(&source, "a");
    let borrower = source.parent().expect("parent").join("borrower.git");
    write(&source, &["init", "-q", "--bare", borrower.as_str()]);
    assert_eq!(
        newgit_git(&borrower, &["cat-file", "-e", &id])
            .status
            .code(),
        Some(1)
    );
    std::fs::write(
        borrower.join("objects/info/alternates"),
        format!("{}\n", source.join(".git/objects")),
    )
    .expect("written");
    reads::wrote_outside_git(borrower.as_str());
    same_as_git(&borrower, &["cat-file", "-e", &id]);
    assert!(
        newgit_git(&borrower, &["cat-file", "-e", &id])
            .status
            .success()
    );
}
