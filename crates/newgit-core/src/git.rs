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
/// `--git-dir` names. Not one that opted out of it (`--no-auto-maintenance`,
/// or `-c maintenance.auto=false`): a stepped fetch skips it so a repack does
/// not rewrite `shallow` under the next band (#432), and a pass at the end
/// would be that repack, after it.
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
                if rest
                    .next()
                    .is_some_and(|config| config.eq_ignore_ascii_case("maintenance.auto=false"))
                {
                    return;
                }
            }
            "fetch" | "commit" | "merge" | "pull" => break,
            flag if flag.starts_with("--git-dir=") => location = vec![flag.to_owned()],
            flag if flag.starts_with('-') => {}
            _ => return,
        }
    }
    if location.is_empty() || rest.any(|arg| *arg == "--no-auto-maintenance") {
        return;
    }
    if let Ok(mut deferred) = DEFERRED.lock() {
        deferred.insert(location);
    }
}

/// The `git maintenance` runs [`run_deferred_maintenance`] would start, by
/// their arguments after `git`, taking what was deferred: one per repo
/// noted, as that repo's configuration has Git run its own. None where
/// `maintenance.auto` is false; in the foreground where
/// `maintenance.autoDetach` (or, unset, `gc.autoDetach`) is false.
pub fn deferred_maintenance() -> Vec<Vec<String>> {
    let deferred = match DEFERRED.lock() {
        Ok(mut deferred) => std::mem::take(&mut *deferred),
        Err(_) => return Vec::new(),
    };
    let mut runs = Vec::new();
    for location in deferred {
        // Read as the developer's Git reads it: without the
        // `maintenance.auto=false` newgit's own Git carries.
        let config = raw()
            .args(&location)
            .args([
                "config",
                "--type=bool",
                "--get-regexp",
                r"^(maintenance\.auto|maintenance\.autodetach|gc\.autodetach)$",
            ])
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .output();
        let Ok(config) = config else { continue };
        let mut auto = true;
        let mut detach: Option<bool> = None;
        let mut gc_detach: Option<bool> = None;
        // The last of each wins, as Git reads it.
        for line in String::from_utf8_lossy(&config.stdout).lines() {
            let Some((key, value)) = line.split_once(' ') else {
                continue;
            };
            let value = value.trim() == "true";
            match key {
                "maintenance.auto" => auto = value,
                "maintenance.autodetach" => detach = Some(value),
                "gc.autodetach" => gc_detach = Some(value),
                _ => {}
            }
        }
        if !auto {
            continue;
        }
        let mut run = location.clone();
        run.extend(["maintenance", "run", "--auto", "--quiet"].map(ToOwned::to_owned));
        if detach.or(gc_detach).unwrap_or(true) {
            run.push("--detach".to_owned());
        }
        runs.push(run);
    }
    runs
}

/// Run the auto-maintenance deferred since [`defer_auto_maintenance`]
/// ([`deferred_maintenance`]). A Git older than 2.47 has no `--detach` for
/// `maintenance run` and refuses it as a usage error; it ran its own in the
/// foreground, so this does too. A repo gone since (a scratch repo,
/// removed) is passed over.
pub fn run_deferred_maintenance() {
    for run in deferred_maintenance() {
        let status = |args: &[String]| {
            raw()
                .args(args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
        };
        let detached = run.last().is_some_and(|arg| arg == "--detach");
        if let Ok(done) = status(&run)
            && detached
            && done.code() == Some(USAGE_ERROR)
        {
            let _ = status(&run[..run.len() - 1]);
        }
    }
}

/// The exit code Git gives an option it does not know.
const USAGE_ERROR: i32 = 129;

/// `git` in the C locale, without what [`command`] adds for newgit's own.
fn raw() -> Command {
    let mut command = Command::new("git");
    command.env("LC_ALL", "C").env_remove("LANGUAGE");
    command
}
