//! Reads without a Git process each, for a short-lived command.
//!
//! A push, a merge, or a `spawn --from-checkpoint` asked Git a hundred small
//! questions one process at a time: `rev-parse --verify <ref>^{commit}`,
//! `cat-file -e`, `merge-base --is-ancestor`, the same `for-each-ref` or
//! `config --get` again a few steps later. On macOS starting the process is
//! most of what each one costs. Once [`answer_reads`] is called (`main` does
//! it for every command that ends in seconds), [`super::GitCommand::output`]
//! answers these here:
//!
//! - **Asking Git through a long-lived `git cat-file --batch-command`**, one
//!   per repository: `rev-parse [--verify] [-q] <name>`, `cat-file -e/-t/-s
//!   <name>`, `cat-file <kind> <name>`, and every object [`crate::objects`]
//!   reads. That `cat-file` resolves each name when asked, against the refs
//!   and objects on disk then, as a new Git would: a loose ref is read from
//!   its file each time, `packed-refs` is reread when it changed, and an
//!   object it cannot find has it scan the pack directory again. What it
//!   reads once, when it starts, it never reads again: config, the index,
//!   `objects/info/alternates`, and the packs it has open, which stay
//!   readable after any process deletes them. So names that read the index
//!   (`:path`) or config (`@{upstream}`) are left to a new Git; the
//!   `cat-file` watches the repository's `objects/pack` ([`Packs`]) and is
//!   started again once a pack it could have open is gone, whoever removed
//!   it (a `gc` newgit ran, one a hook ran, another process's); and it is
//!   started again after newgit writes alternates itself
//!   ([`wrote_outside_git`]).
//! - **The answer Git gave last time**, for a read repeated with no write in
//!   between: `for-each-ref`, `show-ref`, `config --get…`, `rev-list` and
//!   the `rev-parse` forms the `cat-file` does not answer. Every Git newgit
//!   starts that is not on the list of reads ([`is_read`]) is a write, from
//!   the moment it starts until it ends ([`Writing`]), and so is every loose
//!   object [`crate::objects`] puts in place itself ([`writing_objects`])
//!   and every hook or check newgit waits for ([`foreign`]). A write
//!   makes every kept answer old, in every repository: a push to a local
//!   path writes another repository's refs, and a hook can run anything. An
//!   answer is kept only when no write ran while it was asked. Taking a
//!   lock another process also takes ([`lock_taken`]) makes every kept
//!   answer old as well: what that process wrote under it is read after.
//!   Once newgit leaves a process running ([`lingering`]), nothing is
//!   answered here for the rest of the command.
//! - **Answers that cannot change**: `merge-base` and `merge-base
//!   --is-ancestor` of two commit ids, answered only while the repository
//!   has both as commits (a commit's parents are part of its id; Git peels
//!   a tag's id; only a shallow repository's cut can move, so those are
//!   asked each time), and where a repository keeps things (`rev-parse
//!   --git-path`, `--show-object-format`), kept while the directory is the
//!   same one.
//!
//! What another process does to a repository while this one runs:
//!
//! - Refs and objects it adds are seen by every read the `cat-file`
//!   answers, and by every read not kept.
//! - Objects it deletes are read as gone: a pack it removes restarts the
//!   `cat-file` and drops what was read from packs, and an object read
//!   while loose is checked to be on disk still. Objects borrowed through
//!   alternates are not watched: their repository's packs are not looked at.
//! - A read this command already made and repeats, with nothing written and
//!   no lock another process takes taken in between, gives the earlier
//!   answer: a listing, a config value, a `rev-list`. A command cannot tell
//!   that apart from the other process having come a moment later.
//!
//! `newgit serve` and the other long-running commands never call
//! [`answer_reads`]: what they read must be read when they read it.

use std::collections::HashMap;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::process::ExitStatusExt as _;
use std::process::{ChildStdin, ChildStdout, ExitStatus, Output, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard};

/// Whether reads are answered here: from [`answer_reads`] until [`stop`].
static ANSWERING: AtomicBool = AtomicBool::new(false);
/// [`stop`] was called: a Git ran that this module could not see.
static STOPPED: AtomicBool = AtomicBool::new(false);
/// Moves at the start and the end of every write.
static GENERATION: AtomicU64 = AtomicU64::new(0);
/// Writes under way right now.
static WRITING: AtomicUsize = AtomicUsize::new(0);

/// Long-running processes this command started and left running (a
/// resource's server): from the first, nothing is answered here again.
static LINGERING: AtomicUsize = AtomicUsize::new(0);

/// The `-c` [`super::command`] adds itself, left out of what names a
/// repository here so a read made with it and one made without share.
const DEFERRED_MAINTENANCE: &str = "maintenance.auto=false";

/// From now on in this process, answer reads as the module says.
pub fn answer_reads() {
    if !STOPPED.load(Ordering::SeqCst) {
        ANSWERING.store(true, Ordering::SeqCst);
    }
}

