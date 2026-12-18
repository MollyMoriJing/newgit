//! A push of a large history goes in steps, one `git push` each, for longer
//! than one credential lasts: newgit.dev's write passwords last fifteen
//! minutes, and t3code's sync with its upstream took longer than that to send,
//! so every attempt was refused part way (`Invalid or expired token`). The
//! credential is asked for again before each `git push`, and renewed once it
//! is about to lapse.
//!
//! New tests live in their own file per AGENTS.md's "Working in parallel".

use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use camino::{Utf8Path, Utf8PathBuf};
use newgit_core::remote::{RENEW_BEFORE, RenewedCredential, RepoCredential};
use newgit_core::source::{GitSource, PushAuth};

fn git(dir: &Utf8Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir.as_str())
        .args(args)
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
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
    let dir = tempfile::tempdir().expect("tempdir");
    let path =
        Utf8PathBuf::from_path_buf(dir.path().canonicalize().expect("canonicalize")).expect("utf8");
    (dir, path)
}

/// A bare remote that refuses a push bringing more than ten new commits, in
/// Artifacts' words, and counts every push it is sent in `pushes`.
fn limited_remote(temp: &Utf8Path) -> (Utf8PathBuf, Utf8PathBuf) {
    let remote = temp.join("remote.git");
    let pushes = temp.join("pushes");
    git(
        temp,
        &["init", "-q", "--bare", "-b", "main", remote.as_str()],
    );
    let hook = remote.join("hooks/pre-receive");
    std::fs::write(
        &hook,
        format!(
            "#!/bin/sh\n\
             echo push >> '{pushes}'\n\
             while read old new ref; do\n\
               [ \"$new\" = 0000000000000000000000000000000000000000 ] && continue\n\
               count=$(git rev-list \"$new\" --not --all | wc -l)\n\
               if [ \"$count\" -gt 10 ]; then\n\
                 echo \"error: remote unpack failed: artifacts_git_receive_pack_request_too_large: push is 40.0 MiB, limit is 10.0 MiB\" >&2\n\
                 exit 1\n\
               fi\n\
             done\n"
        ),
    )
    .expect("write hook");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    (remote, pushes)
}

fn history(temp: &Utf8Path) -> (Utf8PathBuf, String) {
    let repo = temp.join("local");
    std::fs::create_dir_all(&repo).expect("mkdir");
    git(&repo, &["init", "-q", "-b", "main"]);
    for n in 0..40 {
        std::fs::write(repo.join(format!("file{n}.txt")), format!("{n}\n")).expect("write");
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "-m", &format!("commit {n}")]);
    }
    let tip = git(&repo, &["rev-parse", "HEAD"]);
    (repo, tip)
}

fn expiring_in(seconds: i64, password: &str) -> RepoCredential {
    RepoCredential {
        repo: Some("o.p.i.feature.t3code".to_owned()),
        remote: None,
        username: "x".to_owned(),
        password: password.to_owned(),
        expires_at: (chrono::Utc::now() + chrono::Duration::seconds(seconds)).to_rfc3339(),
        capped: None,
    }
}

#[test]
fn a_stepped_push_renews_a_lapsing_credential_before_each_push() {
    let (_guard, temp) = tempdir();
    let (remote, pushes) = limited_remote(&temp);
    let (repo, tip) = history(&temp);

    // Every credential handed out is a minute from lapsing: each push asks
    // for a new one first.
    let renewed = AtomicUsize::new(0);
    let auth = RenewedCredential::new(expiring_in(60, "p0"), || {
        let n = renewed.fetch_add(1, Ordering::SeqCst) + 1;
        Ok(expiring_in(60, &format!("p{n}")))
    });
    GitSource::push_refs(
        &["-C", repo.as_str()],
        remote.as_str(),
        &["+refs/heads/main:refs/heads/main".to_owned()],
        &auth,
    )
    .expect("pushed in steps");

    assert_eq!(git(&remote, &["rev-parse", "refs/heads/main"]), tip);
    let sent = std::fs::read_to_string(&pushes)
        .expect("pushes")
        .lines()
        .count();
    assert!(sent > 2, "it went in steps: {sent} pushes");
    assert_eq!(
        renewed.load(Ordering::SeqCst),
        sent,
        "a credential renewed before each push"
    );
}

#[test]
fn a_credential_with_time_left_is_kept() {
    let renewed = AtomicUsize::new(0);
    let auth = RenewedCredential::new(expiring_in(15 * 60, "kept"), || {
        renewed.fetch_add(1, Ordering::SeqCst);
        Ok(expiring_in(15 * 60, "new"))
    });
    let first = auth.header().expect("header");
    let second = auth.header().expect("header");
    assert_eq!(first, second);
    assert_eq!(renewed.load(Ordering::SeqCst), 0);

    // Within `RENEW_BEFORE` of lapsing, it is asked for once, and the new one
    // is kept after that.
    let lapsing = RENEW_BEFORE.as_secs() as i64 - 30;
    let auth = RenewedCredential::new(expiring_in(lapsing, "old"), || {
        renewed.fetch_add(1, Ordering::SeqCst);
        Ok(expiring_in(15 * 60, "new"))
    });
    let fresh = auth.header().expect("header");
    assert_ne!(fresh, first);
    assert_eq!(auth.header().expect("header"), fresh);
    assert_eq!(renewed.load(Ordering::SeqCst), 1);
}
