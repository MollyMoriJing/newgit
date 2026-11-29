//! The one way newgit starts Git: [`command`].
//!
//! newgit decides what Git did partly from its messages: a lost race for a
//! ref is `not updating` or `cannot lock ref` on stderr, a fetch that met
//! another Git's repack is `shallow file has changed since we read it`. Git
//! translates those into the developer's language, so under a German or
//! Japanese locale the match never fires and a retry that should run fails
//! instead. Every Git newgit runs for itself runs in the C locale, so its
//! messages are the ones the code matches.
//!
//! `LC_ALL=C`, not `C.UTF-8` or `LC_MESSAGES=C`:
//!
//! - `LC_MESSAGES=C` loses to a developer's own `LC_ALL`, which outranks it.
//! - GNU gettext ignores `LANGUAGE` only when the message locale is exactly
//!   `C` or `POSIX`, so under `C.UTF-8` a developer's `LANGUAGE=de` would
//!   still translate. `LANGUAGE` is removed as well, for any gettext that
//!   reads it regardless.
//! - Git handles bytes the same in any locale: paths, commit messages and
//!   names are stored as given (`i18n.commitEncoding` defaults to UTF-8, not
//!   to the locale), `core.quotePath` quotes the same, refs sort by byte,
//!   and dates are formatted by Git, not `strftime`. Hooks Git runs inherit
//!   the C locale; newgit's own Git is plumbing, and Python, the usual hook
//!   language, coerces the C locale to UTF-8 (PEP 538).
//!
//! The Git a developer reads directly (`newgit log`, the `receive-pack` a
//! `git push` reaches) keeps their locale. Each such call says
//! `// git-locale:` above it, and `tests/git_command_sweep.rs` refuses any
//! other Git that does not come from here.

//!
//! Git runs `git maintenance run --auto` after every fetch and commit, and
//! a push fetches into the project repo eight times. A short-lived newgit
//! command [`defer_auto_maintenance`]s instead: its Git skips that, and
//! [`run_deferred_maintenance`] runs it once in each repo it fetched or
//! committed into, as the command ends (#325). Anything the command did
//! not get to (it exited early) is the next one's to do: `--auto` decides
//! from what is in the repo, not from what the last command did.

use std::collections::BTreeSet;
use std::process::Command;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

static DEFERRING: AtomicBool = AtomicBool::new(false);

/// Where a Git that would have run auto-maintenance ran, since
/// [`defer_auto_maintenance`]: each the arguments that name the repo.
static DEFERRED: Mutex<BTreeSet<Vec<String>>> = Mutex::new(BTreeSet::new());

/// `git`, with its messages in the C locale.
pub fn command() -> Command {
    let mut command = Command::new("git");
    command.env("LC_ALL", "C").env_remove("LANGUAGE");
    if DEFERRING.load(Ordering::Relaxed) {
        command.args(["-c", "maintenance.auto=false"]);
    }
    command
}

/// From now on in this process, Git's auto-maintenance waits for
/// [`run_deferred_maintenance`].
pub fn defer_auto_maintenance() {
    DEFERRING.store(true, Ordering::Relaxed);
}

/// Note that Git `args` (as given after `git`) may have been one to run
/// auto-maintenance: a fetch, a commit or a merge, in the repo `-C` or
/// `--git-dir` names.
pub fn note_maintenance(args: &[&str]) {
    if !DEFERRING.load(Ordering::Relaxed) {
        return;
    }
    let mut location: Vec<String> = Vec::new();
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match *arg {
            "-C" => {
                let Some(dir) = rest.next() else { return };
                location = vec!["-C".to_owned(), (*dir).to_owned()];
            }
            "-c" => {
                rest.next();
            }
            "fetch" | "commit" | "merge" | "pull" => break,
            flag if flag.starts_with("--git-dir=") => location = vec![flag.to_owned()],
            flag if flag.starts_with('-') => {}
            _ => return,
        }
    }
    if location.is_empty() {
        return;
    }
    if let Ok(mut deferred) = DEFERRED.lock() {
        deferred.insert(location);
    }
}

/// Run the auto-maintenance deferred since [`defer_auto_maintenance`], once
/// in each repo, detached as Git detaches its own. A repo gone since (a
/// scratch repo, removed) is passed over.
pub fn run_deferred_maintenance() {
    let deferred = match DEFERRED.lock() {
        Ok(mut deferred) => std::mem::take(&mut *deferred),
        Err(_) => return,
    };
    for location in deferred {
        let mut maintenance = Command::new("git");
        maintenance
            .env("LC_ALL", "C")
            .env_remove("LANGUAGE")
            .args(&location)
            .args(["maintenance", "run", "--auto", "--quiet", "--detach"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let _ = maintenance.status();
    }
}