/// From now on in this process, answer nothing here, and let each
/// long-lived `cat-file` go.
pub fn stop() {
    STOPPED.store(true, Ordering::SeqCst);
    finish();
}

/// Let each long-lived `cat-file` go and forget every answer: the command
/// is over. Reads after it start again from nothing.
pub fn finish() {
    let was = ANSWERING.swap(false, Ordering::SeqCst);
    lock(&SESSIONS).clear();
    lock(&KEPT).clear();
    lock(&ANCESTRY).clear();
    crate::objects::forget_read();
    if was && !STOPPED.load(Ordering::SeqCst) {
        ANSWERING.store(true, Ordering::SeqCst);
    }
}

/// Whether reads are answered here.
pub fn answering() -> bool {
    ANSWERING.load(Ordering::SeqCst) && LINGERING.load(Ordering::SeqCst) == 0
}

/// A lock another process also takes (an instance's, the store's, a
/// repository's fetch lock) is now held: what that process wrote while it
/// held it is on disk, and every kept answer is old.
pub fn lock_taken() {
    GENERATION.fetch_add(1, Ordering::SeqCst);
}

/// newgit started a process it leaves running (a resource's server): it
/// may run any Git at any time, so for the rest of this process nothing is
/// answered here, and each long-lived `cat-file` goes.
pub fn lingering() {
    LINGERING.fetch_add(1, Ordering::SeqCst);
    GENERATION.fetch_add(1, Ordering::SeqCst);
    lock(&SESSIONS).clear();
    lock(&KEPT).clear();
    lock(&ANCESTRY).clear();
    crate::objects::forget_read();
}

/// newgit changed how the repository at `dir` finds objects without a Git
/// (it wrote `objects/info/alternates`): its long-lived `cat-file`, which
/// read that once, goes, and every kept answer is old.
pub fn wrote_outside_git(dir: &str) {
    GENERATION.fetch_add(1, Ordering::SeqCst);
    let there = identity(dir);
    lock(&SESSIONS).retain(|_, session| there.is_none() || session.identity != there);
}

/// Objects newgit puts in place itself, without a Git: a write, until it
/// drops.
pub fn writing_objects() -> Writing {
    Writing::start()
}

/// A write under way: from [`Writing::begin`] until it drops, no answer is
/// kept, and each kept before is old. Whether it deleted objects (itself,
/// or a hook it ran: `reference-transaction` runs on every ref update) is
/// not guessed from what it is: [`Packs`] sees a removed pack, and an
/// object read while loose is looked for again.
#[derive(Debug)]
pub struct Writing(());

impl Writing {
    /// `Some` unless Git `args` (as given after `git`) is a read.
    pub fn begin(args: &[String]) -> Option<Writing> {
        (!is_read(args)).then(Writing::start)
    }

    fn start() -> Writing {
        WRITING.fetch_add(1, Ordering::SeqCst);
        GENERATION.fetch_add(1, Ordering::SeqCst);
        Writing(())
    }
}

impl Drop for Writing {
    fn drop(&mut self) {
        GENERATION.fetch_add(1, Ordering::SeqCst);
        WRITING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A process other than Git that newgit started and waits for (a
/// resource's hook, a ready check, another newgit): it may run any Git, so
/// until it drops it is a write.
pub fn foreign() -> Writing {
    Writing::start()
}

/// The packs in a repository's `objects/pack`, as a long-lived `cat-file`
/// or what was read through one first saw them: still all there means
/// everything read from them is still there. A `gc` or `repack` by anyone
/// removes packs; a fetch only adds them. One `stat` per look; the
/// directory is listed again only when it changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packs {
    dir: std::path::PathBuf,
    stamp: Option<(u64, i64, i64)>,
    names: std::collections::BTreeSet<std::ffi::OsString>,
}

impl Packs {
    /// The packs of the repository at `dir` (a work tree or a Git
    /// directory), now.
    pub fn of(dir: &str) -> Packs {
        let dir = std::path::Path::new(dir);
        let dot_git = dir.join(".git/objects/pack");
        Packs::in_dir(if dot_git.is_dir() {
            dot_git
        } else {
            dir.join("objects/pack")
        })
    }

    /// The packs in `objects/pack` directory `dir`, now.
    pub fn in_dir(dir: std::path::PathBuf) -> Packs {
        let stamp = Packs::stamp(&dir);
        let names = Packs::names(&dir);
        Packs { dir, stamp, names }
    }

    fn stamp(dir: &std::path::Path) -> Option<(u64, i64, i64)> {
        std::fs::metadata(dir)
            .ok()
            .map(|meta| (meta.ino(), meta.mtime(), meta.mtime_nsec()))
    }

    fn names(dir: &std::path::Path) -> std::collections::BTreeSet<std::ffi::OsString> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.file_name())
            .filter(|name| name.to_string_lossy().ends_with(".pack"))
            .collect()
    }

