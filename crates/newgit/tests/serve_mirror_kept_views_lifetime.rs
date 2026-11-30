// How long a kept mirror view lives (docs/design/serve.md, decision 11,
// *What a pull or an export costs*). A kept view keeps alive what it
// reaches in its store, and a store serves any object it holds by id to
// anyone who reads any repository in it, so a kept view must not outlive
// the situation it was kept for:
//
// - its tracker narrowing out of the store removes it there, and what only
//   it reached goes at the next collection;
// - a purge of its tracker's line (`pull --remote --force`, then `merge
//   main`) removes it by the export pass after that landing;
// - a target's readable set changing removes the old set's view.
//
// And a kept root whose view is gone (collected) is composed again, not a
// pull that fails until `main` moves.

include!("support/serve.rs");
include!("support/serve_mirror.rs");

/// The kept views' refs in the store at `dir`, with their state commits.
fn kept_in(home: &Utf8Path, dir: &Utf8Path) -> Vec<(String, String)> {
    git(
        home,
        dir,
        &[
            "--git-dir",
            dir.as_str(),
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/newgit/views/",
        ],
    )
    .lines()
    .filter_map(|line| line.split_once(' '))
    .map(|(reference, object)| (reference.to_owned(), object.to_owned()))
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
    args.extend(kept.iter().map(|(_, state)| state.as_str()));
    git(home, dir, &args).lines().any(|line| line == commit)
}

fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    while !done() {
        assert!(std::time::Instant::now() < deadline, "{what}");
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// A project mirrored as `mirrored_project` makes it, with `t3code` also a
/// target of its own (`jack/t3code`), `t3code`'s definition rewritten by
/// `edit` first. Its mirror's clone.
fn rooted_target(
    temp: &Utf8Path,
    home: &Utf8Path,
    store: &Utf8Path,
    t3: &Utf8Path,
    edit: impl Fn(String) -> String,
) -> Utf8PathBuf {
    set_definition_export(
        store,
        "t3code",
        Some("{ url = \"github.com/jack/t3code\", name = \"t3code\" }"),
    );
    let definition = store.join(".newgit/trackers/t3code.toml");
    let text = std::fs::read_to_string(&definition).expect("t3code.toml");
    std::fs::write(&definition, edit(text)).expect("write t3code.toml");
    git(
        home,
        store,
        &["commit", "-q", "-am", "t3code exports on its own"],
    );
    newgit(home, store, &["merge", "main"]);
    mirror_main_until(t3, |tip| !tip.is_empty());
    mirror_clone(home, temp, t3, "t3-work")
}

/// A commit on t3code's mirror changing `app.ts`, delivered (`delivery`),
/// and how its pull ended.
fn upstream(
    server: &Server,
    token: &str,
    home: &Utf8Path,
    work: &Utf8Path,
    text: &str,
    delivery: &str,
) -> String {
    git(home, work, &["pull", "-q", "--ff-only", "origin", "main"]);
    std::fs::write(work.join("app.ts"), text).expect("write");
    git(home, work, &["commit", "-q", "-am", "upstream change"]);
    git(home, work, &["push", "-q", "origin", "main"]);
    let pushed = git(home, work, &["rev-parse", "HEAD"]);
    let (status, answer) = deliver(server, "push", delivery, &t3_event(&pushed));
    assert_eq!(status, 202, "{answer}");
    let done = pulls_done(server, token);
    assert_eq!(last_ended(&done)["commit"], pushed.as_str(), "{done}");
    assert_eq!(last_ended(&done)["outcome"], "landed", "{done}");
    pushed
}

fn t3_event(commit: &str) -> String {
    serde_json::json!({
        "ref": "refs/heads/main", "after": commit, "deleted": false,
        "repository": { "full_name": "jack/t3code" }, "pusher": { "name": "jack" },
    })
    .to_string()
}

/// An event naming `commit`, which the mirror does not have: its pull
/// composes `main`'s pin (its views come first) and is refused, so `main`
/// does not move. How it ended.
///
/// Exports are held before they say a refusal is over (`hold-export-over`)
/// while it is read: an export finishing after the pull would otherwise
/// clear the refusal from `/state` before this sees it.
fn probe(server: &Server, token: &str, commit: &str, delivery: &str) -> Value {
    struct Held(Utf8PathBuf);
    impl Drop for Held {
        fn drop(&mut self) {
            let _ = std::fs::write(&self.0, "");
        }
    }
    let faults = faults_of(server);
    std::fs::write(&faults, "hold-export-over\n").expect("arm");
    let _held = Held(faults);
    let (status, answer) = deliver(server, "push", delivery, &t3_event(commit));
    assert_eq!(status, 202, "{answer}");
    let done = pulls_done(server, token);
    let ended = last_ended(&done);
    assert_eq!(ended["commit"], commit, "{done}");
    ended
}

/// The fault file the server in [`setup`] was started with.
fn faults_of(server: &Server) -> Utf8PathBuf {
    server
        .data
        .parent()
        .expect("the server's data is in its temp")
        .join("faults")
}

fn setup(temp: &Utf8Path) -> (Github, Server, Utf8PathBuf, String, Utf8PathBuf) {
    let github = Github::new(temp);
    let faults = temp.join("faults");
    std::fs::write(&faults, "").expect("faults");
    let server = start_mirrored_with(
        temp,
        &github,
        &no_api(),
        &[("NEWGIT_SERVE_FAULT_FILE", faults.as_str())],
    );
    let home = temp.join("jack");
    github.for_client(&home);
    let token = login(&server, &home, "jack");
    let store = mirrored_project(temp, &home, &server);
    (github, server, home, token, store)
}

#[test]
fn narrowing_its_tracker_removes_the_kept_view_from_the_store_it_left() {
    let (_guard, temp) = tempdir();
    let (github, server, home, token, store) = setup(&temp);
    let mirror = github.repo("jack/mirror");
    let t3 = github.repo("jack/t3code");
    mirror_main_until(&mirror, |tip| !tip.is_empty());
    let stores = temp.join("serve/homes/jack/store/stores");
    let public = stores.join("public.git");

    // `t3code` is public, so the pull's view of it is kept in `public`.
    let work = rooted_target(&temp, &home, &store, &t3, |text| {
        text.replace("audience = \"project-devs\"", "audience = \"public\"")
    });
    let pushed = upstream(
        &server,
        &token,
        &home,
        &work,
        "export const upstream = 1\n",
        "d-1",
    );
    // A pull after it, so the kept view reaches what landed.
    probe(&server, &token, &"1".repeat(40), "d-probe");
    assert!(
        kept_in(&home, &public)
            .iter()
            .any(|(reference, _)| reference.starts_with("refs/newgit/views/t3code/")),
        "the pull's view of a public t3code is kept in public: {:?}",
        kept_in(&home, &public)
    );
    assert!(kept_reach(&home, &public, &pushed));

    // Narrowed to the members: it moves out of `public`, and so does every
    // kept view that reads it.
    let definition = store.join(".newgit/trackers/t3code.toml");
    let text = std::fs::read_to_string(&definition).expect("t3code.toml");
    std::fs::write(
        &definition,
        text.replace("audience = \"public\"", "audience = \"project-devs\""),
    )
    .expect("write");
    git(&home, &store, &["commit", "-q", "-am", "t3code is ours"]);
    newgit(&home, &store, &["merge", "main"]);
    until("t3code's kept view left public", || {
        kept_in(&home, &public).is_empty()
    });

    // And what only it reached there goes at the next collection.
    git(
        &home,
        &public,
        &[
            "--git-dir",
            public.as_str(),
            // As the server's collection does, with no grace.
            "-c",
            "gc.reflogExpire=now",
            "-c",
            "gc.reflogExpireUnreachable=now",
            "gc",
            "--quiet",
            "--prune=now",
        ],
    );
    assert!(
        !has_object(&public, &pushed),
        "{pushed} is still in public.git, fetchable by id"
    );
}

#[test]
fn a_purge_leaves_nothing_of_the_purged_line_kept() {
    let (_guard, temp) = tempdir();
    let (github, server, home, token, store) = setup(&temp);
    let mirror = github.repo("jack/mirror");
    let t3 = github.repo("jack/t3code");
    mirror_main_until(&mirror, |tip| !tip.is_empty());
    let devs = temp.join("serve/homes/jack/store/stores/project-devs.git");
    let work = rooted_target(&temp, &home, &store, &t3, |text| text);
    let clean = git(&home, &work, &["rev-parse", "HEAD"]);

    // A key lands from the mirror, and a kept view comes to reach it.
    let leaked = upstream(&server, &token, &home, &work, "KEY=sk-live\n", "d-key");
    probe(&server, &token, &"1".repeat(40), "d-probe");
    assert!(
        kept_reach(&home, &devs, &leaked),
        "the kept view reaches it"
    );

    // GitHub purges it, and the project follows: `pull --remote --force`,
    // then `merge main`.
    git(&home, &work, &["reset", "-q", "--hard", &clean]);
    std::fs::write(work.join("app.ts"), "KEY=rotated\n").expect("write");
    git(&home, &work, &["commit", "-q", "-am", "rotate"]);
    git(&home, &work, &["push", "-q", "--force", "origin", "main"]);
    // What landed from the mirror, here first, as a member's root has it.
    git(&home, &store, &["pull", "-q"]);
    newgit(&home, &store, &["pull", "--remote", "t3code", "--force"]);
    newgit(&home, &store, &["merge", "main"]);

    // That landing's export pass removes what reached the old line.
    until("a kept view still reaches the purged commit", || {
        !kept_reach(&home, &devs, &leaked)
    });
}

#[test]
fn a_changed_readable_set_removes_the_old_sets_kept_view() {
    let (_guard, temp) = tempdir();
    let (github, server, home, token, store) = setup(&temp);
    let mirror = github.repo("jack/mirror");
    mirror_main_until(&mirror, |tip| !tip.is_empty());
    let devs = temp.join("serve/homes/jack/store/stores/project-devs.git");
    let checked = |home: &Utf8Path| -> Vec<String> {
        kept_in(home, &devs)
            .into_iter()
            .map(|(reference, _)| reference)
            .filter(|reference| reference.starts_with("refs/newgit/views/root/checked/"))
            .collect()
    };
    // The project mirror's export (it withholds t3code) is kept.
    until("the mirror's export is kept", || !checked(&home).is_empty());
    let before = checked(&home);
    assert_eq!(before.len(), 1, "{before:?}");
    let _ = state(&server, &token);

    // `serve` stops shipping: another set, and the old one's view goes.
    set_definition_export(&store, "serve", None);
    git(&home, &store, &["commit", "-q", "-am", "serve stays here"]);
    newgit(&home, &store, &["merge", "main"]);
    until("the old set's kept view went", || {
        let now = checked(&home);
        !now.is_empty() && !now.contains(&before[0])
    });
    assert_eq!(checked(&home).len(), 1, "{:?}", checked(&home));
}

#[test]
fn a_kept_root_whose_view_is_gone_is_composed_again() {
    let (_guard, temp) = tempdir();
    let (github, server, home, token, store) = setup(&temp);
    let mirror = github.repo("jack/mirror");
    let t3 = github.repo("jack/t3code");
    mirror_main_until(&mirror, |tip| !tip.is_empty());
    let devs = temp.join("serve/homes/jack/store/stores/project-devs.git");
    let work = rooted_target(&temp, &home, &store, &t3, |text| text);
    upstream(
        &server,
        &token,
        &home,
        &work,
        "export const upstream = 1\n",
        "d-1",
    );
    // A pull after it composes `main`'s pin, which becomes a tip.
    let first = probe(&server, &token, &"1".repeat(40), "d-2");
    assert_eq!(first["outcome"], "refused", "{first}");

    // The pin's entry goes from the kept view, as if its view had been
    // collected: it is still a tip, so a walk from the tips holds nothing.
    let pin = git(
        &home,
        &devs,
        &[
            "--git-dir",
            devs.as_str(),
            "rev-parse",
            "refs/namespaces/t/refs/namespaces/t3code/refs/heads/main",
        ],
    );
    let (reference, state) = kept_in(&home, &devs)
        .into_iter()
        .find(|(reference, _)| reference.starts_with("refs/newgit/views/t3code/trusted/"))
        .expect("the pull's view is kept");
    let tips = git(
        &home,
        &devs,
        &[
            "--git-dir",
            devs.as_str(),
            "cat-file",
            "blob",
            &format!("{state}:tips"),
        ],
    );
    assert!(tips.lines().any(|tip| tip == pin), "{pin} in {tips}");
    let index = temp.join("kept-index");
    let plumbing = |args: &[&str]| -> String {
        let output = std::process::Command::new("git")
            .args(["--git-dir", devs.as_str()])
            .args(args)
            .env("GIT_INDEX_FILE", index.as_str())
            .env("GIT_WORK_TREE", temp.as_str())
            .output()
            .expect("git");
        assert!(output.status.success(), "{args:?}: {output:?}");
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    };
    plumbing(&["read-tree", &format!("{state}^{{tree}}")]);
    let entry = format!("map/{}/{}/{}", &pin[..2], &pin[2..4], &pin[4..]);
    plumbing(&["update-index", "--force-remove", &entry]);
    let tree = plumbing(&["write-tree"]);
    let parent = plumbing(&["rev-parse", &format!("{state}^")]);
    let made = plumbing(&["commit-tree", &tree, "-p", &parent, "-m", "kept view"]);
    plumbing(&["update-ref", &reference, &made, &state]);

    // The next pull asks for it again, and composes it again: refused for
    // its own reason, not failing on what was kept.
    let second = probe(&server, &token, &"2".repeat(40), "d-3");
    assert_eq!(second["outcome"], "refused", "{second}");
    assert!(
        second["why"]
            .as_str()
            .is_some_and(|why| why.contains("no longer holds")),
        "{second}"
    );
}
