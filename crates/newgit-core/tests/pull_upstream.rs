//! A tracker's `upstream` (#489): the outside project a tracker in Git
//! forks (`t3code` ← pingdotgg/t3code), merged in from inside newgit. Plain
//! `newgit pull` fast-forwards or merges it; a conflict passes it over and
//! names it; `newgit pull <tracker> --upstream` leaves the conflicting merge
//! in the workspace as `git merge` would, and committing it makes a tracker
//! merge whose second parent is the upstream's tip.
//!
//! New tests live in their own file per AGENTS.md's "Working in parallel"
//! conventions.

mod imports;

use camino::{Utf8Path, Utf8PathBuf};
use imports::*;
use newgit_core::manager::{RemoteExportOptions, UpstreamPull};
use newgit_core::store::MetadataStore;

fn commit_all(store: &MetadataStore, message: &str) {
    let repo = store.paths().project_root.clone();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", message]);
}

/// Set `t3code`'s `upstream` as written (uncommitted).
fn set_upstream(store: &MetadataStore, upstream: &str) {
    let path = store
        .paths()
        .project_root
        .join(".newgit/trackers/t3code.toml");
    let text = std::fs::read_to_string(&path).expect("definition");
    let mut kept: String = text
        .lines()
        .filter(|line| !line.starts_with("upstream "))
        .map(|line| format!("{line}\n"))
        .collect();
    kept.push_str(&format!("upstream = {upstream}\n"));
    std::fs::write(&path, kept).expect("write");
}

/// A working clone of the bare `pingdot`, to commit to it as upstream's
/// maintainers would. Returns the new tip.
fn upstream_commit(
    temp: &Utf8Path,
    pingdot: &Utf8Path,
    files: &[(&str, &str)],
    message: &str,
) -> String {
    let clone = temp.join(format!("ping-{}", message.replace([' ', ':', '/'], "-")));
    git(
        temp,
        &[
            "clone",
            "-q",
            "-b",
            "newgit",
            pingdot.as_str(),
            clone.as_str(),
        ],
    );
    git(&clone, &["config", "commit.gpgSign", "false"]);
    let tip = commit_as(&clone, "theo", 2_100_000_000, files, message);
    git(&clone, &["push", "-q", "origin", "newgit"]);
    tip
}

/// `t3code` imported at `apps/t3code` from the fork, whose upstream
/// `pingdot` (a bare copy of the fork as it was, branch `newgit`) is its
/// `upstream`; published. Returns the store and `pingdot`.
fn forked(temp: &Utf8Path) -> (MetadataStore, Utf8PathBuf) {
    let fork = upstream(temp);
    let pingdot = github_copy(temp, &fork, "pingdot");
    let store = project(temp);
    import(&store, &fork);
    set_upstream(
        &store,
        &format!("{{ url = \"{pingdot}\", branch = \"newgit\" }}"),
    );
    commit_all(&store, "t3code's upstream");
    manager(&store).merge("main", "main").expect("publish");
    (store, pingdot)
}

fn main_of(store: &MetadataStore, tracker: &str) -> String {
    store_ref(store, &format!("refs/trackers/{tracker}/main"))
        .unwrap_or_else(|| panic!("`{tracker}` has a main"))
}

fn pin_of(store: &MetadataStore, commit: &str, name: &str) -> String {
    let tracker_store = store.paths().tracker_store.clone();
    git(
        &store.paths().project_root,
        &[
            &format!("--git-dir={tracker_store}"),
            "rev-parse",
            &format!("{commit}:.newgit/pins/{name}"),
        ],
    )
}

fn tracker_git(store: &MetadataStore, args: &[&str]) -> String {
    let tracker_store = store.paths().tracker_store.clone();
    let mut full = vec![format!("--git-dir={tracker_store}")];
    full.extend(args.iter().map(|arg| (*arg).to_owned()));
    let full: Vec<&str> = full.iter().map(String::as_str).collect();
    git(&store.paths().project_root, &full)
}