    /// Whether every pack seen before is there still. Packs only added are
    /// taken in, so the next look is one `stat` again.
    pub fn kept(&mut self) -> bool {
        // Stamped before listing: a change after the listing moves the
        // stamp past this one, and is looked at next time.
        let now = Packs::stamp(&self.dir);
        if now == self.stamp {
            return true;
        }
        let names = Packs::names(&self.dir);
        if !self.names.is_subset(&names) {
            return false;
        }
        self.stamp = now;
        self.names = names;
        true
    }
}

/// The generation now, if no write is under way: an answer asked from here
/// may be kept under it if it is still the generation when Git answers.
fn quiet_generation() -> Option<u64> {
    let generation = GENERATION.load(Ordering::SeqCst);
    (WRITING.load(Ordering::SeqCst) == 0).then_some(generation)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Git commands that change no ref, no config and no object in any
/// repository. Everything else counts as a write, including what only
/// sometimes writes (`branch`, `notes`, `remote`).
const READS: &[&str] = &[
    "cat-file",
    "check-attr",
    "check-ignore",
    "check-ref-format",
    "cherry",
    "count-objects",
    "describe",
    "diff",
    "diff-files",
    "diff-index",
    "diff-tree",
    "for-each-ref",
    "grep",
    "log",
    "ls-files",
    "ls-remote",
    "ls-tree",
    "merge-base",
    "name-rev",
    "pack-objects",
    "patch-id",
    "rev-list",
    "rev-parse",
    "shortlog",
    "show",
    "show-ref",
    "var",
    "verify-pack",
    "version",
];

/// `config` options that ask without writing.
const CONFIG_GETS: &[&str] = &[
    "--get",
    "--get-all",
    "--get-regexp",
    "--get-urlmatch",
    "--get-color",
    "--get-colorbool",
    "-l",
    "--list",
];

/// `config` options that write.
const CONFIG_SETS: &[&str] = &[
    "--add",
    "--unset",
    "--unset-all",
    "--replace-all",
    "--rename-section",
    "--remove-section",
    "-e",
    "--edit",
];

/// Whether Git `args` (as given after `git`) only reads.
pub fn is_read(args: &[String]) -> bool {
    let Some((command, rest)) = subcommand(args) else {
        return false;
    };
    match command {
        "config" => {
            rest.iter().any(|arg| CONFIG_GETS.contains(&arg.as_str()))
                && !rest.iter().any(|arg| CONFIG_SETS.contains(&arg.as_str()))
        }
        // `symbolic-ref HEAD` reads; `symbolic-ref HEAD <ref>` and `-d` write.
        "symbolic-ref" => {
            rest.iter().filter(|arg| !arg.starts_with('-')).count() == 1
                && !rest.iter().any(|arg| arg == "-d" || arg == "--delete")
        }
        // `notes list` and `notes show` read; every other `notes` writes.
        "notes" => matches!(positional(rest, &["--ref"]), Some("list" | "show")),
        "remote" => positional(rest, &[]) == Some("get-url"),
        _ => READS.contains(&command),
    }
}

/// The first of `rest` that is not an option (or the value of one of
/// `valued`, an option given its value as the next argument).
fn positional<'a>(rest: &'a [String], valued: &[&str]) -> Option<&'a str> {
    let mut args = rest.iter();
    while let Some(arg) = args.next() {
        if valued.contains(&arg.as_str()) {
            args.next();
        } else if !arg.starts_with('-') {
            return Some(arg);
        }
    }
    None
}

/// The Git command `args` runs and what follows it, past the options
/// before it.
fn subcommand(args: &[String]) -> Option<(&str, &[String])> {
    let mut index = 0;
    while let Some(arg) = args.get(index) {
        match arg.as_str() {
            "-c" | "-C" | "--git-dir" | "--work-tree" | "--namespace" | "--config-env" => {
                index += 2;
            }
            flag if flag.starts_with('-') => index += 1,
            command => return Some((command, &args[index + 1..])),
        }
    }
    None
}

/// A read's repository, as `-C <dir>` or `--git-dir=<dir>` (an absolute
/// path) with any `-c` before it, and what it asks.
struct Read<'a> {
    /// What names the repository: every argument before the command, less
    /// [`DEFERRED_MAINTENANCE`].
    location: Vec<String>,
    dir: &'a str,
    command: &'a str,
    rest: &'a [String],
}

