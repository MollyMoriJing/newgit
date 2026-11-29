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

//!
//! A short-lived command also [`reads::answer_reads`]: what it asks Git
//! about objects and refs goes to one long-lived `git cat-file` per
//! repository, and a read it repeats with nothing written in between gets
//! the answer Git gave the first time (see [`reads`]). That is why every
//! Git comes from here as a [`GitCommand`]: each one that is not a read is
//! counted as a write, and a write is what makes an earlier answer old.

pub mod reads;

use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

static DEFERRING: AtomicBool = AtomicBool::new(false);

/// Where a Git that would have run auto-maintenance ran, since
/// [`defer_auto_maintenance`]: each the arguments that name the repo.
static DEFERRED: Mutex<BTreeSet<Vec<String>>> = Mutex::new(BTreeSet::new());

/// `git`, with its messages in the C locale.
pub fn command() -> GitCommand {
    let mut command = Command::new("git");
    command.env("LC_ALL", "C").env_remove("LANGUAGE");
    if DEFERRING.load(Ordering::Relaxed) {
        command.args(["-c", "maintenance.auto=false"]);
    }
    GitCommand {
        command,
        plain: true,
        streams: false,
    }
}

thread_local! {
    static STARTED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn started() {
    STARTED.with(|count| count.set(count.get() + 1));
}

/// How many Git processes this thread has started through [`command`]:
/// what a read [`reads`] answered did not start one.
pub fn started_here() -> u64 {
    STARTED.with(std::cell::Cell::get)
}

/// A Git about to start: [`Command`]'s builder, with every way of starting
/// it going through [`reads`], which answers what it can and counts the
/// rest as writes.
#[derive(Debug)]
pub struct GitCommand {
    command: Command,
    /// No environment or working directory of its own: a read run like
    /// this one asks what the same read asked before asked.
    plain: bool,
    /// Its stdout or stderr set to go somewhere: what Git prints goes there,
    /// so it is run, not answered.
    streams: bool,
}

impl GitCommand {
    pub fn arg<S: AsRef<OsStr>>(&mut self, arg: S) -> &mut Self {
        self.command.arg(arg);
        self
    }

    pub fn args<I, S>(&mut self, args: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        self.command.args(args);
        self
    }

    pub fn env<K: AsRef<OsStr>, V: AsRef<OsStr>>(&mut self, key: K, value: V) -> &mut Self {
        self.plain = false;
        self.command.env(key, value);
        self
    }

    pub fn envs<I, K, V>(&mut self, vars: I) -> &mut Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: AsRef<OsStr>,
        V: AsRef<OsStr>,
    {
        for (key, value) in vars {
            self.env(key, value);
        }
        self
    }

    pub fn env_remove<K: AsRef<OsStr>>(&mut self, key: K) -> &mut Self {
        self.plain = false;
        self.command.env_remove(key);
        self
    }

    pub fn current_dir<P: AsRef<std::path::Path>>(&mut self, dir: P) -> &mut Self {
        self.plain = false;
        self.command.current_dir(dir);
        self
    }

    pub fn stdin<T: Into<Stdio>>(&mut self, cfg: T) -> &mut Self {
        self.command.stdin(cfg);
        self
    }

    pub fn stdout<T: Into<Stdio>>(&mut self, cfg: T) -> &mut Self {
        self.streams = true;
        self.command.stdout(cfg);
        self
    }

    pub fn stderr<T: Into<Stdio>>(&mut self, cfg: T) -> &mut Self {
        self.streams = true;
        self.command.stderr(cfg);
        self
    }

    /// The arguments after `git`, as given.
    pub fn arguments(&self) -> Vec<String> {
        self.command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    /// Run it to the end, as [`Command::output`]; a read [`reads`] can
    /// answer is answered without starting Git.
    pub fn output(&mut self) -> std::io::Result<Output> {
        if let Some(answer) = self.answered() {
            return answer;
        }
        let _writing = reads::Writing::begin(&self.arguments());
        started();
        self.command.output()
    }

    /// What [`Self::output`] would answer without starting Git, if it would
    /// (or what Git said, for a read [`reads`] runs to keep the answer).
    fn answered(&mut self) -> Option<std::io::Result<Output>> {
        if !self.plain || self.streams {
            return None;
        }
        let arguments = self.arguments();
        let command = &mut self.command;
        reads::answer(&arguments, &mut || {
            started();
            command.output()
        })
    }

    /// Run it to the end with its output where the caller set it, as
    /// [`Command::status`].
    pub fn status(&mut self) -> std::io::Result<ExitStatus> {
        let _writing = reads::Writing::begin(&self.arguments());
        started();
        self.command.status()
    }

    /// Start it, as [`Command::spawn`]. A write counts as under way until
    /// the child is waited for or dropped.
    pub fn spawn(&mut self) -> std::io::Result<GitChild> {
        let writing = reads::Writing::begin(&self.arguments());
        started();
        let child = self.command.spawn()?;
        Ok(GitChild {
            child,
            _writing: writing,
        })
    }

    /// The plain [`Command`], for a caller that runs it some other way
    /// (`newgit serve`'s async Git). Nothing it then does is seen here, so
    /// from now on this process keeps no answers ([`reads::stop`]).
    pub fn into_std(self) -> Command {
        reads::stop();
        self.command
    }
}

/// A Git started with [`GitCommand::spawn`]: a [`Child`] (its pipes, its
/// id, `kill`, `try_wait` all as usual), whose write, if it is one, ends
/// when it is waited for or dropped.
#[derive(Debug)]
pub struct GitChild {
    child: Child,
    _writing: Option<reads::Writing>,
}

impl GitChild {
    pub fn wait(&mut self) -> std::io::Result<ExitStatus> {
        let status = self.child.wait();
        self._writing = None;
        status
    }

    pub fn wait_with_output(self) -> std::io::Result<Output> {
        self.child.wait_with_output()
    }
}

impl std::ops::Deref for GitChild {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.child
    }
}

impl std::ops::DerefMut for GitChild {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.child
    }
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
    // Each long-lived `cat-file` goes first: maintenance may repack what
    // they hold open.
    reads::finish();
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