#[test]
fn an_upstream_ahead_fast_forwards_with_its_own_ids() {
    let (_guard, temp) = tempdir();
    let (store, pingdot) = forked(&temp);
    let repo = store.paths().project_root.clone();
    let theirs = upstream_commit(&temp, &pingdot, &[("src/new.ts", "new\n")], "t3: new");

    let pulled = manager(&store).pull(None, &[]).expect("pull");
    assert_eq!(pulled.pulled.len(), 1, "{pulled:?}");
    assert_eq!(pulled.pulled[0].tracker, "t3code");
    assert_eq!(pulled.pulled[0].commits, 1);
    assert!(
        pulled.pulled[0].from.contains("newgit"),
        "{:?}",
        pulled.pulled[0].from
    );
    assert!(pulled.view.is_some());
    assert!(repo.join("apps/t3code/src/new.ts").is_file());
    assert_eq!(
        pin_of(&store, "refs/trackers/root/instances/main", "t3code"),
        theirs,
        "a tracker that mounts nothing has its upstream's ids"
    );

    let again = manager(&store).pull(None, &[]).expect("again");
    assert_eq!(again.view, None, "{again:?}");
}

#[test]
fn an_upstream_that_diverged_is_one_merge_with_its_tip_second() {
    let (_guard, temp) = tempdir();
    let (store, pingdot) = forked(&temp);
    let repo = store.paths().project_root.clone();
    commit_as(
        &repo,
        "ana",
        1_900_000_000,
        &[("apps/t3code/src/ours.ts", "ours\n")],
        "t3: ours",
    );
    manager(&store).merge("main", "main").expect("publish ours");
    let ours = main_of(&store, "t3code");
    let theirs = upstream_commit(&temp, &pingdot, &[("src/new.ts", "new\n")], "t3: new");

    let pulled = manager(&store)
        .pull(None, &["t3code".to_owned()])
        .expect("pull");
    assert!(pulled.view.is_some(), "{pulled:?}");
    assert!(repo.join("apps/t3code/src/new.ts").is_file());
    assert!(repo.join("apps/t3code/src/ours.ts").is_file());
    let pin = pin_of(&store, "refs/trackers/root/instances/main", "t3code");
    assert_eq!(
        tracker_git(
            &store,
            &["rev-parse", &format!("{pin}^1"), &format!("{pin}^2")]
        ),
        format!("{ours}\n{theirs}")
    );
    assert_eq!(
        tracker_git(&store, &["log", "-1", "--format=%an", &pin]),
        "newgit",
        "newgit's own merge"
    );
}

/// Both sides change `src/app.ts`: plain pull passes the upstream over, and
/// `--upstream` leaves the merge in the project root. Returns the store, the
/// project root, the pin before, and the upstream's tip.
fn conflicting(temp: &Utf8Path) -> (MetadataStore, Utf8PathBuf, String, String) {
    let (store, pingdot) = forked(temp);
    let repo = store.paths().project_root.clone();
    commit_as(
        &repo,
        "ana",
        1_900_000_000,
        &[("apps/t3code/src/app.ts", "ours\n")],
        "t3: ours",
    );
    manager(&store).merge("main", "main").expect("publish ours");
    let ours = main_of(&store, "t3code");
    let theirs = upstream_commit(temp, &pingdot, &[("src/app.ts", "theirs\n")], "t3: theirs");

    let pulled = manager(&store).pull(None, &[]).expect("pull");
    assert_eq!(pulled.view, None, "{pulled:?}");
    assert_eq!(pulled.upstream_failed.len(), 1, "{pulled:?}");
    assert!(
        pulled.upstream_failed[0]
            .2
            .contains("`newgit pull t3code --upstream`"),
        "{:?}",
        pulled.upstream_failed
    );
    (store, repo, ours, theirs)
}