impl<'a> Read<'a> {
    fn parse(args: &'a [String]) -> Option<Read<'a>> {
        let mut location = Vec::new();
        let mut dir = None;
        let mut index = 0;
        loop {
            let arg = args.get(index)?.as_str();
            match arg {
                "-c" => {
                    let setting = args.get(index + 1)?;
                    if setting != DEFERRED_MAINTENANCE {
                        location.extend(["-c".to_owned(), setting.clone()]);
                    }
                    index += 2;
                }
                "-C" => {
                    let path = args.get(index + 1)?.as_str();
                    if dir.is_some() || !path.starts_with('/') {
                        return None;
                    }
                    dir = Some(path);
                    location.extend(["-C".to_owned(), path.to_owned()]);
                    index += 2;
                }
                flag if flag.starts_with("--git-dir=") => {
                    let path = &flag["--git-dir=".len()..];
                    if dir.is_some() || !path.starts_with('/') {
                        return None;
                    }
                    dir = Some(path);
                    location.push(flag.to_owned());
                    index += 1;
                }
                flag if flag.starts_with('-') => return None,
                command => {
                    return Some(Read {
                        location,
                        dir: dir?,
                        command,
                        rest: &args[index + 1..],
                    });
                }
            }
        }
    }

    /// The whole read, as what keeps its answer.
    fn key(&self) -> Vec<String> {
        let mut key = self.location.clone();
        key.push(self.command.to_owned());
        key.extend(self.rest.iter().cloned());
        key
    }
}

/// Which directories `dir` and its `.git` are (device and inode): a
/// repository removed and made again at the same path is another one.
pub type Identity = ((u64, u64), Option<(u64, u64)>);

/// Which repository is at `dir` now, if one is: [`Identity`].
pub fn identity(dir: &str) -> Option<Identity> {
    let id = |path: &std::path::Path| {
        std::fs::metadata(path)
            .ok()
            .map(|meta| (meta.dev(), meta.ino()))
    };
    let dir = std::path::Path::new(dir);
    Some((id(dir)?, id(&dir.join(".git"))))
}

/// What Git would have answered: `code`, with `stdout` and nothing on
/// stderr.
fn output(code: i32, stdout: Vec<u8>) -> std::io::Result<Output> {
    Ok(Output {
        status: ExitStatus::from_raw(code << 8),
        stdout,
        stderr: Vec::new(),
    })
}

/// Answer Git `args` (as given after `git`, run with no environment or
/// directory of its own) without starting it, or by running it with `run`
/// and keeping what it says; `None` leaves it to the caller to run.
pub fn answer(
    args: &[String],
    run: &mut dyn FnMut() -> std::io::Result<Output>,
) -> Option<std::io::Result<Output>> {
    if !answering() {
        return None;
    }
    let read = Read::parse(args)?;
    match read.command {
        "rev-parse" => rev_parse(&read, run),
        "cat-file" => cat_file(&read),
        "merge-base" => merge_base(&read, run),
        "for-each-ref" | "show-ref" | "ls-tree" => kept(&read, run),
        "config" | "notes" | "remote" | "symbolic-ref" if is_read(args) => kept(&read, run),
        // Only the URL, from config: not the network.
        "ls-remote" if read.rest.first().is_some_and(|arg| arg == "--get-url") => kept(&read, run),
        "log" | "diff-tree" if !read.rest.iter().any(|arg| arg == "--stdin") => kept(&read, run),
        // Not from stdin, which is the caller's; not from the index.
        "rev-list"
            if !read
                .rest
                .iter()
                .any(|arg| arg == "--stdin" || arg == "--indexed-objects") =>
        {
            kept(&read, run)
        }
        _ => None,
    }
}

/// A name the long-lived `cat-file` resolves as a new Git would: not the
/// index's (`:path`, `:/text`), not one read from config or a reflog
/// (`@{upstream}`, `@{1}`), and one name, not a range or a set.
fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', ':', '^'])
        && !name.contains(char::is_whitespace)
        && !["@{", "..", "^@", "^!", "^-", "^{/"]
            .iter()
            .any(|part| name.contains(part))
}

