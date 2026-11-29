//! `compose::pin_at`: where a root commit pins a tracker, through each
//! tracker it is mounted inside. The dropped-tracker rule of
//! `touched_trackers` (#325, #497) reads a nested tracker's pin with it: a
//! lookup of `t3code__repos` among root's own pins would find nothing, and a
//! nested tracker dropped where it started would read as work.

use std::io::Write as _;
use std::process::{Command, Stdio};

use camino::{Utf8Path, Utf8PathBuf};
use newgit_core::compose;
use newgit_core::objects::Objects;

fn git(dir: &Utf8Path, args: &[&str], stdin: Option<&str>) -> String {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(dir.as_str())
        .args(args)
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("git runs");
    let mut input = child.stdin.take().expect("stdin");
    if let Some(stdin) = stdin {
        input.write_all(stdin.as_bytes()).expect("write");
    }
    drop(input);
    let output = child.wait_with_output().expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

struct TempDir(Utf8PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tempdir() -> (TempDir, Utf8PathBuf) {
    let dir = std::env::temp_dir().join(format!("newgit-pin-at-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    let path = Utf8PathBuf::from_path_buf(dir.canonicalize().expect("canonical")).expect("utf8");
    (TempDir(path.clone()), path)
}

/// A commit whose tree holds `file` and, under `.newgit/pins/`, a gitlink
/// for each `(name, commit)` in `pins`.
fn commit_pinning(repo: &Utf8Path, file: &str, pins: &[(&str, &str)]) -> String {
    let blob = git(repo, &["hash-object", "-w", "--stdin"], Some(file));
    let mut entries: Vec<String> = pins
        .iter()
        .map(|(name, commit)| format!("160000 commit {commit}\t{name}\n"))
        .collect();
    let pins_tree = git(repo, &["mktree"], Some(&entries.concat()));
    let newgit = git(
        repo,
        &["mktree"],
        Some(&format!("040000 tree {pins_tree}\tpins\n")),
    );
    entries = vec![
        format!("100644 blob {blob}\tfile.txt\n"),
        format!("040000 tree {newgit}\t.newgit\n"),
    ];
    let tree = git(repo, &["mktree"], Some(&entries.concat()));
    git(repo, &["commit-tree", &tree, "-m", file], None)
}

#[test]
fn a_nested_trackers_pin_is_found_inside_its_parents() {
    let (_guard, repo) = tempdir();
    git(&repo, &["init", "-q", "-b", "main"], None);
    let vendor = commit_pinning(&repo, "vendor", &[]);
    let app = commit_pinning(&repo, "app", &[("vendor", &vendor)]);
    let other = commit_pinning(&repo, "other", &[]);
    let root = commit_pinning(&repo, "root", &[("app", &app), ("other", &other)]);

    let mut objects = Objects::open(&repo).expect("objects");
    let pin = |objects: &mut Objects, id: &str| compose::pin_at(objects, &root, id);
    assert_eq!(pin(&mut objects, "app").as_deref(), Some(app.as_str()));
    assert_eq!(
        pin(&mut objects, "app__vendor").as_deref(),
        Some(vendor.as_str())
    );
    // Not among root's own pins, and not inside a tracker that pins nothing.
    assert_eq!(pin(&mut objects, "vendor"), None);
    assert_eq!(pin(&mut objects, "other__vendor"), None);
    assert_eq!(pin(&mut objects, "missing"), None);
}
