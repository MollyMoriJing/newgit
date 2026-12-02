//! A dropped tracker is not work while its branch is something a pin it
//! could have been given holds: root's `main` here, or on the remote as last
//! fetched, or the root commit the instance was spawned on. Past every such
//! pin it is work done before the drop, and still reaches its mirror
//! (`touched_trackers`, #325, with #497's rule).
//!
//! - Ported from #497's `export_pins_and_records.rs`: with
//!   `NEWGIT_TEST_NO_REMOTE_MAIN`, so the remote's `main` of the tracker
//!   (which would also answer) is not there: spawned on an existing branch,
//!   `--from` a commit, `git pull`ed since, and work then drop.
//! - With no newgit remote at all (a plain `origin`, export targets), where
//!   the rule decides alone: the same cases, and `--from` a branch `main`
//!   has not merged, which only the spawn's own base pins.
//!
//! A nested tracker's pin, inside its parent's, is found by
//! `compose::pin_at` (`crates/newgit-core/tests/pin_at_nested.rs`).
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

// ── No newgit remote: the rule decides alone ─────────────────────────────

/// A store with no newgit remote: a plain bare `origin`, and nothing else.
fn local_setup(temp: &Utf8Path) -> Fixture {
    let repos = temp.join("artifacts");
    std::fs::create_dir_all(&repos).expect("mkdir");
    let remote = FakeRemote::start(repos);
    let store = temp.join("store");
    std::fs::create_dir_all(&store).expect("mkdir");
    git(&store, &["init", "-q", "-b", "main"]);
    std::fs::write(store.join("README.md"), "hello\n").expect("write");
    git(&store, &["add", "."]);
    git(&store, &["commit", "-q", "-m", "initial"]);
    publish_ssh_key(temp, "jack", &temp.join("home/.ssh/id_ed25519"));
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
    let origin = temp.join("origin.git");
    git(
        temp,
        &["init", "-q", "--bare", "-b", "main", origin.as_str()],
    );
    git(
        &fixture.store,
        &["remote", "add", "origin", origin.as_str()],
    );
    fixture
}

#[test]
fn without_a_remote_an_existing_branch_is_not_work() {
    let (_guard, temp) = tempdir();
    let fixture = local_setup(&temp);
    let (code, app) = two_targets(&fixture);
    lag_app(&fixture);
    git(&fixture.store, &["branch", "feature-a"]);
    fixture.ok(&fixture.store, &["spawn", "feature-a", "--drop", "app"]);
    let workspace = workspace_of(&fixture, "feature-a");
    commit(&workspace, "change.txt", "agent work\n");
    let stderr = push(&workspace, "feature-a");
    only_code_got_it(&code, &app, &workspace, &stderr);
}

#[test]
fn without_a_remote_a_spawn_from_a_commit_is_not_work() {
    let (_guard, temp) = tempdir();
    let fixture = local_setup(&temp);
    let (code, app) = two_targets(&fixture);
    lag_app(&fixture);
    let sha = git(&fixture.store, &["rev-parse", "HEAD"]);
    fixture.ok(
        &fixture.store,
        &["spawn", "feature-a", "--from", &sha, "--drop", "app"],
    );
    let workspace = workspace_of(&fixture, "feature-a");
    commit(&workspace, "change.txt", "agent work\n");
    let stderr = push(&workspace, "feature-a");
    only_code_got_it(&code, &app, &workspace, &stderr);
}

#[test]
fn without_a_remote_main_pulled_after_spawning_is_not_work() {
    let (_guard, temp) = tempdir();
    let fixture = local_setup(&temp);
    let (code, app) = two_targets(&fixture);
    fixture.ok(&fixture.store, &["spawn", "feature-a", "--drop", "app"]);
    let workspace = workspace_of(&fixture, "feature-a");
    lag_app(&fixture);
    // With no newgit remote, the workspace pulls from the store's `origin`.
    git(&fixture.store, &["push", "-q", "origin", "main"]);
    git(
        &workspace,
        &["pull", "-q", "--no-rebase", "--no-edit", "origin", "main"],
    );
    commit(&workspace, "change.txt", "agent work\n");
    let stderr = push(&workspace, "feature-a");
    only_code_got_it(&code, &app, &workspace, &stderr);
}

// ── The spawn's own base ──────────────────────────────────────────────────

#[test]
fn a_spawn_from_an_unmerged_branch_is_not_work_where_only_its_base_pins_it() {
    let (_guard, temp) = tempdir();
    let fixture = setup(&temp);
    let (code, app) = two_targets(&fixture);
    // `topic`, an instance, moves `app` past anything `main` pins, and is
    // pushed but never merged.
    fixture.ok(&fixture.store, &["spawn", "topic"]);
    let topic = workspace_of(&fixture, "topic");
    commit(&topic, "app/main.ts", "app on topic\n");
    push(&topic, "topic");
    assert!(branches(&app).contains("refs/heads/topic"));

    fixture.ok(
        &fixture.store,
        &["spawn", "feature-a", "--from", "topic", "--drop", "app"],
    );
    let workspace = workspace_of(&fixture, "feature-a");
    commit(&workspace, "change.txt", "agent work\n");
    let stderr = push_without_remote_main(&workspace, &[], "feature-a");
    assert!(
        branches(&code).contains("refs/heads/feature-a"),
        "root's work goes to root's target: {stderr}"
    );
    assert!(
        !branches(&app).contains("refs/heads/feature-a"),
        "app's mirror got a branch of what `topic` did: {stderr}"
    );
}