fn is_full_id(name: &str) -> bool {
    name.len() == 40
        && name
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// `rev-parse`: one name through the `cat-file`; where the repository keeps
/// things, kept; the rest, kept until a write.
fn rev_parse(
    read: &Read<'_>,
    run: &mut dyn FnMut() -> std::io::Result<Output>,
) -> Option<std::io::Result<Output>> {
    let (flags, names): (Vec<&String>, Vec<&String>) =
        read.rest.iter().partition(|arg| arg.starts_with('-'));
    let verify = flags.iter().any(|flag| *flag == "--verify");
    let quiet = flags.iter().any(|flag| *flag == "-q" || *flag == "--quiet");
    let only_verify = flags
        .iter()
        .all(|flag| matches!(flag.as_str(), "--verify" | "-q" | "--quiet"));
    if only_verify
        && (verify || flags.is_empty())
        && let [name] = names.as_slice()
        && plain_name(name)
    {
        let found = with_session(read, |session| session.info(name))?;
        return match found {
            Found::Object { id, .. } => output(0, format!("{id}\n").into_bytes()).into(),
            // `--verify` takes a full id as it is, there or not.
            Found::Missing if verify && is_full_id(name) => {
                output(0, format!("{name}\n").into_bytes()).into()
            }
            Found::Missing if verify && quiet => output(1, Vec::new()).into(),
            // Git says only this, unless the name is there and will not peel
            // (`<tree>^{commit}`), which Git says more about.
            Found::Missing if verify && !unpeeled(read, name) => Some(Ok(Output {
                status: ExitStatus::from_raw(128 << 8),
                stdout: Vec::new(),
                stderr: b"fatal: Needed a single revision\n".to_vec(),
            })),
            Found::Missing | Found::Other => None,
        };
    }
    if where_kept(read.rest) {
        return kept_while_here(read, run);
    }
    // The rest of what one name asks (`--symbolic-full-name HEAD`, `--short
    // <rev>`), until a write.
    let asks = flags.iter().all(|flag| {
        matches!(
            flag.as_str(),
            "--verify"
                | "-q"
                | "--quiet"
                | "--symbolic-full-name"
                | "--abbrev-ref"
                | "--short"
                | "--symbolic"
                | "--is-shallow-repository"
        )
    });
    if asks && names.iter().all(|name| !name.starts_with(':')) && names.len() <= 1 {
        return kept(read, run);
    }
    None
}

/// Whether `name` with its peels (`^{commit}`) taken off is there: the
/// name was found, but not as what it was peeled to.
fn unpeeled(read: &Read<'_>, name: &str) -> bool {
    let mut base = name;
    while let Some(start) = base.rfind("^{")
        && base.ends_with('}')
    {
        base = &base[..start];
    }
    if base == name {
        return false;
    }
    !matches!(
        with_session(read, |session| session.info(base)),
        Some(Found::Missing)
    )
}

/// `rev-parse` options whose answer is where the repository keeps things,
/// which only another repository at the same path changes. Not `hooks`,
/// which `core.hooksPath` moves.
fn where_kept(rest: &[String]) -> bool {
    let mut args = rest.iter();
    let mut any = false;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--git-path" => match args.next() {
                Some(path) if !path.starts_with("hooks") => any = true,
                _ => return false,
            },
            "--show-object-format"
            | "--absolute-git-dir"
            | "--git-common-dir"
            | "--is-bare-repository" => any = true,
            "--path-format=absolute" => {}
            _ => return false,
        }
    }
    any
}

/// `cat-file -e/-t/-s <name>` and `cat-file <kind> <name>` through the
/// `cat-file`.
fn cat_file(read: &Read<'_>) -> Option<std::io::Result<Output>> {
    let [flag, name] = read.rest else {
        return None;
    };
    if !plain_name(name) {
        return None;
    }
    match flag.as_str() {
        "-e" | "-t" | "-s" => {
            let found = with_session(read, |session| session.info(name))?;
            match (flag.as_str(), found) {
                ("-e", Found::Object { .. }) => output(0, Vec::new()).into(),
                // A well-formed id that is not here: no message.
                ("-e", Found::Missing) if is_full_id(name) => output(1, Vec::new()).into(),
                ("-t", Found::Object { kind, .. }) => {
                    output(0, format!("{kind}\n").into_bytes()).into()
                }
                ("-s", Found::Object { size, .. }) => {
                    output(0, format!("{size}\n").into_bytes()).into()
                }
                _ => None,
            }
        }
        "blob" | "tree" | "commit" | "tag" => {
            let found = with_session(read, |session| session.contents(name))?;
            match found {
                // Of another kind, Git peels it (a tag to its commit): Git's.
                Some((kind, body)) if kind == *flag => output(0, body).into(),
                _ => None,
            }
        }
        _ => None,
    }
}

/// What two commits' ancestry is, by id: it cannot change.
#[derive(Debug, Clone)]
enum Ancestry {
    /// `merge-base A B`: their best common ancestor, if they have one.
    Base(Option<String>),
    /// `merge-base --is-ancestor A B`.
    Ancestor(bool),
}

/// `(location, A, B)` → what was asked of them.
type AncestryKey = (Vec<String>, String, String);
/// What was asked. A commit a `gc` deleted since is caught before any of it
/// is answered: both ids must be commits the repository has now.
static ANCESTRY: LazyLock<Mutex<HashMap<AncestryKey, Vec<Ancestry>>>> =
    LazyLock::new(Default::default);

