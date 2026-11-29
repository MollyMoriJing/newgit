// A kept mirror view is swept before every garbage collection, whatever the
// mirror configuration, and a pull that read `main` before a purge cannot
// keep the purged line by writing after the purge's sweep
// (docs/design/serve.md, decision 11, *A kept view never outlives what it
// was kept for*).
//
// - A purge on a project the export thread no longer visits (left out of
//   `--github`, or `NEWGIT_SERVE_MIRRORS=off`): the next collection sweeps
//   first, and the purged commit is gone from the store after it.
// - A pull held between reading `main` and writing its view while a purge
//   lands and is swept: its write is undone when it reads `main` again.

include!("support/serve.rs");
include!("support/serve_mirror.rs");

fn kept_in(home: &Utf8Path, dir: &Utf8Path) -> Vec<String> {
    git(
        home,
        dir,
        &[
            "--git-dir",
            dir.as_str(),
            "for-each-ref",
            "--format=%(objectname)",
            "refs/newgit/views/",
        ],
    )
    .lines()
    .map(str::to_owned)
    .collect()
}

fn has_object(dir: &Utf8Path, object: &str) -> bool {
    std::process::Command::new("git")
        .args(["--git-dir", dir.as_str(), "cat-file", "-e", object])
        .output()
        .is_ok_and(|output| output.status.success())
}

/// Whether anything a kept view in `dir` reaches is `commit`.
fn kept_reach(home: &Utf8Path, dir: &Utf8Path, commit: &str) -> bool {
    let kept = kept_in(home, dir);
    if kept.is_empty() {
        return false;
    }
    let mut args = vec!["--git-dir", dir.as_str(), "rev-list"];
    args.extend(kept.iter().map(String::as_str));
    git(home, dir, &args).lines().any(|line| line == commit)
}

fn until(what: &str, seconds: u64, mut done: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(seconds);
    while !done() {
        assert!(std::time::Instant::now() < deadline, "{what}");
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// The server again, on `listen`, over the same data: `configured` says
/// whether `--github` names the project; `env` set for it too.
fn serve_again(
    temp: &Utf8Path,
    github: &Github,
    listen: &str,
    configured: bool,
    env: &[(&str, &str)],
) -> Server {
    let data = temp.join("serve");
    let config = temp.join("github-again.toml");
    let mut text = format!(
        "api = \"{}\"\ngit = \"file://{}/\"\n",
        no_api(),
        github.root
    );
    if configured {
        text.push_str(&format!(
            "[projects.\"jack/store\"]\nwebhook_secret = \"{WEBHOOK_SECRET}\"\ntoken = \"test-token\"\n"
        ));
    }
    std::fs::write(&config, text).expect("github.toml");
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o600)).expect("chmod");
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_newgit"))
        .args([
            "serve",
            "--data",
            data.as_str(),
            "--listen",
            listen,
            "--allow",
            "*",
        ])
        .args(["--github", config.as_str()])
        .env("NEWGIT_SERVE_DEV_LOGIN_SECRET", SECRET)
        .env("NEWGIT_SERVE_MIRROR_WAITS", "short")
        .envs(env.iter().copied())
        .stdout(Stdio::piped())
        .stderr(std::fs::File::create(temp.join("serve-again.log")).expect("log"))
        .spawn()
        .expect("newgit serve starts");
    let mut line = String::new();
    BufReader::new(child.stdout.take().expect("stdout"))
        .read_line(&mut line)
        .expect("it says where it listens");
    let url = line.trim().rsplit(' ').next().expect("a URL").to_owned();
    Server { child, url, data }
}

fn t3_event(commit: &str) -> String {
    serde_json::json!({
        "ref": "refs/heads/main", "after": commit, "deleted": false,
        "repository": { "full_name": "jack/t3code" }, "pusher": { "name": "jack" },
    })
    .to_string()
}

/// A mirrored project whose `t3code` is a target of its own, with a key
/// landed from that mirror: the project's store, the mirror's clone, the
/// commit before the key, and the key's commit.
struct Leaked {
    home: Utf8PathBuf,
    store: Utf8PathBuf,
    work: Utf8PathBuf,
    clean: String,
    leaked: String,
    devs: Utf8PathBuf,
}

fn leak(temp: &Utf8Path, github: &Github, server: &Server, token: &str, probe: bool) -> Leaked {
    let home = temp.join("jack");
    let mirror = github.repo("jack/mirror");
    let t3 = github.repo("jack/t3code");
    let store = mirrored_project(temp, &home, server);
    mirror_main_until(&mirror, |tip| !tip.is_empty());
    set_definition_export(
        &store,
        "t3code",
        Some("{ url = \"github.com/jack/t3code\", name = \"t3code\" }"),
    );
    git(
        &home,
        &store,
        &["commit", "-q", "-am", "t3code exports on its own"],
    );
    newgit(&home, &store, &["merge", "main"]);
    mirror_main_until(&t3, |tip| !tip.is_empty());
    let work = mirror_clone(&home, temp, &t3, "t3-work");
    let clean = git(&home, &work, &["rev-parse", "HEAD"]);
    std::fs::write(work.join("app.ts"), "KEY=sk-live\n").expect("write");
    git(&home, &work, &["commit", "-q", "-am", "add the key"]);
    git(&home, &work, &["push", "-q", "origin", "main"]);
    let leaked = git(&home, &work, &["rev-parse", "HEAD"]);
    let (status, answer) = deliver(server, "push", "d-key", &t3_event(&leaked));
    assert_eq!(status, 202, "{answer}");
    let done = pulls_done(server, token);
    assert_eq!(last_ended(&done)["outcome"], "landed", "{done}");
    let devs = temp.join("serve/homes/jack/store/stores/project-devs.git");
    if probe {
        // A pull after it composes `main`'s pin, the key's commit, and keeps
        // it; refused, it moves nothing.
        let (status, answer) = deliver(server, "push", "d-probe", &t3_event(&"1".repeat(40)));
        assert_eq!(status, 202, "{answer}");
        pulls_done(server, token);
        assert!(
            kept_reach(&home, &devs, &leaked),
            "a kept view reaches the key"
        );
    }
    Leaked {
        home,
        store,
        work,
        clean,
        leaked,
        devs,
    }
}

