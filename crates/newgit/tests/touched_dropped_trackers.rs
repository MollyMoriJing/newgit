//! Which trackers an instance's work touched, when it dropped some
//! (`touched_trackers`, #325 with #497's rule): a dropped tracker is
//! untouched while its branch is no further than the pin the instance was
//! spawned on, even when that pin is ahead of this machine's `main` (#495);
//! past it is work done before the drop, and it still reaches the tracker's
//! mirror.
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
fn a_dropped_tracker_ahead_of_this_machines_main_is_not_work() {
    let (_guard, temp) = tempdir();
    let fixture = setup(&temp);
    let (code, app) = two_targets(&fixture);

    // `app` moves on `main` (as a mirror pull moves it on the remote), and
    // this machine's own `main` of it is left behind: the pin a new spawn
    // starts from is ahead of it.
    commit(&fixture.store, "app/main.ts", "app v2\n");
    fixture.ok(&fixture.store, &["merge", "main"]);
    let trackers = fixture.store.join(".newgit/local/trackers.git");
    let behind = git(
        &fixture.store,
        &["rev-parse", "refs/newgit/trackers/app/main~1"],
    );
    git(
        &fixture.store,
        &["update-ref", "refs/newgit/trackers/app/main", &behind],
    );
    git(
        &trackers,
        &["update-ref", "refs/trackers/app/main", &behind],
    );

    fixture.ok(&fixture.store, &["spawn", "feature-a", "--drop", "app"]);
    let workspace = workspace_of(&fixture, "feature-a");
    commit(&workspace, "change.txt", "agent work\n");
    let stderr = push(&workspace, "feature-a");

    assert!(
        branches(&code).contains("refs/heads/feature-a"),
        "root's work goes to root's target: {stderr}"
    );
    assert_eq!(branches(&app), "", "app's mirror got nothing: {stderr}");
    assert!(!stderr.contains("`app`"), "{stderr}");
    assert!(
        !has_ref(&workspace, "refs/remotes/app/feature-a"),
        "nothing of app's mirror is fetched into the workspace"
    );
}

#[test]
fn work_on_a_tracker_dropped_after_it_still_reaches_its_mirror() {
    let (_guard, temp) = tempdir();
    let fixture = setup(&temp);
    let (code, app) = two_targets(&fixture);
    fixture.ok(&fixture.store, &["spawn", "feature-b"]);
    let workspace = workspace_of(&fixture, "feature-b");

    // Work in `app`, checkpointed, and then `app` dropped.
    commit(&workspace, "app/main.ts", "app v2, from the instance\n");
    fixture.ok(&workspace, &["checkpoint"]);
    fixture.ok(&workspace, &["tracker", "drop", "app"]);
    commit(&workspace, "change.txt", "agent work\n");
    let stderr = push(&workspace, "feature-b");

    assert!(
        branches(&app).contains("refs/heads/feature-b"),
        "app's work did not reach app's mirror: {stderr}"
    );
    assert!(
        branches(&code).contains("refs/heads/feature-b"),
        "root's work goes to root's target: {stderr}"
    );
}