/// `merge-base A B` and `merge-base --is-ancestor A B`, of two full ids in
/// a repository that is not shallow: asked once. A merge base answers both
/// ancestries as well: `A` is behind `B` exactly when it is their only best
/// common ancestor.
fn merge_base(
    read: &Read<'_>,
    run: &mut dyn FnMut() -> std::io::Result<Output>,
) -> Option<std::io::Result<Output>> {
    let (ancestor, a, b) = match read.rest {
        [flag, a, b] if flag == "--is-ancestor" => (true, a, b),
        [a, b] => (false, a, b),
        _ => return None,
    };
    if !is_full_id(a) || !is_full_id(b) || shallow(read.dir) {
        return None;
    }
    // Ids of commits, and both here now: Git peels a tag's id to its commit,
    // which a merge base of the two then names in place of the tag, and has
    // nothing to say of a commit deleted since.
    let commits = with_session(read, |session| {
        let commit = |found: Found| matches!(found, Found::Object { kind, .. } if kind == "commit");
        Ok(commit(session.info(a)?) && commit(session.info(b)?))
    })?;
    if !commits {
        return None;
    }
    let key = |a: &String, b: &String| (read.location.clone(), a.clone(), b.clone());
    {
        let known = lock(&ANCESTRY);
        let asked = known.get(&key(a, b)).into_iter().flatten();
        let reversed = known.get(&key(b, a)).into_iter().flatten();
        for answer in asked {
            match (answer, ancestor) {
                (Ancestry::Base(Some(base)), false) => {
                    return output(0, format!("{base}\n").into_bytes()).into();
                }
                (Ancestry::Base(None), false) => return output(1, Vec::new()).into(),
                (Ancestry::Ancestor(behind), true) => {
                    return output(i32::from(!behind), Vec::new()).into();
                }
                (Ancestry::Base(base), true) => {
                    let behind = base.as_ref() == Some(a);
                    return output(i32::from(!behind), Vec::new()).into();
                }
                (Ancestry::Ancestor(_), false) => {}
            }
        }
        if ancestor {
            for answer in reversed {
                if let Ancestry::Base(base) = answer {
                    let behind = base.as_ref() == Some(a);
                    return output(i32::from(!behind), Vec::new()).into();
                }
            }
        }
    }
    let answer = run();
    if let Ok(out) = &answer
        && out.stderr.is_empty()
    {
        let learned = match (ancestor, out.status.code()) {
            (true, Some(0)) => Some(Ancestry::Ancestor(true)),
            (true, Some(1)) => Some(Ancestry::Ancestor(false)),
            (false, Some(0)) => {
                let base = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                is_full_id(&base).then_some(Ancestry::Base(Some(base)))
            }
            (false, Some(1)) if out.stdout.is_empty() => Some(Ancestry::Base(None)),
            _ => None,
        };
        if let Some(learned) = learned {
            lock(&ANCESTRY).entry(key(a, b)).or_default().push(learned);
        }
    }
    Some(answer)
}

/// Whether the repository at `dir` is shallow, whose cut a fetch moves.
fn shallow(dir: &str) -> bool {
    let dir = std::path::Path::new(dir);
    dir.join("shallow").exists() || dir.join(".git/shallow").exists()
}

/// An answer Git gave, and when.
struct Kept {
    /// The generation it was asked in, or `None` when only another
    /// repository at the same path changes it.
    generation: Option<u64>,
    identity: Option<Identity>,
    output: Output,
}

static KEPT: LazyLock<Mutex<HashMap<Vec<String>, Kept>>> = LazyLock::new(Default::default);

/// The answer Git gave `read` last time, if nothing was written since;
/// otherwise Git's answer now, kept when no write ran while it was asked
/// and Git answered it (0 or 1, as `config --get` answers "not set").
fn kept(
    read: &Read<'_>,
    run: &mut dyn FnMut() -> std::io::Result<Output>,
) -> Option<std::io::Result<Output>> {
    let key = read.key();
    if let Some(now) = quiet_generation()
        && let Some(kept) = lock(&KEPT).get(&key)
        && kept.generation == Some(now)
    {
        return Some(Ok(kept.output.clone()));
    }
    let before = quiet_generation();
    let answer = run();
    if let (Ok(out), Some(before)) = (&answer, before)
        && matches!(out.status.code(), Some(0 | 1))
        && quiet_generation() == Some(before)
    {
        lock(&KEPT).insert(
            key,
            Kept {
                generation: Some(before),
                identity: None,
                output: out.clone(),
            },
        );
    }
    Some(answer)
}

/// The answer Git gave `read` last time if the repository is the same
/// directory it was; otherwise Git's answer now, kept if Git answered it.
fn kept_while_here(
    read: &Read<'_>,
    run: &mut dyn FnMut() -> std::io::Result<Output>,
) -> Option<std::io::Result<Output>> {
    let key = read.key();
    let here = identity(read.dir)?;
    if let Some(kept) = lock(&KEPT).get(&key)
        && kept.generation.is_none()
        && kept.identity == Some(here)
    {
        return Some(Ok(kept.output.clone()));
    }
    let answer = run();
    if let Ok(out) = &answer
        && out.status.success()
        && identity(read.dir) == Some(here)
    {
        lock(&KEPT).insert(
            key,
            Kept {
                generation: None,
                identity: Some(here),
                output: out.clone(),
            },
        );
    }
    Some(answer)
}

/// What `cat-file` said of a name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Object {
        id: String,
        kind: String,
        size: usize,
    },
    /// Nothing by that name.
    Missing,
    /// Anything else (`ambiguous`): left to Git to say.
    Other,
}

