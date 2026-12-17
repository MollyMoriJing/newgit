//! The upstream's side of a merge `newgit pull <tracker> --upstream` left
//! (#489), split again: when the commit it stands on gets another root
//! commit (the remote settled it, as `newgit merge` does after a branch
//! push), the side is split anew. It still pins the upstream's tip, so the
//! merge's second parent is that tip, not a new commit beside the fork's
//! line holding the upstream's whole tree.
//!
//! New tests live in their own file per AGENTS.md's "Working in parallel"
//! conventions.

mod imports;

use camino::{Utf8Path, Utf8PathBuf};
use imports::*;
use newgit_core::compose::NOTES_REF;
use newgit_core::manager::UpstreamPull;
use newgit_core::store::MetadataStore;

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

fn upstream_commit(temp: &Utf8Path, pingdot: &Utf8Path, files: &[(&str, &str)]) -> String {
    let clone = temp.join("ping-theirs");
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
    let tip = commit_as(&clone, "theo", 2_100_000_000, files, "t3: theirs");
    git(&clone, &["push", "-q", "origin", "newgit"]);
    tip
}

fn main_of(store: &MetadataStore, tracker: &str) -> String {
    store_ref(store, &format!("refs/trackers/{tracker}/main"))
        .unwrap_or_else(|| panic!("`{tracker}` has a main"))
}

fn tracker_git(store: &MetadataStore, args: &[&str]) -> String {
    let tracker_store = store.paths().tracker_store.clone();
    let mut full = vec![format!("--git-dir={tracker_store}")];
    full.extend(args.iter().map(|arg| (*arg).to_owned()));
    let full: Vec<&str> = full.iter().map(String::as_str).collect();
    git(&store.paths().project_root, &full)
}

/// `t3code` at `apps/t3code`, its upstream `pingdot`, ours and theirs
/// changing one file, published: the plain pull passes the upstream over.
fn conflicting(temp: &Utf8Path) -> (MetadataStore, Utf8PathBuf, String, String) {
    let fork = upstream(temp);
    let pingdot = github_copy(temp, &fork, "pingdot");
    let store = project(temp);
    import(&store, &fork);
    set_upstream(
        &store,
        &format!("{{ url = \"{pingdot}\", branch = \"newgit\" }}"),
    );
    let repo = store.paths().project_root.clone();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "t3code's upstream"]);
    manager(&store).merge("main", "main").expect("publish");
    commit_as(
        &repo,
        "ana",
        1_900_000_000,
        &[("apps/t3code/src/app.ts", "ours\n")],
        "t3: ours",
    );
    manager(&store).merge("main", "main").expect("publish ours");
    let ours = main_of(&store, "t3code");
    let theirs = upstream_commit(temp, &pingdot, &[("src/app.ts", "theirs\n")]);
    let pulled = manager(&store).pull(None, &[]).expect("pull");
    assert_eq!(pulled.upstream_failed.len(), 1, "{pulled:?}");
    (store, repo, ours, theirs)
}

#[test]
fn a_side_split_again_still_pins_the_upstream_tip() {
    let (_guard, temp) = tempdir();
    let (store, repo, ours, theirs) = conflicting(&temp);
    let head = git(&repo, &["rev-parse", "HEAD"]);

    let UpstreamPull::Merging(merging) = manager(&store)
        .pull_upstream(None, "t3code")
        .expect("pull --upstream")
    else {
        panic!("a conflict");
    };

    // The root commit HEAD stands for is replaced by an equal one made
    // elsewhere, as when the remote settles it: the side no longer stands
    // on it, so it is split again.
    let note = git(&repo, &["notes", "--ref", NOTES_REF, "show", &head]);
    let (tracker, root) = note.split_once(' ').expect("a root note");
    let tree = git(&repo, &["rev-parse", &format!("{root}^{{tree}}")]);
    let parent = git(&repo, &["rev-parse", &format!("{root}^")]);
    let message = git(&repo, &["log", "-1", "--format=%B", root]);
    let settled = git_env(
        &repo,
        &["commit-tree", &tree, "-p", &parent, "-m", &message],
        &[
            ("GIT_COMMITTER_DATE", "2000000000 +0000".to_owned()),
            ("GIT_AUTHOR_DATE", "2000000000 +0000".to_owned()),
        ],
    );
    assert_ne!(settled, root);
    git(
        &repo,
        &[
            "notes",
            "--ref",
            NOTES_REF,
            "add",
            "-f",
            "-m",
            &format!("{tracker} {settled}"),
            &head,
        ],
    );

    std::fs::write(repo.join("apps/t3code/src/app.ts"), "both\n").expect("resolve");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "--no-edit"]);
    assert_eq!(
        git(&repo, &["rev-parse", "HEAD^2"]),
        merging.merge_head,
        "`git commit` keeps the side"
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
        "a t3code merge on its pin and the upstream's own tip"
    );
    assert_eq!(
        tracker_git(&store, &["show", &format!("{main}:src/app.ts")]),
        "both"
    );
}
