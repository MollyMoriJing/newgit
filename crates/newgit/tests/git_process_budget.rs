//! How many Git processes a warm push and a merge start (#325). On macOS a
//! process start is most of what a small Git command costs, and these
//! asked the same questions over and over: `rev-parse
//! --is-shallow-repository` before and after every fetch, the fork records
//! once per split, Git's auto-maintenance after every fetch.
//!
//! Counted from `GIT_TRACE2_EVENT`, which every Git a command starts
//! inherits. The ceilings are what these take now with some room; a change
//! that crosses one has added Git processes, and should say why.
//!
//! New tests live in their own file per AGENTS.md's "Working in parallel".

#![allow(dead_code)]

include!("support/fake_remote.rs");

/// What `git push` in a warm instance may start, all of it: the push, the
/// checkpoint, the sync, the export. 126 before #325, 110 after.
const PUSH_CEILING: usize = 118;
/// What `newgit merge` of a pushed instance may start. 141 before #325, 113
/// after.
const MERGE_CEILING: usize = 120;

fn commit(dir: &Utf8Path, file: &str) {
    std::fs::write(dir.join(file), format!("{file}\n")).expect("write");
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", file]);
}

/// One Git process: its argv after `git`, and the session id that says
/// which process started it.
struct Started {
    argv: Vec<String>,
    sid: String,
}

fn started(trace: &Utf8Path) -> Vec<Started> {
    std::fs::read_to_string(trace)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|event| event["event"] == "start")
        .map(|event| Started {
            argv: event["argv"]
                .as_array()
                .into_iter()
                .flatten()
                .skip(1)
                .filter_map(|arg| arg.as_str().map(ToOwned::to_owned))
                .collect(),
            sid: event["sid"].as_str().unwrap_or_default().to_owned(),
        })
        .collect()
}

fn traced(fixture: &Fixture, dir: &Utf8Path, program: &str, args: &[&str], trace: &Utf8Path) {
    let output = Command::new(program)
        .current_dir(dir.as_str())
        .args(args)
        .env("HOME", fixture.temp.join("home").as_str())
        .env(
            "NEWGIT_KEYS_URL",
            format!("file://{}", fixture.temp.join("published-keys")),
        )
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .env("GIT_TRACE2_EVENT", trace.as_str())
        .output()
        .expect("runs");
    assert!(
        output.status.success(),
        "{program} {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// What every operation here is held to besides its ceiling.
fn check(what: &str, processes: &[Started], ceiling: usize) {
    eprintln!("{what}: {} Git processes", processes.len());
    let shapes: Vec<String> = processes.iter().map(|p| p.argv.join(" ")).collect();
    let count = |needle: &str| shapes.iter().filter(|shape| shape.contains(needle)).count();
    assert_eq!(
        count("--is-shallow-repository"),
        0,
        "{what} asked Git whether a repo is shallow; it reads the `shallow` file"
    );
    // Auto-maintenance runs once per repo as the command ends, started by
    // newgit, never by each fetch.
    let maintenance = processes
        .iter()
        .filter(|process| {
            process.argv.iter().any(|arg| arg == "maintenance")
                && process.argv.iter().any(|arg| arg == "run")
        })
        .count();
    assert!(
        maintenance > 0,
        "{what} fetched, and no auto-maintenance ran at all"
    );
    let by_sid: std::collections::BTreeMap<&str, &Started> =
        processes.iter().map(|p| (p.sid.as_str(), p)).collect();
    for process in processes {
        if !process.argv.iter().any(|arg| arg == "maintenance") {
            continue;
        }
        let parent = process
            .sid
            .rsplit_once('/')
            .and_then(|(parent, _)| by_sid.get(parent));
        assert!(
            !parent.is_some_and(|parent| parent.argv.iter().any(|arg| arg == "fetch")),
            "{what}: a fetch ran auto-maintenance itself"
        );
    }
    assert!(
        processes.len() <= ceiling,
        "{what} started {} Git processes, over its ceiling of {ceiling}:\n{}",
        processes.len(),
        shapes.join("\n")
    );
}

#[test]
fn a_warm_push_and_a_merge_stay_inside_their_git_budgets() {
    let (_guard, temp) = tempdir();
    let fixture = setup(&temp);
    // A tracker in Git besides `root`, so views are compositions of two.
    std::fs::create_dir_all(fixture.store.join("private")).expect("mkdir");
    std::fs::write(fixture.store.join("private/x.txt"), "x\n").expect("write");
    git(&fixture.store, &["add", "-A"]);
    git(&fixture.store, &["commit", "-q", "-m", "private"]);
    fixture.ok(
        &fixture.store,
        &["tracker", "create", "private", "--git", "--path", "private"],
    );
    fixture.ok(&fixture.store, &["merge", "main"]);
    fixture.ok(&fixture.store, &["spawn", "feature"]);
    let workspace = workspace_of(&fixture, "feature");

    // The first push makes the instance's repos; the second is a warm one.
    commit(&workspace, "first.txt");
    let warm_up = temp.join("first.trace");
    traced(
        &fixture,
        &workspace,
        "git",
        &["push", "-q", "origin", "feature"],
        &warm_up,
    );
    commit(&workspace, "second.txt");
    let trace = temp.join("push.trace");
    traced(
        &fixture,
        &workspace,
        "git",
        &["push", "-q", "origin", "feature"],
        &trace,
    );
    check("a warm push", &started(&trace), PUSH_CEILING);

    let trace = temp.join("merge.trace");
    traced(
        &fixture,
        &fixture.store,
        env!("CARGO_BIN_EXE_newgit"),
        &["merge", "feature"],
        &trace,
    );
    check("a merge", &started(&trace), MERGE_CEILING);
}