/// A `cat-file` answer line for an object it found, `<id> <kind> <size>`:
/// `(id, kind, size)`. Anything else is `None`: `<name> missing` and
/// `<name> ambiguous`, which echo the name as asked, so one with spaces in
/// it has as many fields as a found object.
fn parse_found(line: &str) -> Option<(String, String, usize)> {
    let line = line.strip_suffix('\n').unwrap_or(line);
    if line.ends_with(" missing") || line.ends_with(" ambiguous") {
        return None;
    }
    let mut fields = line.split(' ');
    let (Some(id), Some(kind), Some(size), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return None;
    };
    if id.len() != 40 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    if !["blob", "tree", "commit", "tag"].contains(&kind) {
        return None;
    }
    Some((id.to_owned(), kind.to_owned(), size.parse().ok()?))
}

/// What every [`Session`] prints for a name: `--batch`'s own format.
const FORMAT: &str = "%(objectname) %(objecttype) %(objectsize)";

/// One long-lived `git cat-file --batch-command` in a repository.
pub struct Session {
    child: super::GitChild,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    identity: Option<Identity>,
    /// The packs there when it started: one it holds open stays readable
    /// after it is deleted, so once one is gone it is started again.
    packs: Option<Packs>,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("pid", &self.child.id())
            .finish()
    }
}

fn broken(what: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, what.to_owned())
}

impl Session {
    /// A `cat-file` in the repository Git `location` (`-C <dir>` or
    /// `--git-dir=<dir>`, with any `-c`) names.
    pub fn start(location: &[String]) -> std::io::Result<Session> {
        let mut child = super::command()
            .args(location)
            .args(["cat-file", &format!("--batch-command={FORMAT}")])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child.stdin.take().ok_or_else(|| broken("no stdin"))?;
        let stdout = BufReader::new(child.stdout.take().ok_or_else(|| broken("no stdout"))?);
        Ok(Session {
            child,
            stdin,
            stdout,
            identity: None,
            packs: None,
        })
    }

    fn ask(&mut self, command: &str, name: &str) -> std::io::Result<Found> {
        if name.contains('\n') || name.is_empty() {
            return Ok(Found::Other);
        }
        self.stdin
            .write_all(format!("{command} {name}\n").as_bytes())?;
        self.stdin.flush()?;
        let mut line = String::new();
        if self.stdout.read_line(&mut line)? == 0 {
            return Err(broken("cat-file ended"));
        }
        let line = line
            .strip_suffix('\n')
            .ok_or_else(|| broken("a cut line"))?;
        if let Some((id, kind, size)) = parse_found(line) {
            return Ok(Found::Object { id, kind, size });
        }
        if line.ends_with(" missing") {
            return Ok(Found::Missing);
        }
        if line.ends_with(" ambiguous") {
            return Ok(Found::Other);
        }
        Err(broken("an answer cat-file does not give"))
    }

    /// [`Self::start`], watching `packs` (looked at before it starts, so
    /// nothing it could open goes unseen).
    pub fn watching(location: &[String], packs: Packs) -> std::io::Result<Session> {
        let mut session = Session::start(location)?;
        session.packs = Some(packs);
        Ok(session)
    }

    /// Whether it still reads what a new `cat-file` would: every pack it
    /// could have open is still there.
    pub fn current(&mut self) -> bool {
        self.packs.as_mut().is_none_or(Packs::kept)
    }

    /// What `name` is in the repository now.
    pub fn info(&mut self, name: &str) -> std::io::Result<Found> {
        self.ask("info", name)
    }

    /// What `name` is in the repository now, and its bytes: `None` when
    /// there is nothing by that name (or Git cannot say which).
    pub fn contents(&mut self, name: &str) -> std::io::Result<Option<(String, Vec<u8>)>> {
        match self.ask("contents", name)? {
            Found::Object { kind, size, .. } => {
                let mut body = vec![0u8; size + 1];
                self.stdout.read_exact(&mut body)?;
                if body.pop() != Some(b'\n') {
                    return Err(broken("an object without its newline"));
                }
                Ok(Some((kind, body)))
            }
            Found::Missing | Found::Other => Ok(None),
        }
    }
}

