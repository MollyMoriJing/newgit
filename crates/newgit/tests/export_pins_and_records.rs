//! Where an instance's branch goes when the shortcuts cannot tell.
//!
//! - A dropped tracker is not work while its branch is something root's
//!   `main` pins, however the instance came by that pin: spawned on an
//!   existing branch, `--from` a commit, or `git pull`ed since. These run with
//!   `NEWGIT_TEST_NO_REMOTE_MAIN`, so the remote's `main` of the tracker
//!   (which would also say so) is not there to answer, as when it was never
//!   fetched, is stale, or sits across a shallow cut.
//! - A target newgit put the branch on before keeps getting it only while
//!   that branch holds something the target's `main` lacks: not once it is
//!   merged, and not for a branch of nothing left by the bug in #495.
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

/// `git push origin <branch>` (with `args` before it) in `workspace`, the
/// remote's `main` of every tracker hidden from what decides the routing.
fn push_without_remote_main(workspace: &Utf8Path, args: &[&str], branch: &str) -> String {
    let output = Command::new("git")
        .current_dir(workspace.as_str())
        .arg("push")
        .args(args)
        .args(["origin", branch])
        .env("NEWGIT_TEST_NO_REMOTE_MAIN", "1")
        .output()
        .expect("git runs");
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "push failed: {stderr}");
    stderr
}

/// `app` moves on `main` (as a mirror pull moves it), and this machine's own
/// `main` of `app` is left behind it, as is the remote's as last fetched.
fn lag_app(fixture: &Fixture) {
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
}

/// Root's work went to root's target, and app's mirror got nothing.
fn only_code_got_it(code: &Utf8Path, app: &Utf8Path, workspace: &Utf8Path, stderr: &str) {
    assert!(
        branches(code).contains("refs/heads/feature-a"),
        "root's work goes to root's target: {stderr}"
    );
    assert_eq!(
        branches(app),
        "",
        "app's mirror got a branch of nothing: {stderr}"
    );
    assert!(!stderr.contains("`app`"), "{stderr}");
    assert!(!has_ref(workspace, "refs/remotes/app/feature-a"));
}

#[test]
fn a_dropped_tracker_main_pins_is_not_work_without_the_remotes_main() {
    let (_guard, temp) = tempdir();
    let fixture = setup(&temp);
    let (code, app) = two_targets(&fixture);
    lag_app(&fixture);
    fixture.ok(&fixture.store, &["spawn", "feature-a", "--drop", "app"]);
    let workspace = workspace_of(&fixture, "feature-a");
    commit(&workspace, "change.txt", "agent work\n");
    let stderr = push_without_remote_main(&workspace, &[], "feature-a");
    only_code_got_it(&code, &app, &workspace, &stderr);
}

#[test]
fn spawned_on_an_existing_branch() {
    let (_guard, temp) = tempdir();
    let fixture = setup(&temp);
    let (code, app) = two_targets(&fixture);
    lag_app(&fixture);
    git(&fixture.store, &["branch", "feature-a"]);
    fixture.ok(&fixture.store, &["spawn", "feature-a", "--drop", "app"]);
    let workspace = workspace_of(&fixture, "feature-a");
    commit(&workspace, "change.txt", "agent work\n");
    let stderr = push_without_remote_main(&workspace, &[], "feature-a");
    only_code_got_it(&code, &app, &workspace, &stderr);
}

#[test]
fn spawned_from_a_commit() {
    let (_guard, temp) = tempdir();
    let fixture = setup(&temp);
    let (code, app) = two_targets(&fixture);
    lag_app(&fixture);
    let sha = git(&fixture.store, &["rev-parse", "HEAD"]);
    fixture.ok(
        &fixture.store,
        &["spawn", "feature-a", "--from", &sha, "--drop", "app"],
    );
    let workspace = workspace_of(&fixture, "feature-a");
    commit(&workspace, "change.txt", "agent work\n");
    let stderr = push_without_remote_main(&workspace, &[], "feature-a");
    only_code_got_it(&code, &app, &workspace, &stderr);
}

