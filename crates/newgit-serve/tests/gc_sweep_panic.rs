// A panic sweeping a store's kept mirror views (#498) stops no collection:
// that store's kept views are removed instead (what cannot be judged is not
// kept), it is collected, so are the homes after it, and the pass says why
// in `/v1/serve/status`'s `failed`.

mod support;

use std::time::Duration;

use camino::{Utf8Path, Utf8PathBuf};
use newgit_serve::maintenance;
use support::{HOME, git, project_with_root, server, tempdir};

const OTHER: &str = "jack/q";

fn has(dir: &Utf8Path, object: &str) -> bool {
    std::process::Command::new("git")
        .args(["--git-dir", dir.as_str(), "cat-file", "-e", object])
        .status()
        .expect("git")
        .success()
}

fn kept(dir: &Utf8Path) -> String {
    git(
        dir,
        &["for-each-ref", "--format=%(refname)", "refs/newgit/views/"],
    )
}

/// In `store`: a kept view at `at`, and a commit a force push of branch
/// `side` left behind (pushed from `work`); returns that commit.
fn plant(store: &Utf8Path, prefix: &str, work: &Utf8Path, at: &str, base: &str) -> String {
    git(
        store,
        &[
            "update-ref",
            "refs/newgit/views/root/trusted/0123456789abcdef",
            at,
        ],
    );
    git(work, &["checkout", "-q", "--detach", base]);
    std::fs::write(work.join("left"), format!("left {store}\n")).expect("write");
    git(work, &["add", "."]);
    git(work, &["commit", "-q", "-m", "left"]);
    let left = git(work, &["rev-parse", "HEAD"]);
    let branch = format!("{prefix}refs/heads/side");
    git(
        work,
        &["push", "-q", store.as_str(), &format!("{left}:{branch}")],
    );
    git(
        work,
        &[
            "push",
            "-q",
            "-f",
            store.as_str(),
            &format!("{base}:{branch}"),
        ],
    );
    left
}

/// Run in a process of its own, with the fault file in its environment.
#[test]
fn a_panic_sweeping_kept_views_stops_no_collection() {
    let data = tempdir("gc-sweep-panic");
    let faults = data.join("faults");
    std::fs::write(&faults, "sweep-panic\n").expect("faults");
    let output = std::process::Command::new(std::env::current_exe().expect("this test"))
        .args(["--exact", "in_its_own_process", "--ignored", "--nocapture"])
        .env("NEWGIT_SERVE_FAULT_FILE", faults.as_str())
        .env("NEWGIT_SERVE_GC_GRACE_SECONDS", "0")
        .env("GC_SWEEP_PANIC_DATA", data.as_str())
        .output()
        .expect("runs");
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = std::fs::remove_dir_all(&data);
}

#[test]
#[ignore = "run by a_panic_sweeping_kept_views_stops_no_collection, in a process of its own"]
fn in_its_own_process() {
    let data = Utf8PathBuf::from(std::env::var("GC_SWEEP_PANIC_DATA").expect("its data"));
    let (app, root, commits) = server(&data, 2);
    let (other, other_commits) = project_with_root(&app, OTHER, 2);
    let left = plant(
        &root.dir(),
        &root.prefix(),
        &data.join("work-jack-p"),
        &commits[1],
        &commits[1],
    );
    let other_left = plant(
        &other.dir(),
        &other.prefix(),
        &data.join("work-jack-q"),
        &other_commits[1],
        &other_commits[1],
    );
    assert!(!kept(&root.dir()).is_empty() && !kept(&other.dir()).is_empty());
    // Reflog times are in whole seconds, and one of this second is not
    // older than "0 seconds ago".
    std::thread::sleep(Duration::from_millis(1100));

    // Every sweep panics; the pass goes on through both homes.
    let pass = maintenance::run(&app);
    for home in [HOME, OTHER] {
        let why = pass.failed.get(home).cloned().unwrap_or_default();
        assert!(
            why.contains("panicked") && why.contains("stopping at sweep-panic"),
            "{home}: {:?}",
            pass.failed
        );
    }
    assert!(pass.stores >= 2, "{pass:?}");
    for (store, left) in [(root.dir(), &left), (other.dir(), &other_left)] {
        assert_eq!(kept(&store), "", "{store}'s kept views are removed");
        assert!(!has(&store, left), "{store} was collected");
    }
    assert!(has(&root.dir(), &commits[1]) && has(&other.dir(), &other_commits[1]));
    // And the next pass runs: the thread that calls it is not gone.
    let again = maintenance::run(&app);
    assert!(again.stores >= 2, "{again:?}");
}