/// GitHub purges the key, and the project follows: `pull --remote --force`,
/// then `merge main`.
fn purge(leaked: &Leaked) {
    let Leaked {
        home,
        store,
        work,
        clean,
        ..
    } = leaked;
    git(home, work, &["reset", "-q", "--hard", clean]);
    std::fs::write(work.join("app.ts"), "KEY=rotated\n").expect("write");
    git(home, work, &["commit", "-q", "-am", "rotate"]);
    git(home, work, &["push", "-q", "--force", "origin", "main"]);
    git(home, store, &["pull", "-q"]);
    newgit(home, store, &["pull", "--remote", "t3code", "--force"]);
    newgit(home, store, &["merge", "main"]);
}

fn listen_of(server: &Server) -> String {
    server
        .url
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_owned()
}

/// The purge on a server whose export thread does not visit the project
/// (`configured`, `env`), then one collection: the key is gone.
fn swept_before_collection(configured: bool, env: &[(&str, &str)]) {
    let (_guard, temp) = tempdir();
    let github = Github::new(&temp);
    let server = start_mirrored(&temp, &github, &no_api());
    let home = temp.join("jack");
    github.for_client(&home);
    let token = login(&server, &home, "jack");
    let leaked = leak(&temp, &github, &server, &token, true);
    let listen = listen_of(&server);
    drop(server);

    // The purge, with nothing collecting yet.
    let mut quiet: Vec<(&str, &str)> = env.to_vec();
    quiet.push(("NEWGIT_SERVE_GC_EVERY_SECONDS", "0"));
    let server = serve_again(&temp, &github, &listen, configured, &quiet);
    purge(&leaked);
    std::thread::sleep(std::time::Duration::from_secs(3));
    drop(server);

    // One collection, at start, with no grace.
    let mut collecting: Vec<(&str, &str)> = env.to_vec();
    collecting.push(("NEWGIT_SERVE_GC_EVERY_SECONDS", "3600"));
    collecting.push(("NEWGIT_SERVE_GC_GRACE_SECONDS", "0"));
    let _server = serve_again(&temp, &github, &listen, configured, &collecting);
    until(
        "the purged commit is still in project-devs.git after a collection",
        90,
        || !has_object(&leaked.devs, &leaked.leaked),
    );
    assert!(!kept_reach(&leaked.home, &leaked.devs, &leaked.leaked));
}

#[test]
fn a_project_left_out_of_the_github_file_is_swept_before_it_is_collected() {
    swept_before_collection(false, &[]);
}

#[test]
fn with_mirrors_off_a_project_is_swept_before_it_is_collected() {
    swept_before_collection(true, &[("NEWGIT_SERVE_MIRRORS", "off")]);
}

#[test]
fn a_pull_that_read_main_before_a_purge_does_not_keep_the_purged_line() {
    let (_guard, temp) = tempdir();
    let github = Github::new(&temp);
    let faults = temp.join("faults");
    let server = start_mirrored_with(
        &temp,
        &github,
        &no_api(),
        &[("NEWGIT_SERVE_FAULT_FILE", faults.as_str())],
    );
    let home = temp.join("jack");
    github.for_client(&home);
    let token = login(&server, &home, "jack");
    // The key landed; what is kept was composed before it (its tips are
    // behind the key, and behind the purge's line too).
    let leaked = leak(&temp, &github, &server, &token, false);
    assert!(!kept_reach(&home, &leaked.devs, &leaked.leaked));
    until("the exports settle", 60, || {
        let now = state(&server, &token);
        now["exports"].as_array().is_some_and(|exports| {
            exports
                .iter()
                .all(|export| export["state"] == "up to date" && export["behind"] == 0)
        })
    });

    // A pull reads `main` (the key's commit is `t3code`'s pin) and is held
    // before it writes what it composes.
    std::fs::write(&faults, "hold-kept-view\n").expect("arm");
    let marker = temp.join("faults.at");
    let (status, answer) = deliver(&server, "push", "d-held", &t3_event(&"1".repeat(40)));
    assert_eq!(status, 202, "{answer}");
    until("the pull reached the hold", 60, || marker.exists());

    // The purge lands, and its export pass sweeps (it keeps what is kept:
    // its tips are behind the new line).
    purge(&leaked);
    std::thread::sleep(std::time::Duration::from_secs(3));

    // Let go, the pull writes its view of the key's commit, reads `main`
    // again, and undoes the write.
    std::fs::write(&faults, "").expect("disarm");
    let done = pulls_done(&server, &token);
    // Refused (it names a commit the mirror lacks); an export reaching the
    // mirror since may have cleared that from `/state`, so only that it
    // never landed is asked.
    let probe = "1".repeat(40);
    assert!(
        done["ended"]
            .as_array()
            .into_iter()
            .flatten()
            .all(|ended| { ended["commit"] != probe.as_str() || ended["outcome"] == "refused" }),
        "{done}"
    );
    assert!(
        !kept_reach(&home, &leaked.devs, &leaked.leaked),
        "a pull that read `main` before the purge kept the purged line"
    );
}