#[test]
fn main_pulled_into_the_workspace_after_spawning() {
    let (_guard, temp) = tempdir();
    let fixture = setup(&temp);
    let (code, app) = two_targets(&fixture);
    fixture.ok(&fixture.store, &["spawn", "feature-a", "--drop", "app"]);
    let workspace = workspace_of(&fixture, "feature-a");
    lag_app(&fixture);
    git(
        &workspace,
        &["pull", "-q", "--no-rebase", "--no-edit", "origin", "main"],
    );
    commit(&workspace, "change.txt", "agent work\n");
    let stderr = push_without_remote_main(&workspace, &[], "feature-a");
    only_code_got_it(&code, &app, &workspace, &stderr);
}

#[test]
fn work_then_dropped_is_still_work_without_the_remotes_main() {
    let (_guard, temp) = tempdir();
    let fixture = setup(&temp);
    let (code, app) = two_targets(&fixture);
    lag_app(&fixture);
    fixture.ok(&fixture.store, &["spawn", "feature-a"]);
    let workspace = workspace_of(&fixture, "feature-a");
    commit(&workspace, "app/main.ts", "app from feature-a\n");
    fixture.ok(&workspace, &["checkpoint"]);
    fixture.ok(&fixture.store, &["tracker", "drop", "app", "feature-a"]);
    let stderr = push_without_remote_main(&workspace, &[], "feature-a");
    assert!(
        git(&app, &["show", "feature-a:main.ts"]).contains("from feature-a"),
        "{stderr}"
    );
    assert_eq!(branches(&code), "", "{stderr}");
}

#[test]
fn a_merged_branch_is_not_exported_again_where_no_work_ships() {
    let (_guard, temp) = tempdir();
    let fixture = setup(&temp);
    let (_code, app) = two_targets(&fixture);
    fixture.ok(&fixture.store, &["spawn", "feature-a"]);
    let workspace = workspace_of(&fixture, "feature-a");
    commit(&workspace, "app/main.ts", "app from feature-a\n");
    push(&workspace, "feature-a");
    let before = git(&app, &["rev-parse", "feature-a"]);
    fixture.ok(&fixture.store, &["merge", "feature-a"]);
    // The merge reaches app's mirror (`newgit export`, or the remote's own
    // export of it): what newgit last exported there now has the branch.
    fixture.ok(&fixture.store, &["export", "--remote", "app"]);

    // Only root's files change now: app's branch is all `main` there.
    commit(&workspace, "change.txt", "root only\n");
    let stderr = push(&workspace, "feature-a");
    assert_eq!(git(&app, &["rev-parse", "feature-a"]), before, "{stderr}");
    assert!(!stderr.contains("`app`"), "{stderr}");
}

#[test]
fn a_branch_of_nothing_from_before_495_is_left_behind() {
    let (_guard, temp) = tempdir();
    let fixture = setup(&temp);
    let (_code, app) = two_targets(&fixture);
    fixture.ok(&fixture.store, &["export", "--remote", "app"]);
    fixture.ok(&fixture.store, &["spawn", "feature-a", "--drop", "app"]);
    let workspace = workspace_of(&fixture, "feature-a");
    // What the bug left an instance with: a branch on app's mirror that is
    // its `main`, and newgit's record of having put it there.
    let main = git(&app, &["rev-parse", "main"]);
    git(&app, &["update-ref", "refs/heads/feature-a", &main]);
    git(
        &fixture.store,
        &[
            "update-ref",
            "refs/newgit/exports/app/pushed-branches/feature-a",
            &main,
        ],
    );

    for (path, text) in [("change.txt", "agent work\n"), ("more.txt", "more\n")] {
        commit(&workspace, path, text);
        let stderr = push(&workspace, "feature-a");
        assert!(!stderr.contains("`app`"), "{stderr}");
        assert_eq!(git(&app, &["rev-parse", "feature-a"]), main, "{stderr}");
    }
    assert!(!has_ref(&workspace, "refs/remotes/app/feature-a"));
}