#[test]
fn a_conflict_is_left_in_the_workspace_and_its_commit_is_a_merge_with_upstream() {
    let (_guard, temp) = tempdir();
    let (store, repo, ours, theirs) = conflicting(&temp);
    let head = git(&repo, &["rev-parse", "HEAD"]);

    let UpstreamPull::Merging(merging) = manager(&store)
        .pull_upstream(None, "t3code")
        .expect("pull --upstream")
    else {
        panic!("a conflict");
    };
    assert_eq!(merging.files, ["apps/t3code/src/app.ts"]);
    assert_eq!(merging.committed, None);
    assert_eq!(git(&repo, &["rev-parse", "MERGE_HEAD"]), merging.merge_head);
    assert_eq!(
        git(&repo, &["rev-parse", "MERGE_HEAD^"]),
        head,
        "the upstream's side stands on HEAD"
    );
    let text = std::fs::read_to_string(repo.join("apps/t3code/src/app.ts")).expect("read");
    assert!(text.contains("<<<<<<<") && text.contains("ours") && text.contains("theirs"));
    let unmerged = git(&repo, &["diff", "--name-only", "--diff-filter=U"]);
    assert_eq!(
        unmerged, "apps/t3code/src/app.ts",
        "only the mount conflicts"
    );

    std::fs::write(repo.join("apps/t3code/src/app.ts"), "both\n").expect("resolve");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "--no-edit"]);
    assert_eq!(
        git(&repo, &["rev-parse", "HEAD^1", "HEAD^2"]),
        format!("{head}\n{}", merging.merge_head),
        "`git commit` keeps both parents"
    );

    manager(&store)
        .merge("main", "main")
        .expect("publish the merge");
    let main = main_of(&store, "t3code");
    assert_eq!(
        tracker_git(
            &store,
            &["rev-parse", &format!("{main}^1"), &format!("{main}^2")]
        ),
        format!("{ours}\n{theirs}"),
        "a t3code merge on its pin and the upstream's tip"
    );
    assert_eq!(
        tracker_git(&store, &["show", &format!("{main}:src/app.ts")]),
        "both"
    );

    let again = manager(&store).pull(None, &[]).expect("again");
    assert!(again.upstream_failed.is_empty(), "{again:?}");
    assert_eq!(again.view, None, "{again:?}");
}

#[test]
fn an_aborted_merge_leaves_nothing_behind() {
    let (_guard, temp) = tempdir();
    let (store, repo, _, _) = conflicting(&temp);
    let head = git(&repo, &["rev-parse", "HEAD"]);
    let UpstreamPull::Merging(_) = manager(&store)
        .pull_upstream(None, "t3code")
        .expect("pull --upstream")
    else {
        panic!("a conflict");
    };
    git(&repo, &["merge", "--abort"]);
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), head);
    assert!(!git_ok(
        &repo,
        &["rev-parse", "-q", "--verify", "MERGE_HEAD"]
    ));
    assert_eq!(git(&repo, &["status", "--porcelain"]), "");
    assert_eq!(
        std::fs::read_to_string(repo.join("apps/t3code/src/app.ts")).expect("read"),
        "ours\n"
    );
}

#[test]
fn a_commit_on_the_upstream_side_alone_is_refused() {
    let (_guard, temp) = tempdir();
    let (store, repo, _, _) = conflicting(&temp);
    let UpstreamPull::Merging(merging) = manager(&store)
        .pull_upstream(None, "t3code")
        .expect("pull --upstream")
    else {
        panic!("a conflict");
    };
    git(&repo, &["reset", "-q", "--hard", &merging.merge_head]);
    commit_as(
        &repo,
        "ana",
        1_950_000_000,
        &[("README.md", "on it\n")],
        "on the side",
    );
    let error = manager(&store)
        .merge("main", "main")
        .expect_err("a commit on the side alone");
    assert!(error.to_string().contains("alone"), "{error}");
}

#[test]
fn pull_upstream_refuses_what_git_could_not_finish() {
    let (_guard, temp) = tempdir();
    let (store, repo, _, _) = conflicting(&temp);

    std::fs::write(repo.join("apps/t3code/src/app.ts"), "dirty\n").expect("write");
    let dirty = manager(&store)
        .pull_upstream(None, "t3code")
        .expect_err("a dirty mount");
    assert!(dirty.to_string().contains("uncommitted"), "{dirty}");
    git(&repo, &["checkout", "--", "apps/t3code/src/app.ts"]);

    let UpstreamPull::Merging(_) = manager(&store)
        .pull_upstream(None, "t3code")
        .expect("pull --upstream")
    else {
        panic!("a conflict");
    };
    let again = manager(&store)
        .pull_upstream(None, "t3code")
        .expect_err("a merge under way");
    assert!(again.to_string().contains("middle of"), "{again}");
}

