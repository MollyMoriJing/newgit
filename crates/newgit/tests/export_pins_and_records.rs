//! Where an instance's branch goes when the shortcuts cannot tell.
//!
//! - A dropped tracker is not work while its branch is something root's
//!   `main` pins, however the instance came by that pin: spawned on an
//!   existing branch, `--from` a commit, or `git pull`ed since. These run with
//!   `NEWGIT_TEST_NO_REMOTE_MAIN`, so the remote's `main` of the tracker
//!   (which would also say so) is not there to answer, as when it was never
//!   fetched, is stale, or sits across a shallow cut.
//! - A target newgit put the branch on before keeps getting it only while
//!   what is there is not inside the view about to go there: not once it is
//!   merged, and not for a branch of nothing left by the bug in #495. On a
//!   project linked to a remote, this machine's record of the target's own
//!   `main` (`refs/newgit/exports/<target>/pushed`) is missing or stale, since
//!   merges and the remote's mirror export never write it, so none of this
//!   may depend on it.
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

/// Forget the compose note on what newgit last put on `target` for
/// `feature-a`, so composing the view, not the note, decides.
fn forget_note(fixture: &Fixture, target: &str) {
    let record = git(
        &fixture.store,
        &[
            "rev-parse",
            &format!("refs/newgit/exports/{target}/pushed-branches/feature-a"),
        ],
    );
    git(
        &fixture.store,
        &[
            "notes",
            "--ref",
            "refs/notes/newgit-composed",
            "remove",
            &record,
        ],
    );
}

/// `feature-a` works in `app` and pushes, and is merged; only root's files
/// change after that. With `export_first`, app's `main` was exported from
/// here before the work, so this machine's record of it is stale. With
/// `no_note`, the record's compose note is gone.
fn merged_then_root_only(export_first: bool, no_note: bool) {
    let (_guard, temp) = tempdir();
    let fixture = setup(&temp);
    let (_code, app) = two_targets(&fixture);
    if export_first {
        fixture.ok(&fixture.store, &["export", "--remote", "app"]);
    }
    fixture.ok(&fixture.store, &["spawn", "feature-a"]);
    let workspace = workspace_of(&fixture, "feature-a");
    commit(&workspace, "app/main.ts", "app from feature-a\n");
    push(&workspace, "feature-a");
    let before = git(&app, &["rev-parse", "feature-a"]);
    fixture.ok(&fixture.store, &["merge", "feature-a"]);
    assert_eq!(
        has_ref(&fixture.store, "refs/newgit/exports/app/pushed"),
        export_first,
        "a merge never writes this machine's record of app's `main`"
    );
    if no_note {
        forget_note(&fixture, "app");
    }

    // Only root's files change now: app's branch is all `main` there.
    commit(&workspace, "change.txt", "root only\n");
    let stderr = push(&workspace, "feature-a");
    assert_eq!(git(&app, &["rev-parse", "feature-a"]), before, "{stderr}");
    assert!(!stderr.contains("`app`"), "{stderr}");
}

#[test]
fn a_merged_branch_is_not_exported_again_where_no_work_ships() {
    merged_then_root_only(false, false);
}

#[test]
fn a_merged_branch_is_not_exported_again_with_a_stale_record_of_main() {
    merged_then_root_only(true, false);
}

#[test]
fn a_merged_branch_is_not_exported_again_when_composing_decides() {
    merged_then_root_only(false, true);
}

#[test]
fn a_reset_still_reaches_the_target_when_composing_decides() {
    let (_guard, temp) = tempdir();
    let fixture = setup(&temp);
    let (code, _app) = two_targets(&fixture);
    fixture.ok(&fixture.store, &["spawn", "feature-a"]);
    let workspace = workspace_of(&fixture, "feature-a");
    commit(&workspace, "change.txt", "work to throw away\n");
    push(&workspace, "feature-a");
    forget_note(&fixture, "code");

    git(&workspace, &["reset", "-q", "--hard", "HEAD~1"]);
    let output = git_output(&workspace, &["push", "-f", "origin", "feature-a"]);
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(output.status.success(), "force-push failed: {stderr}");
    assert!(
        !files_at(&code, "feature-a").contains("change.txt"),
        "the discarded work is still on code's feature-a: {stderr}"
    );
}

