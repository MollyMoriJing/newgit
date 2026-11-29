//! Two ways a branch on a `branches = true` target must still move, found in
//! review of the fix for #495 (which stopped exporting branches of nothing):
//!
//! - Work committed in a tracker, which the instance then drops (`tracker
//!   drop` hides the files and keeps the history), is still work: it goes to
//!   the target that ships that tracker.
//! - A branch newgit put on a target before is brought up to date when the
//!   work there is reset away and force-pushed, so a pull request there
//!   cannot merge what was discarded.
//!
//! New tests live in their own file per AGENTS.md's "Working in parallel".

#![allow(dead_code)]

include!("support/fake_remote.rs");

fn bare(fixture: &Fixture, name: &str) -> Utf8PathBuf {
    let repo = fixture.temp.join(format!("{name}.git"));
    git(
        &fixture.temp,
        &["init", "-q", "--bare", "-b", "main", repo.as_str()],
    );
    repo
}

/// Tracker in Git `app` (`app/`), and two `branches = true` targets: `code`,
/// root's (which `access` inherits), and `app`, rooted at `app`. Merged, so
/// the remote has both.
fn two_targets(fixture: &Fixture) -> (Utf8PathBuf, Utf8PathBuf) {
    std::fs::create_dir_all(fixture.store.join("app")).expect("mkdir");
    std::fs::write(fixture.store.join("app/main.ts"), "app v1\n").expect("write");
    git(&fixture.store, &["add", "-A"]);
    git(&fixture.store, &["commit", "-q", "-m", "app"]);
    fixture.ok(
        &fixture.store,
        &["tracker", "create", "app", "--git", "--path", "app"],
    );
    let code = bare(fixture, "code");
    let app = bare(fixture, "app");
    set_export(
        &fixture.store,
        "root",
        Some(&export_to(&code, "code", "branches = true")),
    );
    set_export(&fixture.store, "access", Some("\"inherit\""));
    set_export(
        &fixture.store,
        "app",
        Some(&export_to(&app, "app", "branches = true")),
    );
    git(&fixture.store, &["add", "-A"]);
    git(&fixture.store, &["commit", "-q", "-m", "export targets"]);
    fixture.ok(&fixture.store, &["merge", "main"]);
    (code, app)
}

fn branches(repo: &Utf8Path) -> String {
    git(
        repo,
        &["for-each-ref", "--format=%(refname)", "refs/heads/"],
    )
}

fn has_ref(dir: &Utf8Path, name: &str) -> bool {
    git_output(dir, &["rev-parse", "-q", "--verify", name])
        .status
        .success()
}

fn push(workspace: &Utf8Path, branch: &str) -> String {
    let output = git_output(workspace, &["push", "origin", branch]);
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "push failed: {stderr}");
    stderr
}

fn commit(dir: &Utf8Path, path: &str, text: &str) {
    let file = dir.join(path);
    std::fs::create_dir_all(file.parent().expect("parent")).expect("mkdir");
    std::fs::write(&file, text).expect("write");
    git(dir, &["add", path]);
    git(dir, &["commit", "-q", "-m", &format!("change {path}")]);
}

#[test]
fn work_in_a_tracker_dropped_after_it_was_committed_reaches_its_target() {
    let (_guard, temp) = tempdir();
    let fixture = setup(&temp);
    let (code, app) = two_targets(&fixture);
    fixture.ok(&fixture.store, &["spawn", "feature-a"]);
    let workspace = workspace_of(&fixture, "feature-a");
    commit(&workspace, "app/main.ts", "app v2 from feature-a\n");
    fixture.ok(&workspace, &["checkpoint"]);
    fixture.ok(&fixture.store, &["tracker", "drop", "app", "feature-a"]);

    let stderr = push(&workspace, "feature-a");
    assert!(
        branches(&app).contains("refs/heads/feature-a"),
        "app's work never reached app's mirror: {stderr}"
    );
    assert!(
        git(&app, &["show", "feature-a:main.ts"]).contains("from feature-a"),
        "{stderr}"
    );
    // Only app's files changed: root's target has nothing to take.
    assert_eq!(branches(&code), "", "{stderr}");
}

#[test]
fn a_reset_and_force_push_brings_the_targets_branch_along() {
    let (_guard, temp) = tempdir();
    let fixture = setup(&temp);
    let (code, _app) = two_targets(&fixture);
    fixture.ok(&fixture.store, &["spawn", "feature-a"]);
    let workspace = workspace_of(&fixture, "feature-a");
    commit(&workspace, "change.txt", "work to throw away\n");
    push(&workspace, "feature-a");
    assert!(files_at(&code, "feature-a").contains("change.txt"));

    git(&workspace, &["reset", "-q", "--hard", "HEAD~1"]);
    let output = git_output(&workspace, &["push", "-f", "origin", "feature-a"]);
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "force-push failed: {stderr}");
    assert!(
        !files_at(&code, "feature-a").contains("change.txt"),
        "the discarded work is still on code's feature-a: {stderr}"
    );
    assert_eq!(
        git(&workspace, &["rev-parse", "refs/remotes/code/feature-a"]),
        git(&code, &["rev-parse", "feature-a"]),
        "the workspace's record follows the target"
    );
    // Nothing of the work ships there now: no pull request is suggested.
    assert!(!stderr.contains("gh pr create"), "{stderr}");
    assert!(stderr.contains("no place for a pull request"), "{stderr}");
}
