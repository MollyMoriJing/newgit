// How many Git processes `newgit serve` starts to land a merge: what a
// merger waits for. Each costs a process start (5 to 8 ms on a loaded Mac),
// so a landing's latency follows the count more than anything Git does in
// them. A fast-forward of two trackers (root, and blog with its pin) is
// begun and finished by hand against a server whose every Git process is
// traced (`GIT_TRACE2_EVENT`), and the processes each request started are
// counted, up to its answer (the stored rooted histories and exports that
// follow a landing run after it, in the background).
//
// On the dogfood project (six trackers, t3code's 31k files), the same
// change took a merge's server work from 59–60 processes to 38: the landing
// log written in process instead of by `fast-import` (which unpacked its
// objects with one full flush of the device each), pins read through the
// merge's readers instead of one `ls-tree` a tracker, one `cat-file
// --batch-command` a repository instead of a `--batch` and a
// `--batch-check`, readers kept from the finish's checks into its attempts,
// and no landing ref written in the store for a commit copied there.

include!("support/serve.rs");
include!("support/serve_merge.rs");

/// `newgit serve`, every Git process it starts traced into `trace`.
fn start_traced(temp: &Utf8Path, trace: &Utf8Path) -> Server {
    let data = temp.join("serve");
    let mut child = Command::new(env!("CARGO_BIN_EXE_newgit"))
        .args([
            "serve",
            "--data",
            data.as_str(),
            "--listen",
            "127.0.0.1:0",
            "--allow",
            "*",
        ])
        .env("NEWGIT_SERVE_DEV_LOGIN_SECRET", SECRET)
        .env("GIT_TRACE2_EVENT", trace.as_str())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("newgit serve starts");
    let mut line = String::new();
    BufReader::new(child.stdout.take().expect("stdout"))
        .read_line(&mut line)
        .expect("it says where it listens");
    let url = line.trim().rsplit(' ').next().expect("a URL").to_owned();
    Server { child, url, data }
}

/// The Git commands started after byte `from` of `trace` (each process's
/// first `start` event: its command line).
fn started_after(trace: &Utf8Path, from: usize) -> Vec<String> {
    let text = std::fs::read_to_string(trace).unwrap_or_default();
    text.get(from..)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|event| event["event"] == "start")
        .map(|event| {
            event["argv"]
                .as_array()
                .map(|argv| {
                    argv.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default()
        })
        .collect()
}

fn length(trace: &Utf8Path) -> usize {
    std::fs::metadata(trace).map_or(0, |meta| meta.len() as usize)
}

/// What a request started, said when it is over its ceiling.
fn within(what: &str, started: &[String], ceiling: usize) {
    assert!(
        started.len() <= ceiling,
        "{what} started {} Git processes, more than {ceiling}:\n{}",
        started.len(),
        started.join("\n")
    );
}

#[test]
fn a_fast_forward_lands_with_few_git_processes() {
    let (_guard, temp) = tempdir();
    let trace = temp.join("serve-trace.json");
    let server = start_traced(&temp, &trace);
    let home = temp.join("jack");
    let token = login(&server, &home, "jack");
    let _store = merge_project(&temp, &home, &server);
    let base = list_of(&server, &token, "main");
    let root = clone_tracker(&server, &token, &temp, "root", "root-a");
    let blog = clone_tracker(&server, &token, &temp, "blog", "blog-a");
    let blog_commit = commit_on(
        &home,
        &blog,
        &base["blog"],
        &[("post.md", Some("hello, world\n"))],
        &[],
        "post grows",
    );
    let root_commit = commit_on(
        &home,
        &root,
        &base["root"],
        &[("README.md", Some("one\ntwo\nthree\nfour\n"))],
        &[("blog", &blog_commit)],
        "readme grows, and blog",
    );
    let mut list = base.clone();
    list.insert("root".into(), root_commit.clone());
    list.insert("blog".into(), blog_commit.clone());
    let sent = [
        Sent {
            tracker: "root",
            dir: &root,
            commit: root_commit.clone(),
        },
        Sent {
            tracker: "blog",
            dir: &blog,
            commit: blog_commit.clone(),
        },
    ];

    // Begin, counted alone; then begun again by hand, which pushes each
    // commit to its landing ref (Git's own receive, not counted).
    let at_begin = length(&trace);
    let bearer = format!("Bearer {token}");
    let (status, begun) = http(
        &server.url,
        "POST",
        "/v1/projects/jack/store/branches/main/merge",
        &[("authorization", bearer.as_str())],
        &serde_json::json!({ "base": base, "list": list, "uploaded": false }).to_string(),
    );
    assert_eq!(status, 200, "{begun}");
    let begin = started_after(&trace, at_begin);
    let (status, begun) = begin_by_hand(&server, &token, "main", &base, &list, &sent);
    assert_eq!(status, 200, "{begun}");

    let at_finish = length(&trace);
    let moves = serde_json::json!([
        { "tracker": "blog", "branch": "main", "old": base["blog"], "new": blog_commit },
    ]);
    let (status, answer) = finish_by_hand(&server, &token, "main", &base, &list, moves);
    let finish = started_after(&trace, at_finish);
    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer["merged"], false, "a fast-forward: {answer}");
    assert_eq!(list_of(&server, &token, "main"), list, "it landed");

    // Measured: begin 3 (one reader for each repository it reads), finish
    // 17 (readers, each store's check and ref transaction, the log's
    // compare-and-swap, and the landing refs dropped and background work
    // started as it answers, which may or may not be counted). The
    // ceilings leave room for that timing, not for a process a tracker.
    within("begin", &begin, 6);
    within("finish", &finish, 20);
    // The landing log is written in process: no `fast-import`, and so no
    // `unpack-objects` syncing each of its objects with a flush of its own.
    for started in &finish {
        assert!(
            !started.contains("fast-import") && !started.contains("unpack-objects"),
            "the landing log is written in process: {started}"
        );
    }
    // Pins are read through the merge's readers, not one `ls-tree` each,
    // and a reader is one `cat-file --batch-command`, never a `--batch`
    // and a `--batch-check` beside it.
    for started in begin.iter().chain(&finish) {
        assert!(!started.contains(" ls-tree "), "{started}");
        assert!(
            !started.ends_with("cat-file --batch") && !started.ends_with("cat-file --batch-check"),
            "{started}"
        );
    }
}