#[test]
fn a_branch_of_nothing_from_before_495_is_left_behind() {
    let (_guard, temp) = tempdir();
    let fixture = setup(&temp);
    let (_code, app) = two_targets(&fixture);
    // app's `main` on its mirror, as an export makes it; this machine's
    // record of having exported it goes, as on a project the remote's own
    // mirror export keeps.
    fixture.ok(&fixture.store, &["export", "--remote", "app"]);
    git(
        &fixture.store,
        &["update-ref", "-d", "refs/newgit/exports/app/pushed"],
    );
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

/// `app/vendor` is a tracker inside `app` (`app__vendor`), and both ship
/// to root's target, `code`. It moves on `main` while this machine's own
/// `main` of it is left behind; its pin is in `app`'s commit, not root's. An
/// instance that dropped both pushes no work: `code` gets nothing. Without a
/// newgit remote (the fake one reads definitions only from `access`, and a
/// nested one lives in its parent), so the rule decides alone.
#[test]
fn a_dropped_nested_tracker_main_pins_is_not_work() {
    let (_guard, temp) = tempdir();
    let fixture = setup_unlinked(&temp);
    std::fs::create_dir_all(fixture.store.join("app/vendor")).expect("mkdir");
    std::fs::write(fixture.store.join("app/main.ts"), "app v1\n").expect("write");
    std::fs::write(fixture.store.join("app/vendor/v.txt"), "v1\n").expect("write");
    git(&fixture.store, &["add", "-A"]);
    git(&fixture.store, &["commit", "-q", "-m", "app"]);
    fixture.ok(
        &fixture.store,
        &["tracker", "create", "app", "--git", "--path", "app"],
    );
    fixture.ok(
        &fixture.store,
        &[
            "tracker",
            "create",
            "vendor",
            "--git",
            "--path",
            "app/vendor",
        ],
    );
    let code = bare(&fixture, "code");
    set_export(
        &fixture.store,
        "root",
        Some(&export_to(&code, "code", "branches = true")),
    );
    set_export(&fixture.store, "access", Some("\"inherit\""));
    git(&fixture.store, &["add", "-A"]);
    git(&fixture.store, &["commit", "-q", "-m", "export target"]);
    fixture.ok(&fixture.store, &["merge", "main"]);
    commit(&fixture.store, "app/vendor/v.txt", "v2\n");
    fixture.ok(&fixture.store, &["merge", "main"]);
    let trackers = fixture.store.join(".newgit/local/trackers.git");
    let lagging = "refs/newgit/trackers/app__vendor/main";
    let behind = git(&fixture.store, &["rev-parse", &format!("{lagging}~1")]);
    git(&fixture.store, &["update-ref", lagging, &behind]);
    git(
        &trackers,
        &["update-ref", "refs/trackers/app__vendor/main", &behind],
    );

    fixture.ok(
        &fixture.store,
        &[
            "spawn",
            "feature-a",
            "--drop",
            "app",
            "--drop",
            "app__vendor",
        ],
    );
    let workspace = workspace_of(&fixture, "feature-a");
    // A commit nothing ships: no work for `code` either way.
    let stderr = push(&workspace, "feature-a");
    assert_eq!(
        branches(&code),
        "",
        "code got a branch of nothing: {stderr}"
    );
    assert!(!stderr.contains("pull request"), "{stderr}");
}

/// Spawned `--from` another instance's unmerged branch, whose work is in
/// `app`: that work is the other instance's, never this one's, and root's
/// `main` does not pin it. The pin in the base's root commit does.
#[test]
fn spawned_from_an_unmerged_branch_with_its_tracker_dropped() {
    let (_guard, temp) = tempdir();
    let fixture = setup(&temp);
    let (code, app) = two_targets(&fixture);
    fixture.ok(&fixture.store, &["spawn", "other"]);
    let other = workspace_of(&fixture, "other");
    commit(&other, "app/main.ts", "app from other\n");
    fixture.ok(&other, &["checkpoint"]);

    fixture.ok(
        &fixture.store,
        &["spawn", "feature-a", "--from", "other", "--drop", "app"],
    );
    let workspace = workspace_of(&fixture, "feature-a");
    commit(&workspace, "change.txt", "agent work\n");
    let stderr = push_without_remote_main(&workspace, &[], "feature-a");
    only_code_got_it(&code, &app, &workspace, &stderr);
}

/// [`setup`] without the newgit remote: the store pushes to an ordinary
/// bare `origin`, as a project not linked to a remote does.
fn setup_unlinked(temp: &Utf8Path) -> Fixture {
    let repos = temp.join("artifacts");
    std::fs::create_dir_all(&repos).expect("mkdir");
    let remote = FakeRemote::start(repos);
    let origin = temp.join("origin.git");
    git(
        temp,
        &["init", "-q", "--bare", "-b", "main", origin.as_str()],
    );
    let store = temp.join("store");
    std::fs::create_dir_all(&store).expect("mkdir");
    git(&store, &["init", "-q", "-b", "main"]);
    std::fs::write(store.join("README.md"), "hello\n").expect("write");
    git(&store, &["add", "."]);
    git(&store, &["commit", "-q", "-m", "initial"]);
    git(&store, &["remote", "add", "origin", origin.as_str()]);
    git(&store, &["push", "-q", "origin", "main"]);
    let fixture = Fixture {
        temp: temp.to_path_buf(),
        store,
        remote,
    };
    fixture.ok(&fixture.store, &["init"]);
    let config = fixture.store.join(".newgit/config.toml");
    let mut text = std::fs::read_to_string(&config).expect("config");
    text.push_str(&format!(
        "\n[workspace]\nroot = \"{}\"\n",
        temp.join("workspaces")
    ));
    std::fs::write(&config, text).expect("write config");
    git(&fixture.store, &["add", "-A"]);
    git(&fixture.store, &["commit", "-q", "-m", "newgit"]);
    fixture
}

/// No newgit remote, so no remote's `main` to fall back on: the rule for a
/// dropped tracker decides alone.
#[test]
fn without_a_newgit_remote_a_dropped_tracker_main_pins_is_not_work() {
    let (_guard, temp) = tempdir();
    let fixture = setup_unlinked(&temp);
    let (code, app) = two_targets(&fixture);
    lag_app(&fixture);
    fixture.ok(&fixture.store, &["spawn", "feature-a", "--drop", "app"]);
    let workspace = workspace_of(&fixture, "feature-a");
    commit(&workspace, "change.txt", "agent work\n");
    let stderr = push(&workspace, "feature-a");
    assert!(
        branches(&code).contains("refs/heads/feature-a"),
        "root's work goes to root's target: {stderr}"
    );
    assert_eq!(
        branches(&app),
        "",
        "app's mirror got a branch of nothing: {stderr}"
    );
    assert!(!stderr.contains("`app`"), "{stderr}");
}

/// A target ships `docs`, and `feature-a`'s work there goes to it. Then
/// `docs` is withdrawn from the target and the instance pulls that in, so
/// its work no longer routes there and only newgit's record keeps the target
/// in the push. The branch there was composed for another set of trackers:
/// every commit of it would change, so the push says to use `--force`,
/// whether the compose note or composing decides. It never skips it in
/// silence, which would leave the withdrawn work in a pull request there.
fn withdrawn_tracker(no_note: bool) {
    let (_guard, temp) = tempdir();
    let fixture = setup(&temp);
    std::fs::create_dir_all(fixture.store.join("docs")).expect("mkdir");
    std::fs::write(fixture.store.join("docs/guide.md"), "guide v1\n").expect("write");
    git(&fixture.store, &["add", "-A"]);
    git(&fixture.store, &["commit", "-q", "-m", "docs"]);
    fixture.ok(
        &fixture.store,
        &["tracker", "create", "docs", "--git", "--path", "docs"],
    );
    let code = bare(&fixture, "code");
    set_export(
        &fixture.store,
        "root",
        Some(&export_to(&code, "code", "branches = true")),
    );
    set_export(&fixture.store, "access", Some("\"inherit\""));
    git(&fixture.store, &["add", "-A"]);
    git(&fixture.store, &["commit", "-q", "-m", "export target"]);
    fixture.ok(&fixture.store, &["merge", "main"]);

    fixture.ok(&fixture.store, &["spawn", "feature-a"]);
    let workspace = workspace_of(&fixture, "feature-a");
    commit(&workspace, "docs/guide.md", "guide from feature-a\n");
    let stderr = push(&workspace, "feature-a");
    assert!(
        files_at(&code, "feature-a").contains("docs/guide.md"),
        "{stderr}"
    );
    let before = git(&code, &["rev-parse", "feature-a"]);

    // `docs` ships nowhere now; the instance takes that in.
    set_export(&fixture.store, "docs", None);
    git(&fixture.store, &["add", "-A"]);
    git(
        &fixture.store,
        &["commit", "-q", "-m", "docs ships nowhere"],
    );
    fixture.ok(&fixture.store, &["merge", "main"]);
    git(
        &workspace,
        &["pull", "-q", "--no-rebase", "--no-edit", "origin", "main"],
    );
    if no_note {
        forget_note(&fixture, "code");
    }

    let stderr = push(&workspace, "feature-a");
    assert!(
        stderr.contains("`code`") && stderr.contains("--force"),
        "the push said nothing about code's branch: {stderr}"
    );
    assert_eq!(
        git(&code, &["rev-parse", "feature-a"]),
        before,
        "left as it is until `--force`: {stderr}"
    );
}

#[test]
fn a_withdrawn_tracker_is_not_skipped_in_silence() {
    withdrawn_tracker(false);
}

#[test]
fn a_withdrawn_tracker_is_not_skipped_in_silence_when_composing_decides() {
    withdrawn_tracker(true);
}
