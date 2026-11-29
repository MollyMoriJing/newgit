//! A mirror's pull brings its commits into the pusher's landing in process
//! (#504 review). The copy stops at whatever object the landing or its
//! store has, reachable or not, and such an object can be collected before
//! the landing ref names the commit, or after a lost attempt drops the
//! ref. Then the landing has the commit and not all of its history, and a
//! copy asked again finds the commit there and writes nothing (`Some(0)`).
//! `repos::bring_into_landing` checks the commit whole once its ref is set,
//! and brings the pack `commit ^<not>…` when it is not.

use camino::Utf8Path;
use newgit_core::objects::{Entry, Objects};
use newgit_serve::readers::Readers;
use newgit_serve::repos::{self, Repo, Store};

mod support;

const BY: &[u8] = b"t <t@example.com> 1 +0000";

/// A commit in `objects` on `parents`, its tree holding `files`.
fn commit(objects: &mut Objects, parents: &[String], files: &[&str]) -> String {
    let entries = files
        .iter()
        .map(|name| Entry {
            mode: b"100644".to_vec(),
            name: name.as_bytes().to_vec(),
            id: objects.make_blob(format!("{name}\n").as_bytes()),
        })
        .collect();
    let tree = objects.make_tree(entries);
    objects.make_commit(&tree, parents, BY, BY, b"", files.join(" ").as_bytes())
}

/// Whether everything `tip` reaches is in the repository at `dir`.
fn whole(dir: &Utf8Path, tip: &str) -> bool {
    std::process::Command::new("git")
        .args([
            "--git-dir",
            dir.as_str(),
            "rev-list",
            "--objects",
            "--quiet",
            tip,
        ])
        .status()
        .expect("git")
        .success()
}

/// A loose object's file in the repository at `dir`.
fn loose(dir: &Utf8Path, id: &str) -> camino::Utf8PathBuf {
    dir.join("objects").join(&id[..2]).join(&id[2..])
}

/// The tracker `t/root` with `main` at `base`; a scratch repository
/// borrowing its store, holding `parent` on `base` and `tip` on `parent`;
/// and the merge's landing for login `mirror`.
struct World {
    scratch: camino::Utf8PathBuf,
    landing: camino::Utf8PathBuf,
    base: String,
    parent: String,
    tip: String,
}

fn world(temp: &Utf8Path) -> World {
    let home = temp.join("home");
    std::fs::create_dir_all(&home).expect("mkdir");
    let root = Repo::new(&home, Store::ProjectDevs, "t/root".into());
    root.create().expect("store");
    let store = root.dir();
    let base = {
        let mut objects = Objects::open(&store).expect("open");
        let base = commit(&mut objects, &[], &["a"]);
        objects.flush().expect("flush");
        base
    };
    support::git(
        &store,
        &["update-ref", &root.full("refs/heads/main"), &base],
    );
    let scratch = temp.join("scratch.git");
    support::git(temp, &["init", "-q", "--bare", scratch.as_str()]);
    std::fs::write(
        scratch.join("objects/info/alternates"),
        format!("{}\n", store.join("objects")),
    )
    .expect("alternates");
    let (parent, tip) = {
        let mut objects = Objects::open(&scratch).expect("open");
        let parent = commit(&mut objects, std::slice::from_ref(&base), &["a", "b"]);
        let tip = commit(
            &mut objects,
            std::slice::from_ref(&parent),
            &["a", "b", "c"],
        );
        objects.flush().expect("flush");
        (parent, tip)
    };
    let landing = root.open_landing("mirror").expect("landing");
    World {
        scratch,
        landing,
        base,
        parent,
        tip,
    }
}

#[test]
fn a_commit_whose_history_was_collected_is_brought_whole_again() {
    let temp = support::tempdir("landing-copy-whole");
    let world = world(&temp);
    let mut scratch = Objects::open(&world.scratch).expect("open");

    // An earlier pull left the parent in the landing, its ref since dropped.
    let mut landing = Objects::open(&world.landing).expect("open");
    landing.set_durable(true);
    landing
        .copy_reachable(&mut scratch, &world.parent)
        .expect("copy")
        .expect("in process");
    // A copy of the tip stops at it: the tip, its tree, and one new blob.
    let copied = landing
        .copy_reachable(&mut scratch, &world.tip)
        .expect("copy")
        .expect("in process");
    assert_eq!(copied, 3, "the copy stopped at the parent the landing had");
    drop(landing);
    // A collection drops the parent, which no ref reached.
    std::fs::remove_file(loose(&world.landing, &world.parent)).expect("collected");
    assert!(
        !whole(&world.landing, &world.tip),
        "the tip's history is gone"
    );
    // A copy asked again finds the tip, and writes nothing.
    let mut landing = Objects::open(&world.landing).expect("open");
    assert_eq!(
        landing
            .copy_reachable(&mut scratch, &world.tip)
            .expect("copy"),
        Some(0)
    );
    drop(landing);

    // Bringing it in checks it whole, and brings the pack when it is not.
    repos::bring_into_landing(
        &world.scratch,
        &mut scratch,
        &mut Readers::new(),
        &world.landing,
        &world.tip,
        std::slice::from_ref(&world.base),
    )
    .expect("brought in");
    assert!(whole(&world.landing, &world.tip), "the tip is whole again");
    assert_eq!(
        support::git(
            &world.landing,
            &["rev-parse", &format!("refs/newgit/landing/{}", world.tip)]
        ),
        world.tip,
        "at its landing ref"
    );
    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn a_commit_brought_whole_is_copied_in_process() {
    let temp = support::tempdir("landing-copy-in-process");
    let world = world(&temp);
    let mut scratch = Objects::open(&world.scratch).expect("open");
    repos::bring_into_landing(
        &world.scratch,
        &mut scratch,
        &mut Readers::new(),
        &world.landing,
        &world.tip,
        std::slice::from_ref(&world.base),
    )
    .expect("brought in");
    assert!(whole(&world.landing, &world.tip));
    // In process: loose objects, no pack.
    assert!(loose(&world.landing, &world.tip).exists());
    assert!(loose(&world.landing, &world.parent).exists());
    let packs = std::fs::read_dir(world.landing.join("objects/pack"))
        .map(|read| read.count())
        .unwrap_or(0);
    assert_eq!(packs, 0, "no pack was indexed");
    let _ = std::fs::remove_dir_all(&temp);
}
