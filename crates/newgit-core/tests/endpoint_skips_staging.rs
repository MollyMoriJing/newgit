//! The Git endpoint's checks fetch every branch of each tracker's repo, but
//! not the scratch branches a stepped push stages on (`newgit-staging*`). A
//! push cut off part way leaves them behind, and once t3code's repo on
//! newgit.dev held one partway into its upstream's history, every merge
//! check's fetch of its branches failed (Artifacts answered HTTP 500), so no
//! merge could land. Here the left-behind branch names a commit the repo
//! cannot send.
//!
//! New tests live in their own file per AGENTS.md's "Working in parallel".

use std::collections::BTreeMap;
use std::process::Command;

use camino::{Utf8Path, Utf8PathBuf};
use newgit_core::SourceSubstrate;
use newgit_core::endpoint::{
    AncestryCheck, AncestryPlan, IndexPlan, Source, check_ancestry, check_index,
};
use newgit_core::manager::BranchManager;
use newgit_core::store::MetadataStore;

fn git(dir: &Utf8Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir.as_str())
        .args(args)
        .env("GIT_AUTHOR_NAME", "ana")
        .env("GIT_AUTHOR_EMAIL", "ana@example.com")
        .env("GIT_COMMITTER_NAME", "ana")
        .env("GIT_COMMITTER_EMAIL", "ana@example.com")
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn tempdir() -> (tempfile::TempDir, Utf8PathBuf) {
    let temp = tempfile::tempdir().expect("tempdir");
    let path = Utf8PathBuf::from_path_buf(temp.path().canonicalize().expect("canonicalize"))
        .expect("utf8 tempdir");
    (temp, path)
}

/// A project with a tracker in Git carved out, its trackers
/// published as bare repos the way the remote holds them. Returns the
/// project's HEAD and each tracker's (repo, main).
fn published(temp: &Utf8Path) -> (String, BTreeMap<String, (Utf8PathBuf, String)>) {
    let repo = temp.join("store");
    std::fs::create_dir_all(repo.join("apps/payments")).expect("mkdir");
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("README.md"), "hello\n").expect("write");
    std::fs::write(repo.join("apps/payments/README.md"), "payments\n").expect("write");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "initial"]);
    let store = MetadataStore::init(&repo, "proj", SourceSubstrate::Git).expect("init");
    BranchManager::open(store.clone())
        .expect("manager")
        .create_git_tracker(
            "payments",
            "user:jack",
            &[Utf8PathBuf::from("apps/payments")],
        )
        .expect("carve");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "newgit"]);
    // Made after the carve: only payments' history has it. (What was
    // committed before stays in root's history, readable by root's readers.)
    std::fs::write(repo.join("apps/payments/key.txt"), "PAYMENTS-ONLY\n").expect("write");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "the key"]);
    let manager = BranchManager::open(store.clone()).expect("reopen");
    manager.sync_project_root().expect("split");

    let trackers_git = store.paths().tracker_store.clone();
    let mut out = BTreeMap::new();
    for tracker in ["root", "access", "payments"] {
        let bare = temp.join(format!("remote/{tracker}.git"));
        git(temp, &["init", "-q", "--bare", "-b", "main", bare.as_str()]);
        let tip = ["instances/main", "main"]
            .iter()
            .find_map(|branch| {
                Command::new("git")
                    .args([
                        &format!("--git-dir={trackers_git}"),
                        "rev-parse",
                        "--verify",
                        "-q",
                        &format!("refs/trackers/{tracker}/{branch}"),
                    ])
                    .output()
                    .ok()
                    .filter(|output| output.status.success())
                    .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
            })
            .expect("tracker has history");
        git(
            temp,
            &[
                &format!("--git-dir={trackers_git}"),
                "push",
                "-q",
                bare.as_str(),
                &format!("{tip}:refs/heads/main"),
            ],
        );
        out.insert(tracker.to_owned(), (bare, tip));
    }
    (git(&repo, &["rev-parse", "HEAD"]), out)
}

fn repos(trackers: &BTreeMap<String, (Utf8PathBuf, String)>) -> BTreeMap<String, Source> {
    trackers
        .iter()
        .map(|(tracker, (repo, _))| {
            (
                tracker.clone(),
                Source {
                    url: repo.to_string(),
                    auth: "Basic eDpwdw==".to_owned(),
                    namespace: None,
                },
            )
        })
        .collect()
}

/// A branch `name` on `bare`, at a commit its repo cannot send: the commit
/// is pushed, then its object removed, as a push cut off part way can leave
/// a branch the remote fails to serve.
fn unservable_branch(temp: &Utf8Path, bare: &Utf8Path, name: &str) {
    let work = temp.join(format!("work-{name}"));
    git(temp, &["clone", "-q", bare.as_str(), work.as_str()]);
    std::fs::write(work.join("staged.txt"), "staged\n").expect("write");
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "a step"]);
    let commit = git(&work, &["rev-parse", "HEAD"]);
    git(
        &work,
        &["push", "-q", "origin", &format!("HEAD:refs/heads/{name}")],
    );
    let object = bare.join(format!("objects/{}/{}", &commit[..2], &commit[2..]));
    std::fs::remove_file(&object).expect("the step's commit is a loose object");
    let fetched = Command::new("git")
        .args([
            "-C",
            work.as_str(),
            "fetch",
            "-q",
            "--depth=1",
            bare.as_str(),
        ])
        .arg(format!("+refs/heads/{name}:refs/fetched"))
        .output()
        .expect("git runs");
    assert!(!fetched.status.success(), "the branch cannot be fetched");
}

#[test]
fn the_checks_leave_a_staging_branch_the_repo_cannot_send_alone() {
    let (_guard, temp) = tempdir();
    let (_, trackers) = published(&temp);
    let (payments, tip) = trackers["payments"].clone();
    unservable_branch(&temp, &payments, "newgit-staging-merge");
    let container = temp.join("container");

    let answers = check_ancestry(&AncestryPlan {
        dir: container.clone(),
        repos: repos(&trackers),
        checks: vec![AncestryCheck {
            tracker: "payments".to_owned(),
            old: tip.clone(),
            new: tip.clone(),
        }],
    })
    .expect("the ancestry check fetches past it");
    assert!(answers[0].on_main, "{answers:?}");

    let list: BTreeMap<String, String> = trackers
        .iter()
        .map(|(tracker, (_, commit))| (tracker.clone(), commit.clone()))
        .collect();
    let index = check_index(&IndexPlan {
        dir: container.clone(),
        repos: repos(&trackers),
        list: list.clone(),
    })
    .expect("the index check fetches past it");
    assert!(index.matches, "{:?} vs {list:?}", index.actual);

    let refs = git(
        &container,
        &[
            "--git-dir=trackers.git",
            "for-each-ref",
            "--format=%(refname)",
            "refs/trackers/payments/",
        ],
    );
    assert!(refs.contains("refs/trackers/payments/heads/main"), "{refs}");
    assert!(!refs.contains("newgit-staging"), "{refs}");
}