#[test]
fn pull_upstream_needs_an_upstream() {
    let (_guard, temp) = tempdir();
    let store = project(&temp);
    let fork = upstream(&temp);
    import(&store, &fork);
    let error = manager(&store)
        .pull_upstream(None, "t3code")
        .expect_err("no upstream");
    assert!(error.to_string().contains("no `upstream`"), "{error}");
}

#[test]
fn an_upstream_merged_cleanly_alone_is_the_pull_commit() {
    let (_guard, temp) = tempdir();
    let (store, pingdot) = forked(&temp);
    let repo = store.paths().project_root.clone();
    let theirs = upstream_commit(&temp, &pingdot, &[("src/new.ts", "new\n")], "t3: new");
    let UpstreamPull::Pulled(outcome) = manager(&store)
        .pull_upstream(None, "t3code")
        .expect("pull --upstream")
    else {
        panic!("clean");
    };
    assert_eq!(outcome.view, Some(git(&repo, &["rev-parse", "HEAD"])));
    assert_eq!(
        git(&repo, &["log", "-1", "--format=%s"]),
        "Update trackers: t3code (1 commit)"
    );
    assert_eq!(
        pin_of(&store, "refs/trackers/root/instances/main", "t3code"),
        theirs
    );
}

#[test]
fn inside_an_instance_the_conflict_is_left_in_its_workspace() {
    let (_guard, temp) = tempdir();
    let (store, pingdot) = forked(&temp);
    let feature = manager(&store)
        .spawn("feature", None)
        .expect("spawn")
        .branch
        .workspace_path;
    commit_as(
        &feature,
        "ana",
        1_900_000_000,
        &[("apps/t3code/src/app.ts", "ours\n")],
        "t3: ours",
    );
    let theirs = upstream_commit(&temp, &pingdot, &[("src/app.ts", "theirs\n")], "t3: theirs");
    let UpstreamPull::Merging(merging) = manager(&store)
        .pull_upstream(Some("feature"), "t3code")
        .expect("pull --upstream")
    else {
        panic!("a conflict");
    };
    assert_eq!(merging.place, feature);
    std::fs::write(feature.join("apps/t3code/src/app.ts"), "both\n").expect("resolve");
    git(&feature, &["add", "-A"]);
    git(&feature, &["commit", "-q", "--no-edit"]);
    manager(&store).merge("feature", "main").expect("merge");
    let main = main_of(&store, "t3code");
    assert_eq!(
        tracker_git(&store, &["rev-parse", &format!("{main}^2")]),
        theirs
    );
}

/// The t3code shape: `t3code` mounts `repos` at `.repos`, is exported to its
/// fork (`github`), and its upstream diverged from the fork. Plain pull
/// makes one merge, and the export pushes it with the upstream's own tip as
/// its second parent.
#[test]
fn with_a_child_mounted_the_export_has_the_upstream_tip_second() {
    let (_guard, temp) = tempdir();
    let fork = upstream(&temp);
    let pingdot = github_copy(&temp, &fork, "pingdot");
    commit_as(
        &fork,
        "ana",
        1_690_000_000,
        &[(".repos/effect/LLMS.md", "effect\n")],
        "Vendor effect",
    );
    let github = github_copy(&temp, &fork, "t3code");
    let store = project(&temp);
    import(&store, &fork);
    set_export(
        &store,
        "t3code",
        Some(&export_to(&github, "t3code", "branch = \"newgit\"")),
    );
    set_upstream(
        &store,
        &format!("{{ url = \"{pingdot}\", branch = \"newgit\" }}"),
    );
    commit_all(&store, "export target and upstream");
    manager(&store).merge("main", "main").expect("publish");
    manager(&store)
        .create_git_tracker(
            "repos",
            "project-devs",
            &[Utf8PathBuf::from("apps/t3code/.repos")],
        )
        .expect("carve");
    manager(&store).merge("main", "main").expect("publish");
    manager(&store)
        .export_to_remote("t3code", RemoteExportOptions::default())
        .expect("export");
    let exported = git(&github, &["rev-parse", "newgit"]);
    let theirs = upstream_commit(&temp, &pingdot, &[("src/new.ts", "new\n")], "t3: new");

    let pulled = manager(&store).pull(None, &[]).expect("pull");
    assert!(pulled.view.is_some(), "{pulled:?}");
    assert!(pulled.upstream_failed.is_empty(), "{pulled:?}");
    let repo = store.paths().project_root.clone();
    assert!(repo.join("apps/t3code/src/new.ts").is_file());
    assert!(repo.join("apps/t3code/.repos/effect/LLMS.md").is_file());

    manager(&store).merge("main", "main").expect("merge");
    manager(&store)
        .export_to_remote("t3code", RemoteExportOptions::default())
        .expect("export again");
    let tip = git(&github, &["rev-parse", "newgit"]);
    assert_eq!(
        git(
            &github,
            &["rev-parse", &format!("{tip}^1"), &format!("{tip}^2")]
        ),
        format!("{exported}\n{theirs}"),
        "GitHub sees the fork's line merged with upstream's own tip"
    );

    let again = manager(&store).pull(None, &[]).expect("again");
    assert_eq!(again.view, None, "recognised: {again:?}");
}