impl Session {
    /// [`Self::contents`], keeping at most `limit` bytes of the object:
    /// the rest is read and dropped, so an object of any size costs no
    /// more memory than that.
    pub fn contents_start(
        &mut self,
        name: &str,
        limit: usize,
    ) -> std::io::Result<Option<(String, Vec<u8>)>> {
        match self.ask("contents", name)? {
            Found::Object { kind, size, .. } => {
                let kept = size.min(limit);
                let mut start = vec![0u8; kept];
                self.stdout.read_exact(&mut start)?;
                let rest = u64::try_from(size - kept + 1).map_err(|_| broken("a size"))?;
                let dropped =
                    std::io::copy(&mut (&mut self.stdout).take(rest), &mut std::io::sink())?;
                if dropped != rest {
                    return Err(broken("an object cut short"));
                }
                Ok(Some((kind, start)))
            }
            Found::Missing | Found::Other => Ok(None),
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The `cat-file` of each repository, by what names it.
static SESSIONS: LazyLock<Mutex<HashMap<Vec<String>, Session>>> = LazyLock::new(Default::default);

/// `ask` of the long-lived `cat-file` in `read`'s repository, started if
/// it is not yet, or again if the repository at that path is another one
/// now or a pack it could have open is gone. `None` when it cannot be asked (the repository is gone, the
/// `cat-file` ended): the caller asks Git its own way.
fn with_session<R>(
    read: &Read<'_>,
    ask: impl FnOnce(&mut Session) -> std::io::Result<R>,
) -> Option<R> {
    shared(&read.location, read.dir, ask)
}

/// [`with_session`] for a repository named by `location`, at `dir`.
pub fn shared<R>(
    location: &[String],
    dir: &str,
    ask: impl FnOnce(&mut Session) -> std::io::Result<R>,
) -> Option<R> {
    if !answering() {
        return None;
    }
    let here = identity(dir)?;
    let mut sessions = lock(&SESSIONS);
    if sessions
        .get_mut(location)
        .is_some_and(|session| session.identity != Some(here) || !session.current())
    {
        sessions.remove(location);
    }
    if !sessions.contains_key(location) {
        let mut session = Session::watching(location, Packs::of(dir)).ok()?;
        session.identity = Some(here);
        sessions.insert(location.to_vec(), session);
    }
    let session = sessions.get_mut(location)?;
    match ask(session) {
        Ok(answer) => Some(answer),
        Err(_) => {
            sessions.remove(location);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Vec<String> {
        line.split(' ').map(ToOwned::to_owned).collect()
    }

    #[test]
    fn only_a_found_object_is_found() {
        let id = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
        assert_eq!(
            parse_found(&format!("{id} tree 0\n")),
            Some((id.to_owned(), "tree".to_owned(), 0))
        );
        // A name is echoed as asked: one with spaces has as many fields
        // as a found object, or more.
        assert_eq!(parse_found("no such missing\n"), None);
        assert_eq!(parse_found("refs/heads/a b c missing\n"), None);
        assert_eq!(parse_found("abc ambiguous\n"), None);
        assert_eq!(parse_found(&format!("{id} blob missing\n")), None);
        assert_eq!(parse_found(&format!("{id} blob 12 more\n")), None);
        assert_eq!(parse_found("missing\n"), None);
    }

    #[test]
    fn reads_are_told_from_writes() {
        for read in [
            "-C /r rev-parse --verify HEAD",
            "-c maintenance.auto=false --git-dir=/r for-each-ref refs/",
            "-C /r config --bool --get commit.gpgSign",
            "-C /r config -z --get-regexp ^remote\\.",
            "-C /r symbolic-ref -q HEAD",
            "-C /r merge-base --is-ancestor a b",
            "-C /r notes --ref refs/notes/x list",
            "-C /r notes --ref refs/notes/x show abc",
            "-C /r remote get-url --push -- origin",
        ] {
            assert!(is_read(&args(read)), "{read}");
        }
        for write in [
            "-C /r update-ref refs/x abc",
            "-C /r fetch origin",
            "-C /r config remote.origin.url x",
            "-C /r config --replace-all --get x y",
            "-C /r symbolic-ref HEAD refs/heads/x",
            "-C /r notes --ref refs/notes/x add -m y abc",
            "-C /r notes --ref list add abc",
            "-C /r remote add origin x",
            "-C /r hash-object -w --stdin",
            "-C /r commit -m x",
            "-C /r",
        ] {
            assert!(!is_read(&args(write)), "{write}");
        }
    }

    #[test]
    fn only_plain_names_go_to_the_cat_file() {
        for name in [
            "HEAD",
            "refs/heads/x^{commit}",
            "abc^{tree}",
            "HEAD~2",
            "HEAD:src/a.rs",
        ] {
            assert!(plain_name(name), "{name}");
        }
        for name in [
            ":a.rs", ":/fix", "@{u}", "HEAD@{1}", "a..b", "^a", "a^@", "a b", "-q", "",
        ] {
            assert!(!plain_name(name), "{name}");
        }
    }

    #[test]
    fn a_read_names_its_repository_without_the_deferred_maintenance() {
        let given = args("-c maintenance.auto=false -C /r rev-parse HEAD");
        let read = Read::parse(&given).expect("a read");
        assert_eq!(read.location, ["-C", "/r"]);
        assert_eq!(read.command, "rev-parse");
        let relative = args("-C r rev-parse HEAD");
        assert!(Read::parse(&relative).is_none());
        let twice = args("-C /r -C /s rev-parse HEAD");
        assert!(Read::parse(&twice).is_none());
    }
}
