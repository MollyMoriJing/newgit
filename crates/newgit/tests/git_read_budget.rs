//! How many Git processes a warm push and a merge start to read (#325,
//! the read layer): what a ref names, whether an object is there, a merge
//! base, a listing or a config value asked again. Those are answered by one
//! long-lived `git cat-file` per repository and by what Git already said
//! (`newgit_core::git::reads`), so a read starts Git only the first time it
//! is asked after a write.
//!
//! `tests/git_process_budget.rs` holds every Git process to a ceiling;
//! this one holds the reads, which network or landing changes leave alone.
//! Counted from `GIT_TRACE2_EVENT`, which every Git a command starts
//! inherits. A change that crosses a ceiling has added reads, and should
//! say why.
//!
//! New tests live in their own file per AGENTS.md's "Working in parallel".

#![allow(dead_code)]

include!("support/fake_remote.rs");

/// The most one-shot reads a warm `git push` may start. Before the read
/// layer: 14 resolves, 1 object read, 7 ancestry, 20 listings. After: 0, 0,
/// 4, 18.
const PUSH_READS: Reads = Reads {
    resolves: 2,
    objects: 0,
    ancestry: 6,
    listings: 21,
};
/// The most one-shot reads `newgit merge` of a pushed instance may start.
/// Before: 16 resolves, 1 object read, 8 ancestry, 17 listings. After: 0,
/// 0, 3, 15.
const MERGE_READS: Reads = Reads {
    resolves: 2,
    objects: 0,
    ancestry: 5,
    listings: 18,
};

/// Ceilings, by what is read.
struct Reads {
    /// `rev-parse --verify` and `rev-parse <name>`: what a name resolves to.
    resolves: usize,
    /// `cat-file` other than a long-lived `--batch-command`.
    objects: usize,
    /// `merge-base`, `--is-ancestor` or not.
    ancestry: usize,
    /// `for-each-ref`, `show-ref`, and `config` reads.
    listings: usize,
}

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

/// The command `argv` (after `git`) runs and what follows it.
fn command_of(argv: &[String]) -> (&str, &[String]) {
    let mut index = 0;
    while let Some(arg) = argv.get(index) {
        match arg.as_str() {
            "-c" | "-C" | "--git-dir" => index += 2,
            flag if flag.starts_with('-') => index += 1,
            command => return (command, &argv[index + 1..]),
        }
    }
    ("", &[])
}

fn reads(what: &str, processes: &[Started], ceiling: Reads) {
    let mut counted = Reads {
        resolves: 0,
        objects: 0,
        ancestry: 0,
        listings: 0,
    };
    let mut shapes = Vec::new();
    for process in processes {
        let (command, rest) = command_of(&process.argv);
        let bucket = match command {
            "rev-parse" if rest.iter().any(|arg| arg == "--verify") || rest.len() == 1 => {
                &mut counted.resolves
            }
            "cat-file" if !rest.iter().any(|arg| arg.starts_with("--batch-command")) => {
                &mut counted.objects
            }
            "merge-base" => &mut counted.ancestry,
            "for-each-ref" | "show-ref" => &mut counted.listings,
            "config"
                if rest
                    .iter()
                    .any(|arg| arg.starts_with("--get") || arg == "--list") =>
            {
                &mut counted.listings
            }
            _ => continue,
        };
        *bucket += 1;
        shapes.push(process.argv.join(" "));
    }
    eprintln!(
        "{what}: {} resolves, {} object reads, {} ancestry, {} listings",
        counted.resolves, counted.objects, counted.ancestry, counted.listings
    );
    for (name, count, most) in [
        ("resolves", counted.resolves, ceiling.resolves),
        ("object reads", counted.objects, ceiling.objects),
        ("ancestry reads", counted.ancestry, ceiling.ancestry),
        ("listings", counted.listings, ceiling.listings),
    ] {
        assert!(
            count <= most,
            "{what} started {count} {name}, over its ceiling of {most}:\n{}",
            shapes.join("\n")
        );
    }
}

#[test]
fn a_warm_push_and_a_merge_ask_git_little_they_asked_before() {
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
    reads("a warm push", &started(&trace), PUSH_READS);

    let trace = temp.join("merge.trace");
    traced(
        &fixture,
        &fixture.store,
        env!("CARGO_BIN_EXE_newgit"),
        &["merge", "feature"],
        &trace,
    );
    reads("a merge", &started(&trace), MERGE_READS);
}
