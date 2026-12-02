//! The auto-maintenance a short-lived command defers to its end
//! (`newgit_core::git`, #325) runs only where Git would have run its own: not
//! for a fetch that opted out (a stepped fetch's bands, #432), not where the
//! repo turned it off, and in the foreground where it turned detaching off.
//!
//! One test: what is deferred is the process's, and these steps share it.

use std::process::Command;

use camino::Utf8PathBuf;
use newgit_core::git;

struct TempDir(Utf8PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tempdir() -> (TempDir, Utf8PathBuf) {
    let dir = std::env::temp_dir().join(format!("newgit-deferred-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("mkdir");
    let path = Utf8PathBuf::from_path_buf(dir.canonicalize().expect("canonical")).expect("utf8");
    (TempDir(path.clone()), path)
}

fn repo(temp: &Utf8PathBuf, name: &str, config: &[(&str, &str)]) -> String {
    let repo = temp.join(name);
    assert!(
        Command::new("git")
            .args(["init", "-q", repo.as_str()])
            .status()
            .expect("git runs")
            .success()
    );
    for (key, value) in config {
        assert!(
            Command::new("git")
                .args(["-C", repo.as_str(), "config", key, value])
                .status()
                .expect("git runs")
                .success()
        );
    }
    repo.to_string()
}

fn fetch<'a>(repo: &'a str, extra: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec!["-C", repo, "fetch", "--quiet", "--no-write-fetch-head"];
    args.extend_from_slice(extra);
    args.extend(["--", "https://example.invalid/x.git"]);
    args
}

#[test]
fn deferred_maintenance_runs_only_where_git_would_have() {
    let (_guard, temp) = tempdir();
    // Each repo says what it wants itself: the developer's global config is
    // read too, as Git reads it, and CI's turns auto-maintenance off.
    let on = ("maintenance.auto", "true");
    let plain = repo(&temp, "plain", &[on, ("maintenance.autoDetach", "true")]);
    let band = repo(&temp, "band", &[on]);
    let opted = repo(&temp, "opted", &[on]);
    let off = repo(&temp, "off", &[("maintenance.auto", "false")]);
    let attached = repo(
        &temp,
        "attached",
        &[on, ("maintenance.autoDetach", "false")],
    );
    let gc_attached = repo(&temp, "gc-attached", &[on, ("gc.autoDetach", "false")]);

    git::defer_auto_maintenance();
    git::note_maintenance(&fetch(&plain, &[]));
    // The shape `fetch_refs_with` runs for each band of a stepped fetch.
    git::note_maintenance(&fetch(&band, &["--deepen=64", "--no-auto-maintenance"]));
    git::note_maintenance(&{
        let mut args = vec!["-c", "maintenance.auto=false"];
        args.extend(fetch(&opted, &[]));
        args
    });
    git::note_maintenance(&fetch(&off, &[]));
    git::note_maintenance(&fetch(&attached, &[]));
    git::note_maintenance(&fetch(&gc_attached, &[]));
    // Twice in one repo is still one pass.
    git::note_maintenance(&fetch(&plain, &[]));
    // Not a command that runs auto-maintenance.
    git::note_maintenance(&["-C", &plain, "rev-parse", "HEAD"]);

    let mut runs = git::deferred_maintenance();
    runs.sort();
    let run = |repo: &str, detach: bool| {
        let mut run: Vec<String> = ["-C", repo, "maintenance", "run", "--auto", "--quiet"]
            .map(ToOwned::to_owned)
            .to_vec();
        if detach {
            run.push("--detach".to_owned());
        }
        run
    };
    let mut expected = vec![
        run(&plain, true),
        run(&attached, false),
        run(&gc_attached, false),
    ];
    expected.sort();
    assert_eq!(runs, expected);

    // Taken: a second pass has nothing to run.
    assert!(git::deferred_maintenance().is_empty());
}