/// The t3code shape with a conflict: resolved in the project root and
/// committed, the export still has the upstream's own tip second.
#[test]
fn with_a_child_mounted_a_resolved_conflict_exports_the_upstream_tip_second() {
    let (_guard, temp) = tempdir();
    let fork = upstream(&temp);
    let pingdot = github_copy(&temp, &fork, "pingdot");
    commit_as(
        &fork,
        "ana",
        1_690_000_000,
        &[(".repos/effect/LLMS.md", "effect\n")],
        "Vendor effect",
    );
    let github = github_copy(&temp, &fork, "t3code");
    let store = project(&temp);
    import(&store, &fork);
    set_export(
        &store,
        "t3code",
        Some(&export_to(&github, "t3code", "branch = \"newgit\"")),
    );
    set_upstream(
        &store,
        &format!("{{ url = \"{pingdot}\", branch = \"newgit\" }}"),
    );
    commit_all(&store, "export target and upstream");
    manager(&store).merge("main", "main").expect("publish");
    manager(&store)
        .create_git_tracker(
            "repos",
            "project-devs",
            &[Utf8PathBuf::from("apps/t3code/.repos")],
        )
        .expect("carve");
    let repo = store.paths().project_root.clone();
    commit_as(
        &repo,
        "ana",
        1_900_000_000,
        &[("apps/t3code/src/app.ts", "ours\n")],
        "t3: ours",
    );
    manager(&store).merge("main", "main").expect("publish");
    manager(&store)
        .export_to_remote("t3code", RemoteExportOptions::default())
        .expect("export");
    let exported = git(&github, &["rev-parse", "newgit"]);
    let theirs = upstream_commit(&temp, &pingdot, &[("src/app.ts", "theirs\n")], "t3: theirs");

    let UpstreamPull::Merging(merging) = manager(&store)
        .pull_upstream(None, "t3code")
        .expect("pull --upstream")
    else {
        panic!("a conflict");
    };
    assert_eq!(merging.files, ["apps/t3code/src/app.ts"]);
    assert!(
        repo.join("apps/t3code/.repos/effect/LLMS.md").is_file(),
        "the child stays where it is"
    );
    std::fs::write(repo.join("apps/t3code/src/app.ts"), "both\n").expect("resolve");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "--no-edit"]);
    manager(&store).merge("main", "main").expect("merge");
    manager(&store)
        .export_to_remote("t3code", RemoteExportOptions::default())
        .expect("export again");
    let tip = git(&github, &["rev-parse", "newgit"]);
    assert_eq!(
        git(
            &github,
            &["rev-parse", &format!("{tip}^1"), &format!("{tip}^2")]
        ),
        format!("{exported}\n{theirs}")
    );
    assert_eq!(
        git(&github, &["show", &format!("{tip}:src/app.ts")]),
        "both"
    );
    assert_eq!(
        git(&github, &["show", &format!("{tip}:.repos/effect/LLMS.md")]),
        "effect"
    );
}
