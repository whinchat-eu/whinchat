//! The move from the shared folders of Talk, Matrix and Telegram to one folder
//! per profile.
//!
//! Earlier versions kept the small sign-in file of every Talk, Matrix and
//! Telegram profile in one shared folder (`talk/<p>.json`, ...), so the sandbox
//! of one host had to be given the files of all profiles of its backend. Now a
//! profile has a folder of its own, `<backend>/<p>/`, and a host gets exactly that
//! folder (see `paths` for the new layout, `docs/sandbox.md` for the reason).
//!
//! [`ensure`] moves what an older version left, **before** a host starts (the
//! host's sandbox must never see the old layout, and a host with the wider rights
//! of the old layout must never do the move):
//!
//! 1. A full copy of the old layout, `<backend>.pre-migration-<n>` next to it
//!    (folders 0700, files 0600). It is kept; the program never deletes it.
//! 2. The plan (folders to make, renames) is written to a journal, then the
//!    renames run. A rename, not a copy: nothing is read twice, nothing is half
//!    copied, and a crash leaves every file either at its old or at its new place.
//! 3. The old layout must be gone (nothing left behind), then the marker
//!    `.layout-2` is written and the journal removed. The marker is the last step.
//!
//! A crash is resumed at the next start from the journal. An error rolls the
//! renames back (and restores what is missing from the copy), removes the copy it
//! made when the old layout is whole again, and returns a [`LayoutError`]; nothing
//! was changed then and the next start tries again. Two processes are kept apart
//! by a lock file; the result of a failed try is remembered for the life of the
//! process, so a supervisor that restarts a host does not copy again and again.
//!
//! Only names that are valid profile names are ever moved, and links are never
//! followed (a link is neither moved nor read; it stays, and is in the copy as a
//! link).

use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _, PermissionsExt as _};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};

pub use crate::paths::clear_profile_folder;
use crate::paths::{self, PROFILE_FILE, STAGING_DIR};

/// The backends whose files this module moves.
pub const MIGRATED_BACKENDS: [&str; 3] = ["talk", "matrix", "telegram"];

/// Written last: the backend's folder has the new layout.
pub const MARKER: &str = ".layout-2";
const JOURNAL: &str = ".layout-journal";
const LOCK: &str = ".layout.lock";
/// Where the old `staging/` folder waits while its entries are moved (a profile
/// may be named `staging`, and then `<backend>/staging` is the new folder).
const ASIDE: &str = ".staging-old";

/// The folders of the app (`<XDG dir>/whinchat`) the move works in.
#[derive(Clone, Debug)]
pub struct Bases {
    /// `<config>/whinchat`.
    pub config: PathBuf,
    /// `<data>/whinchat`.
    pub data: PathBuf,
    /// The app folders of cache, state and runtime: only empty profile folders are
    /// removed there ([`forget_profile_folders`]).
    pub others: Vec<PathBuf>,
}

impl Bases {
    /// The folders of this process's environment (the XDG variables).
    pub fn from_env() -> Option<Self> {
        Self::from_lookup(&|n| std::env::var_os(n)).inspect(|b| {
            for d in [&b.config, &b.data].into_iter().chain(&b.others) {
                paths::refuse_real_profile(d);
            }
        })
    }

    /// The folders for an environment given as a function (`HOME` and the XDG
    /// variables; an XDG variable that is not an absolute path is ignored): what
    /// a host started with that environment uses.
    pub fn from_lookup(env: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> Option<Self> {
        let home = env("HOME")
            .filter(|h| !h.is_empty())
            .map(PathBuf::from)
            .filter(|h| h.is_absolute());
        let base = |var: &str, below_home: &str| -> Option<PathBuf> {
            env(var)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .or_else(|| home.as_ref().map(|h| h.join(below_home)))
                .map(|b| b.join(paths::APP_DIR))
        };
        Some(Self {
            config: base("XDG_CONFIG_HOME", ".config")?,
            data: base("XDG_DATA_HOME", ".local/share")?,
            others: [
                base("XDG_CACHE_HOME", ".cache"),
                paths::state_dir_from(env),
                paths::runtime_dir_from(env),
            ]
            .into_iter()
            .flatten()
            .collect(),
        })
    }

    /// The folders of a host started with `--data-dir <dir>`: below `dir`.
    pub fn under(dir: &Path) -> Self {
        let app = |d: &str| dir.join(d).join(paths::APP_DIR);
        Self {
            config: app("config"),
            data: app("data"),
            others: vec![app("cache"), app("state")],
        }
    }

    fn side(&self, s: Side) -> &Path {
        match s {
            Side::Config => &self.config,
            Side::Data => &self.data,
        }
    }
}

/// Why a move did not happen. The text is for the person: no path, no name.
#[derive(Debug, Clone)]
pub struct LayoutError {
    pub backend: String,
    /// The old layout is whole again (nothing was changed).
    pub rolled_back: bool,
    /// The folder with the copy of the old data, relative to the app's folder.
    pub backup: Option<String>,
    /// What failed, from the system.
    pub cause: String,
}

impl fmt::Display for LayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "The data of the {} accounts could not be moved to the new folder layout ({}). ",
            self.backend, self.cause
        )?;
        if self.rolled_back {
            write!(
                f,
                "Nothing was changed; the move is tried again at the next start."
            )
        } else {
            write!(
                f,
                "The move is resumed at the next start; the old data is kept"
            )?;
            match &self.backup {
                Some(b) => write!(f, " in the folder {b}."),
                None => write!(f, "."),
            }
        }
    }
}

impl std::error::Error for LayoutError {}

impl From<LayoutError> for crate::Error {
    fn from(e: LayoutError) -> Self {
        Self::new(crate::ErrorKind::Service, e.to_string())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Side {
    Config,
    Data,
}

impl Side {
    fn tag(self) -> char {
        match self {
            Self::Config => 'c',
            Self::Data => 'd',
        }
    }

    fn of(tag: &str) -> Option<Self> {
        match tag {
            "c" => Some(Self::Config),
            "d" => Some(Self::Data),
            _ => None,
        }
    }
}

/// One step of a move.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Op {
    /// A folder is made (it did not exist).
    Mkdir(Side, PathBuf),
    /// An entry is renamed; paths are relative to the side's app folder.
    Rename(Side, PathBuf, PathBuf),
}

/// What the old layout of one backend holds and where it goes.
#[derive(Debug, Default, PartialEq, Eq)]
struct Plan {
    ops: Vec<Op>,
    /// What the copy takes (relative to the side's app folder).
    backup: Vec<(Side, PathBuf)>,
}

impl Plan {
    fn is_empty(&self) -> bool {
        !self.ops.iter().any(|o| matches!(o, Op::Rename(..)))
    }
}

// ---- the public entry points ----

/// Moves the old layout of `backend` (`talk`, `matrix`, `telegram`; any other
/// backend has nothing to move) to the new one, if that has not happened.
/// The common case, a layout that was moved before, costs one `stat`.
pub fn ensure(bases: &Bases, backend: &str) -> Result<(), LayoutError> {
    ensure_with(bases, backend, &mut Inject::none())
}

/// [`ensure`] for every backend that has something to move, in the order of
/// [`MIGRATED_BACKENDS`]; one error per backend that failed.
pub fn ensure_all(bases: &Bases) -> Vec<LayoutError> {
    MIGRATED_BACKENDS
        .iter()
        .filter_map(|b| ensure(bases, b).err())
        .collect()
}

/// Removes the empty folders `<app folder>/<backend>/<profile>` that a host's
/// sandbox made (it cannot remove its own folder, it only has rights inside it).
/// Only empty folders go, so nothing is lost.
pub fn forget_profile_folders(bases: &Bases, backend: &str, profile: &str) {
    if !MIGRATED_BACKENDS.contains(&backend) || !paths::valid_file_profile_name(profile) {
        return;
    }
    for dir in [&bases.config, &bases.data]
        .into_iter()
        .chain(bases.others.iter())
    {
        let _ = fs::remove_dir(dir.join(backend).join(profile));
    }
}

/// The folders with a copy of an old layout (`<backend>.pre-migration-<n>`) in
/// the app's folders, for "delete all local data".
pub fn backup_folders(bases: &Bases) -> Vec<PathBuf> {
    copies_in(&[bases.config.clone(), bases.data.clone()])
}

/// [`backup_folders`] for the app folders `dirs`.
pub fn copies_in(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for dir in dirs {
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = e.file_name();
            let Some(name) = name.to_str() else { continue };
            let is_copy = MIGRATED_BACKENDS.iter().any(|b| {
                name.strip_prefix(b)
                    .and_then(|r| r.strip_prefix(COPY_INFIX))
                    .is_some_and(|n| n.trim_end_matches(".partial").parse::<u32>().is_ok())
            });
            if is_copy && e.file_type().is_ok_and(|t| t.is_dir()) {
                found.push(e.path());
            }
        }
    }
    found.sort();
    found
}

type Failures = Mutex<Vec<(PathBuf, PathBuf, String, LayoutError)>>;

/// Failed tries of this process, by (config folder, data folder, backend).
fn failures() -> &'static Failures {
    static F: OnceLock<Failures> = OnceLock::new();
    F.get_or_init(|| Mutex::new(Vec::new()))
}

fn ensure_with(bases: &Bases, backend: &str, inject: &mut Inject) -> Result<(), LayoutError> {
    let Some(primary) = primary_dir(bases, backend) else {
        return Ok(());
    };
    if let Some(found) = newer_marker(&primary) {
        // A newer version moved the folders on: this one must not touch them.
        return Err(LayoutError {
            backend: backend.to_string(),
            rolled_back: true,
            backup: None,
            cause: format!(
                "the folders have the layout {found} of a newer version of Whinchat; this version does not change them, use the newer one"
            ),
        });
    }
    if primary.join(MARKER).is_file() {
        if primary.join(JOURNAL).exists() {
            finish_leftovers(bases, backend, &primary);
        }
        return Ok(());
    }
    let known = |f: &Failures| {
        f.lock().ok().and_then(|f| {
            f.iter()
                .find(|(c, d, b, _)| *c == bases.config && *d == bases.data && b == backend)
                .map(|x| x.3.clone())
        })
    };
    if !inject.active()
        && let Some(e) = known(failures())
    {
        return Err(e);
    }
    let result = locked(bases, backend, &primary, inject);
    if let Err(e) = &result
        && !inject.active()
        && let Ok(mut f) = failures().lock()
    {
        f.push((
            bases.config.clone(),
            bases.data.clone(),
            backend.to_string(),
            e.clone(),
        ));
    }
    result
}

/// The marker of a later layout than this version knows (`.layout-3` and up), if any.
fn newer_marker(primary: &Path) -> Option<String> {
    fs::read_dir(primary).ok()?.flatten().find_map(|e| {
        let name = e.file_name().into_string().ok()?;
        let n: u32 = name.strip_prefix(".layout-")?.parse().ok()?;
        (n > 2).then_some(name)
    })
}

/// The folder of the backend in the app folder that holds its marker.
fn primary_dir(bases: &Bases, backend: &str) -> Option<PathBuf> {
    match backend {
        "talk" | "matrix" => Some(bases.config.join(backend)),
        "telegram" => Some(bases.data.join(backend)),
        _ => None,
    }
}

/// The marker is there but the journal is too: the process died after the move
/// and before it tidied up. Remove the empty folders the renames left.
fn finish_leftovers(bases: &Bases, backend: &str, primary: &Path) {
    let Ok(lock) = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(primary.join(LOCK))
    else {
        return;
    };
    if lock.lock().is_err() {
        return;
    }
    let journal = primary.join(JOURNAL);
    if let Some(j) = read_journal(&journal, backend) {
        cleanup(bases, backend, &j.ops);
    }
    let _ = fs::remove_file(journal);
}

fn locked(
    bases: &Bases,
    backend: &str,
    primary: &Path,
    inject: &mut Inject,
) -> Result<(), LayoutError> {
    let fail = |why: &io::Error| LayoutError {
        backend: backend.to_string(),
        rolled_back: true,
        backup: None,
        cause: describe(why),
    };
    private_dir(primary).map_err(|e| fail(&e))?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .open(primary.join(LOCK))
        .map_err(|e| fail(&e))?;
    lock.lock().map_err(|e| fail(&e))?;
    // Another process may have finished while this one waited.
    if primary.join(MARKER).is_file() {
        return Ok(());
    }
    run(bases, backend, primary, inject)
}

// ---- the move ----

/// How a step ends: an error of the system, or (tests) a stop that simulates the
/// process dying at that point.
#[derive(Debug)]
enum Stop {
    Io(io::Error),
    Crash,
}

impl From<io::Error> for Stop {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

fn run(
    bases: &Bases,
    backend: &str,
    primary: &Path,
    inject: &mut Inject,
) -> Result<(), LayoutError> {
    let journal_path = primary.join(JOURNAL);
    let mut state = Progress {
        backup_n: None,
        moving: false,
        undo_ops: Vec::new(),
    };
    let outcome = forward(bases, backend, primary, &journal_path, &mut state, inject);
    match outcome {
        Ok(()) => Ok(()),
        // A simulated death: nothing runs after it, like in a killed process.
        Err(Stop::Crash) => Err(LayoutError {
            backend: backend.to_string(),
            rolled_back: false,
            backup: None,
            cause: "stopped".into(),
        }),
        Err(Stop::Io(e)) => Err(roll_back(bases, backend, &journal_path, &state, &e)),
    }
}

/// What a failed try needs to undo.
struct Progress {
    backup_n: Option<u32>,
    /// The renames have begun (before that, nothing was changed).
    moving: bool,
    /// The ops of the journal (once written).
    undo_ops: Vec<Op>,
}

fn forward(
    bases: &Bases,
    backend: &str,
    primary: &Path,
    journal_path: &Path,
    state: &mut Progress,
    inject: &mut Inject,
) -> Result<(), Stop> {
    inject.step()?;
    let marker_text = |n: Option<u32>| {
        let n = n.map_or_else(|| "none".to_string(), |n| n.to_string());
        format!("whinchat layout 2\nbackup {n}\n")
    };
    let mut journal = read_journal(journal_path, backend);
    if let Some(Journal {
        phase: Phase::Moving,
        n,
        ops,
    }) = &journal
    {
        // An interrupted move: the copy exists, resume the renames.
        state.backup_n = Some(*n);
        state.moving = true;
        state.undo_ops.clone_from(ops);
    } else {
        // Nothing moved yet (or only a copy was under way: it is made again).
        let plan = plan(bases, backend)?;
        if plan.is_empty() {
            write_atomic(&primary.join(MARKER), marker_text(None).as_bytes())?;
            let _ = fs::remove_file(journal_path);
            return Ok(());
        }
        let n = match journal {
            Some(Journal { n, .. }) => n,
            None => free_copy_number(bases, backend, &plan),
        };
        state.backup_n = Some(n);
        write_journal(journal_path, backend, &Journal::start(n))?;
        inject.step()?;
        make_backup(bases, backend, n, &plan, inject)?;
        inject.step()?;
        let moving = Journal {
            phase: Phase::Moving,
            n,
            ops: plan.ops.clone(),
        };
        write_journal(journal_path, backend, &moving)?;
        state.moving = true;
        state.undo_ops = plan.ops;
        journal = Some(moving);
    }
    let ops = journal.map_or_else(Vec::new, |j| j.ops);
    inject.step()?;
    for op in &ops {
        apply(bases, op)?;
        inject.step()?;
    }
    tighten(bases, &ops);
    // Every entry of the plan is at its new place and gone from the old one.
    if !ops.iter().all(|op| match op {
        Op::Mkdir(side, d) => is_real_dir(&bases.side(*side).join(d)),
        // The old `staging/` folder may be a profile's new folder by now.
        Op::Rename(side, _, t) if is_aside(t) => exists(&bases.side(*side).join(t)),
        Op::Rename(side, f, t) => {
            exists(&bases.side(*side).join(t)) && !exists(&bases.side(*side).join(f))
        }
    }) {
        return Err(io::Error::other("entries of the old layout are left").into());
    }
    inject.step()?;
    write_atomic(
        &primary.join(MARKER),
        marker_text(state.backup_n).as_bytes(),
    )?;
    // Past the marker the move is done: only a death can still happen.
    inject.step_after_marker()?;
    // Only now: before the marker a resumed move still needs the aside folder.
    cleanup(bases, backend, &ops);
    let _ = fs::remove_file(journal_path);
    Ok(())
}

/// Reverses the renames, restores what is missing from the copy, and says so.
fn roll_back(
    bases: &Bases,
    backend: &str,
    journal_path: &Path,
    state: &Progress,
    cause: &io::Error,
) -> LayoutError {
    if !state.moving {
        // Only the copy was under way: the old layout was never touched.
        if let Some(n) = state.backup_n {
            remove_copy(bases, backend, n);
        }
        let _ = fs::remove_file(journal_path);
        return LayoutError {
            backend: backend.to_string(),
            rolled_back: true,
            backup: None,
            cause: describe(cause),
        };
    }
    let backup_name = state
        .backup_n
        .map(|n| format!("{backend}{COPY_INFIX}{n}"))
        .filter(|name| bases.config.join(name).is_dir() || bases.data.join(name).is_dir());
    let mut whole = true;
    let aside_pending = state
        .undo_ops
        .iter()
        .any(|o| matches!(o, Op::Rename(s, f, t) if is_aside(t) && !exists(&bases.side(*s).join(t)) && exists(&bases.side(*s).join(f))));
    // Reverse order: the folders made last go first, then the renames before them.
    // (Nothing ran yet when an aside rename is still to come: all ops follow it.)
    for op in state.undo_ops.iter().rev().filter(|_| !aside_pending) {
        match op {
            Op::Rename(side, from, to) => {
                let (f, t) = (bases.side(*side).join(from), bases.side(*side).join(to));
                if exists(&t) && !exists(&f) && !is_aside(to) {
                    if let Some(parent) = f.parent() {
                        let _ = fs::DirBuilder::new()
                            .recursive(true)
                            .mode(0o700)
                            .create(parent);
                    }
                    whole &= fs::rename(&t, &f).is_ok();
                } else if is_aside(to) && exists(&t) && !exists(&f) {
                    whole &= fs::rename(&t, &f).is_ok();
                }
            }
            Op::Mkdir(side, rel) => {
                let _ = fs::remove_dir(bases.side(*side).join(rel));
            }
        }
    }
    // What is still missing comes back from the copy.
    if let Some(n) = state.backup_n {
        for op in &state.undo_ops {
            if let Op::Rename(side, from, to) = op
                && !is_aside(to)
            {
                let old = old_place(from);
                let live = bases.side(*side).join(&old);
                let copy = copy_root(bases, backend, n, *side).join(&old);
                if !exists(&live) && exists(&copy) {
                    if let Some(parent) = live.parent() {
                        let _ = fs::DirBuilder::new()
                            .recursive(true)
                            .mode(0o700)
                            .create(parent);
                    }
                    whole &= copy_tree(&copy, &live).is_ok();
                }
            }
        }
    }
    // Every old entry is back and equals the copy: the copy is not needed.
    if whole && let Some(n) = state.backup_n {
        let plan = plan(bases, backend).ok();
        let same = plan.is_some_and(|p| copy_matches(bases, backend, n, &p));
        if same {
            remove_copy(bases, backend, n);
            let _ = fs::remove_file(journal_path);
            return LayoutError {
                backend: backend.to_string(),
                rolled_back: true,
                backup: None,
                cause: describe(cause),
            };
        }
    }
    LayoutError {
        backend: backend.to_string(),
        rolled_back: false,
        backup: backup_name,
        cause: describe(cause),
    }
}

fn describe(e: &io::Error) -> String {
    // Our own messages say what was wrong; for an error of the system only the kind
    // (its message can carry a path).
    e.get_ref()
        .map_or_else(|| e.kind().to_string(), ToString::to_string)
}

fn apply(bases: &Bases, op: &Op) -> io::Result<()> {
    match op {
        Op::Mkdir(side, rel) => {
            let dir = bases.side(*side).join(rel);
            match fs::symlink_metadata(&dir) {
                Ok(m) if m.is_dir() => Ok(()),
                Ok(_) => Err(io::Error::other("not a folder")),
                Err(_) => fs::DirBuilder::new().mode(0o700).create(&dir),
            }
        }
        Op::Rename(side, from, to) => {
            let (f, t) = (bases.side(*side).join(from), bases.side(*side).join(to));
            if is_aside(to) && exists(&t) {
                // Set aside before; `from` is the new folder of a profile named
                // like the old one now.
                return Ok(());
            }
            match (fs::symlink_metadata(&f), fs::symlink_metadata(&t)) {
                (Ok(m), Err(_)) if m.is_file() || m.is_dir() => fs::rename(&f, &t),
                // Done before (the move was interrupted after this rename).
                (Err(_), Ok(_)) => Ok(()),
                (Ok(_), Ok(_)) => Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "the new place is taken",
                )),
                _ => Err(io::Error::new(io::ErrorKind::NotFound, "entry is gone")),
            }
        }
    }
}

/// The place where the old `staging/` folder waits.
fn is_aside(to: &Path) -> bool {
    to.file_name().is_some_and(|n| n == ASIDE)
}

/// Where an entry of the plan lay before the move: below the aside folder the
/// entry lay in `staging`.
fn old_place(rel: &Path) -> PathBuf {
    rel.iter()
        .map(|c| if c == ASIDE { STAGING_DIR.as_ref() } else { c })
        .collect()
}

/// Folders 0700 and no group or other bits on a moved file: a mode only gets
/// tighter.
fn tighten(bases: &Bases, ops: &[Op]) {
    for op in ops {
        if let Op::Rename(side, _, to) = op {
            let p = bases.side(*side).join(to);
            let Ok(m) = fs::symlink_metadata(&p) else {
                continue;
            };
            let mode = m.permissions().mode() & 0o7777;
            let want = if m.is_dir() { 0o700 } else { mode & 0o700 };
            if want != mode && (m.is_dir() || m.is_file()) {
                let _ = fs::set_permissions(&p, fs::Permissions::from_mode(want));
            }
        }
    }
}

/// Removes the folders the renames emptied (never one with something in it).
fn cleanup(bases: &Bases, backend: &str, ops: &[Op]) {
    let keep = [bases.config.join(backend), bases.data.join(backend)];
    for op in ops {
        if let Op::Rename(side, from, _) = op
            && let Some(parent) = bases.side(*side).join(from).parent()
            && !keep.iter().any(|k| k == parent)
            && parent != bases.side(*side)
        {
            let _ = fs::remove_dir(parent);
        }
    }
    // The old `staging/` waited aside; once its profiles moved out it is empty (also when
    // it was empty from the start), unless something that is not a profile's stays in it.
    for op in ops {
        if let Op::Rename(side, _, to) = op
            && is_aside(to)
        {
            let _ = fs::remove_dir(bases.side(*side).join(to));
        }
    }
}

// ---- reading the old layout ----

fn valid_name(backend: &str, p: &str) -> bool {
    paths::valid_file_profile_name(p)
        && (backend != "telegram" || p.len() <= paths::MAX_PROFILE_LEN)
}

fn names_where(
    dir: &Path,
    want: impl Fn(&fs::FileType, &str) -> Option<String>,
) -> BTreeSet<String> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let t = e.file_type().ok()?;
            want(&t, &name)
        })
        .collect()
}

/// The profile names of the `<p>.json` files (regular files only: never a link).
fn json_profiles(backend: &str, dir: &Path) -> BTreeSet<String> {
    names_where(dir, |t, name| {
        let stem = name.strip_suffix(".json")?;
        (t.is_file() && valid_name(backend, stem)).then(|| stem.to_string())
    })
}

/// The names of the real folders in `dir` that are profile names.
fn profile_dirs(backend: &str, dir: &Path) -> BTreeSet<String> {
    names_where(dir, |t, name| {
        (t.is_dir() && valid_name(backend, name)).then(|| name.to_string())
    })
}

fn is_real_dir(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

fn exists(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

fn rel(parts: &[&str]) -> PathBuf {
    parts.iter().collect()
}

fn plan(bases: &Bases, backend: &str) -> io::Result<Plan> {
    let mut plan = Plan::default();
    match backend {
        "talk" => plan_json_and_staging(bases, backend, Side::Config, true, &mut plan),
        "matrix" => {
            plan_json_and_staging(bases, backend, Side::Config, false, &mut plan);
            plan_matrix_data(bases, &mut plan);
        }
        "telegram" => plan_telegram(bases, &mut plan),
        _ => {}
    }
    // The old `staging/` folders are set aside first: until that rename is done
    // no other op has run, which is how an undo tells a new place from the old one
    // of the same name (a profile named `staging`).
    plan.ops
        .sort_by_key(|o| !matches!(o, Op::Rename(_, _, t) if is_aside(t)));
    Ok(plan)
}

/// A folder to make unless it is there.
fn mkdir(bases: &Bases, plan: &mut Plan, side: Side, dir: PathBuf) {
    // A folder that an earlier rename of the plan moves away is free again.
    let moved_away = plan
        .ops
        .iter()
        .any(|o| matches!(o, Op::Rename(s, f, _) if *s == side && *f == dir));
    if (moved_away || !exists(&bases.side(side).join(&dir)))
        && !plan
            .ops
            .iter()
            .any(|o| matches!(o, Op::Mkdir(s, d) if *s == side && *d == dir))
    {
        plan.ops.push(Op::Mkdir(side, dir));
    }
}

/// `<backend>/<p>.json` becomes `<backend>/<p>/profile.json`; with `staging`,
/// `<backend>/staging/<p>` becomes `<backend>/<p>/staging` (Talk keeps it there).
fn plan_json_and_staging(bases: &Bases, backend: &str, side: Side, staging: bool, plan: &mut Plan) {
    let dir = bases.side(side).join(backend);
    let files = json_profiles(backend, &dir);
    let mut staged = BTreeSet::new();
    let aside = rel(&[backend, ASIDE]);
    if staging {
        let root = dir.join(STAGING_DIR);
        if is_real_dir(&root) {
            // Aside first: a profile may be named `staging`.
            plan.ops.push(Op::Rename(
                side,
                rel(&[backend, STAGING_DIR]),
                aside.clone(),
            ));
            staged = profile_dirs(backend, &root);
        } else if is_real_dir(&dir.join(ASIDE)) {
            // The aside happened before (a resumed plan is read from the journal;
            // this is a fresh plan after a rolled-back try that left it).
            staged = profile_dirs(backend, &dir.join(ASIDE));
        }
    }
    if !files.is_empty() || !staged.is_empty() {
        plan.backup.push((side, PathBuf::from(backend)));
    }
    for p in files.union(&staged) {
        mkdir(bases, plan, side, rel(&[backend, p]));
        if files.contains(p) {
            plan.ops.push(Op::Rename(
                side,
                PathBuf::from(backend).join(format!("{p}.json")),
                rel(&[backend, p, PROFILE_FILE]),
            ));
        }
        if staged.contains(p) {
            plan.ops.push(Op::Rename(
                side,
                aside.join(p),
                rel(&[backend, p, STAGING_DIR]),
            ));
        }
    }
}

/// Matrix keeps the SDK's store in `matrix/<p>` already; only `matrix/staging/<p>`
/// moves to `matrix/<p>/staging`.
fn plan_matrix_data(bases: &Bases, plan: &mut Plan) {
    let side = Side::Data;
    let dir = bases.data.join("matrix");
    let root = dir.join(STAGING_DIR);
    if !is_real_dir(&root) {
        return;
    }
    let aside = rel(&["matrix", ASIDE]);
    plan.backup.push((side, PathBuf::from("matrix")));
    plan.ops.push(Op::Rename(
        side,
        rel(&["matrix", STAGING_DIR]),
        aside.clone(),
    ));
    let mut staged = profile_dirs("matrix", &root);
    // A profile named `staging` has its store in `matrix/staging` itself, mixed
    // with the staging folders of the others: its files stay in the new folder.
    let own_store = json_profiles("matrix", &bases.config.join("matrix")).contains(STAGING_DIR);
    let mut store_entries = Vec::new();
    if own_store {
        for e in fs::read_dir(&root).into_iter().flatten().flatten() {
            let (Ok(name), Ok(t)) = (e.file_name().into_string(), e.file_type()) else {
                continue;
            };
            if t.is_file() {
                store_entries.push(name);
            }
        }
        // `matrix/staging/staging` is the staging folder of the profile `staging`.
    }
    staged.retain(|p| valid_name("matrix", p));
    for p in &staged {
        mkdir(bases, plan, side, rel(&["matrix", p]));
        plan.ops.push(Op::Rename(
            side,
            aside.join(p),
            rel(&["matrix", p, STAGING_DIR]),
        ));
    }
    if !store_entries.is_empty() {
        mkdir(bases, plan, side, rel(&["matrix", STAGING_DIR]));
        for name in store_entries {
            plan.ops.push(Op::Rename(
                side,
                aside.join(&name),
                rel(&["matrix", STAGING_DIR, &name]),
            ));
        }
    }
}

/// Telegram: marker `telegram/<p>.json`, database `profiles/<p>/telegram-db`,
/// staging `staging/<p>`; all three go below `telegram/<p>/`.
fn plan_telegram(bases: &Bases, plan: &mut Plan) {
    let side = Side::Data;
    let data = &bases.data;
    let markers = json_profiles("telegram", &data.join("telegram"));
    let mut dbs = BTreeSet::new();
    for p in profile_dirs("telegram", &data.join("profiles")) {
        if is_real_dir(&data.join("profiles").join(&p).join("telegram-db")) {
            dbs.insert(p);
        }
    }
    let staged = profile_dirs("telegram", &data.join(STAGING_DIR));
    if !markers.is_empty() {
        plan.backup.push((side, PathBuf::from("telegram")));
    }
    for p in &dbs {
        plan.backup
            .push((side, rel(&["profiles", p, "telegram-db"])));
    }
    if !staged.is_empty() {
        plan.backup.push((side, PathBuf::from(STAGING_DIR)));
    }
    let all: BTreeSet<&String> = markers.iter().chain(&dbs).chain(&staged).collect();
    for p in all {
        mkdir(bases, plan, side, rel(&["telegram", p]));
        if markers.contains(p) {
            plan.ops.push(Op::Rename(
                side,
                PathBuf::from("telegram").join(format!("{p}.json")),
                rel(&["telegram", p, PROFILE_FILE]),
            ));
        }
        if dbs.contains(p) {
            plan.ops.push(Op::Rename(
                side,
                rel(&["profiles", p, "telegram-db"]),
                rel(&["telegram", p, "db"]),
            ));
        }
        if staged.contains(p) {
            plan.ops.push(Op::Rename(
                side,
                rel(&[STAGING_DIR, p]),
                rel(&["telegram", p, STAGING_DIR]),
            ));
        }
    }
}

// ---- the copy ----

const COPY_INFIX: &str = ".pre-migration-";

fn copy_root(bases: &Bases, backend: &str, n: u32, side: Side) -> PathBuf {
    bases.side(side).join(format!("{backend}{COPY_INFIX}{n}"))
}

fn free_copy_number(bases: &Bases, backend: &str, plan: &Plan) -> u32 {
    let sides: BTreeSet<Side> = plan.backup.iter().map(|(s, _)| *s).collect();
    (1..)
        .find(|n| {
            sides.iter().all(|s| {
                let root = copy_root(bases, backend, *n, *s);
                !exists(&root) && !exists(&partial(&root))
            })
        })
        .unwrap_or(1)
}

fn partial(root: &Path) -> PathBuf {
    let mut s = root.as_os_str().to_os_string();
    s.push(".partial");
    PathBuf::from(s)
}

fn make_backup(
    bases: &Bases,
    backend: &str,
    n: u32,
    plan: &Plan,
    inject: &mut Inject,
) -> Result<(), Stop> {
    let sides: BTreeSet<Side> = plan.backup.iter().map(|(s, _)| *s).collect();
    // A copy that cannot fit is not begun (the disk would be full for everything else
    // too); one that fails half way anyway (an estimate, or the space went meanwhile)
    // is removed below.
    for side in &sides {
        let need = copy_bytes(bases, plan, *side)?;
        let free = inject
            .free
            .or_else(|| free_bytes(bases.side(*side)))
            .unwrap_or(u64::MAX);
        if need > free {
            let mib = |b: u64| b.div_ceil(1 << 20);
            return Err(io::Error::new(
                io::ErrorKind::StorageFull,
                format!(
                    "there is not enough free space for a copy of the old data: {} MiB needed, {} MiB free",
                    mib(need),
                    mib(free)
                ),
            )
            .into());
        }
    }
    let mut made = Vec::new();
    let result = (|| -> Result<(), Stop> {
        for side in &sides {
            let root = copy_root(bases, backend, n, *side);
            let tmp = partial(&root);
            let _ = fs::remove_dir_all(&tmp);
            // A finished copy of an earlier try is made again from the same
            // (unchanged) old layout.
            let _ = fs::remove_dir_all(&root);
            fs::DirBuilder::new().mode(0o700).create(&tmp)?;
            made.push(tmp.clone());
            for (s, item) in plan.backup.iter().filter(|(s, _)| s == side) {
                let (src, dst) = (bases.side(*s).join(item), tmp.join(item));
                if !exists(&src) {
                    continue;
                }
                if let Some(parent) = dst.parent() {
                    fs::DirBuilder::new()
                        .recursive(true)
                        .mode(0o700)
                        .create(parent)?;
                }
                copy_tree(&src, &dst)?;
                if summary(&src)? != summary(&dst)? {
                    return Err(io::Error::other("the copy differs from the original").into());
                }
                inject.step()?;
            }
            fs::rename(&tmp, &root)?;
            made.pop();
            sync_dir(bases.side(*side));
        }
        Ok(())
    })();
    if matches!(result, Err(Stop::Io(_))) {
        // Nothing moved yet: a half copy is no use.
        for tmp in made {
            let _ = fs::remove_dir_all(tmp);
        }
        for side in &sides {
            let _ = fs::remove_dir_all(copy_root(bases, backend, n, *side));
        }
    }
    result
}

/// What the copy of the plan's entries on `side` takes on the disk, about: every file
/// rounded up to whole blocks, a block per folder and link, and room for the journal.
fn copy_bytes(bases: &Bases, plan: &Plan, side: Side) -> io::Result<u64> {
    const BLOCK: u64 = 4096;
    let mut need = 64 * BLOCK;
    for (_, item) in plan.backup.iter().filter(|(s, _)| *s == side) {
        let src = bases.side(side).join(item);
        if !exists(&src) {
            continue;
        }
        for (_, kind) in summary(&src)? {
            let size = kind
                .strip_prefix("f:")
                .and_then(|n| n.parse::<u64>().ok())
                .unwrap_or(0);
            need = need.saturating_add(size.div_ceil(BLOCK).max(1) * BLOCK);
        }
    }
    Ok(need)
}

/// The bytes an unprivileged process may still write below `dir` (`None`: not known).
// The field types of `statvfs` differ between platforms (`u64` here).
#[allow(clippy::useless_conversion)]
fn free_bytes(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt as _;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: `statvfs` is plain old data, for which all zero bytes are a valid value.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `c` is a valid C string and `st` a properly sized, writable struct.
    if unsafe { libc::statvfs(c.as_ptr(), &raw mut st) } != 0 {
        return None;
    }
    Some(u64::from(st.f_bavail).saturating_mul(u64::from(st.f_frsize)))
}

fn copy_matches(bases: &Bases, backend: &str, n: u32, plan: &Plan) -> bool {
    let all_there = plan.backup.iter().all(|(s, item)| {
        let (src, copy) = (
            bases.side(*s).join(item),
            copy_root(bases, backend, n, *s).join(item),
        );
        // The folders may hold more than the copy (something that was there before
        // and is not ours), never less.
        match (summary(&src), summary(&copy)) {
            (Ok(live), Ok(copy)) => copy.iter().all(|e| live.binary_search(e).is_ok()),
            _ => false,
        }
    });
    all_there && !plan.backup.is_empty()
}

fn remove_copy(bases: &Bases, backend: &str, n: u32) {
    for side in [Side::Config, Side::Data] {
        let root = copy_root(bases, backend, n, side);
        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(partial(&root));
    }
}

/// Copies `src` (a file, folder or link; a link is copied as a link, never
/// followed) to `dst`, which must not exist. Folders 0700, files 0600; anything
/// that is no file, folder or link (a pipe, a socket) is skipped.
fn copy_tree(src: &Path, dst: &Path) -> io::Result<()> {
    let m = fs::symlink_metadata(src)?;
    if m.is_dir() {
        fs::DirBuilder::new().mode(0o700).create(dst)?;
        let mut names: Vec<_> = fs::read_dir(src)?
            .map(|e| e.map(|e| e.file_name()))
            .collect::<io::Result<_>>()?;
        names.sort();
        for name in names {
            // The move's own files are not data.
            if !is_bookkeeping(&name) {
                copy_tree(&src.join(&name), &dst.join(&name))?;
            }
        }
        Ok(())
    } else if m.is_file() {
        let mut from = fs::File::open(src)?;
        let mut to = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(dst)?;
        io::copy(&mut from, &mut to)?;
        to.sync_all()
    } else if m.is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(src)?, dst)
    } else {
        Ok(())
    }
}

fn is_bookkeeping(name: &std::ffi::OsStr) -> bool {
    name.as_encoded_bytes().starts_with(b".layout")
}

/// What a tree holds: relative path, kind and size (or link target). Pipes and
/// sockets are not part of it (the copy skips them).
fn summary(root: &Path) -> io::Result<Vec<(String, String)>> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<(String, String)>) -> io::Result<()> {
        for e in fs::read_dir(dir)? {
            let e = e?;
            if is_bookkeeping(&e.file_name()) {
                continue;
            }
            let p = e.path();
            let name = p
                .strip_prefix(base)
                .unwrap_or(&p)
                .to_string_lossy()
                .into_owned();
            let m = fs::symlink_metadata(&p)?;
            if m.is_dir() {
                out.push((name, "d".into()));
                walk(base, &p, out)?;
            } else if m.is_file() {
                out.push((name, format!("f:{}", m.len())));
            } else if m.is_symlink() {
                out.push((name, format!("l:{}", fs::read_link(&p)?.to_string_lossy())));
            }
        }
        Ok(())
    }
    let m = fs::symlink_metadata(root)?;
    let mut out = Vec::new();
    if m.is_dir() {
        walk(root, root, &mut out)?;
    } else if m.is_file() {
        out.push((String::new(), format!("f:{}", m.len())));
    } else if m.is_symlink() {
        out.push((
            String::new(),
            format!("l:{}", fs::read_link(root)?.to_string_lossy()),
        ));
    }
    out.sort();
    Ok(out)
}

// ---- files: the journal and the marker ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// The copy is being made; nothing has moved.
    Backup,
    /// The copy is whole; the renames run.
    Moving,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Journal {
    phase: Phase,
    n: u32,
    ops: Vec<Op>,
}

impl Journal {
    fn start(n: u32) -> Self {
        Self {
            phase: Phase::Backup,
            n,
            ops: Vec::new(),
        }
    }
}

fn rel_text(p: &Path) -> String {
    p.components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

fn journal_text(backend: &str, j: &Journal) -> String {
    let mut text = format!(
        "whinchat-layout-journal 1\nbackend {backend}\ncopy {}\nphase {}\n",
        j.n,
        match j.phase {
            Phase::Backup => "backup",
            Phase::Moving => "moving",
        }
    );
    for op in &j.ops {
        match op {
            Op::Mkdir(s, d) => text.push_str(&format!("mkdir {} {}\n", s.tag(), rel_text(d))),
            Op::Rename(s, f, t) => {
                text.push_str(&format!("mv {} {} {}\n", s.tag(), rel_text(f), rel_text(t)));
            }
        }
    }
    text
}

fn write_journal(path: &Path, backend: &str, j: &Journal) -> io::Result<()> {
    write_atomic(path, journal_text(backend, j).as_bytes())
}

/// A relative path without `..`, `.`, a root or an empty part: what a journal
/// may name, so a damaged or planted journal cannot make the move leave the app's
/// folders. Its first part is the backend's own folder or one of the old places.
fn safe_rel(backend: &str, text: &str) -> Option<PathBuf> {
    let p = PathBuf::from(text);
    let ok = p
        .components()
        .all(|c| matches!(c, Component::Normal(s) if !s.is_empty() && s.to_str().is_some_and(|s| !s.contains(['\0', '\n', '\r']))));
    let first = p.components().next()?.as_os_str().to_str()?.to_string();
    let allowed: &[&str] = match backend {
        "talk" => &["talk"],
        "matrix" => &["matrix"],
        "telegram" => &["telegram", "profiles", "staging"],
        _ => &[],
    };
    (ok && allowed.contains(&first.as_str())).then_some(p)
}

fn read_journal(path: &Path, backend: &str) -> Option<Journal> {
    parse_journal(&fs::read_to_string(path).ok()?, backend)
}

/// What a journal text says, if it is a journal of `backend` and names nothing but
/// safe paths.
fn parse_journal(text: &str, backend: &str) -> Option<Journal> {
    let mut lines = text.lines();
    if lines.next()? != "whinchat-layout-journal 1" || lines.next()? != format!("backend {backend}")
    {
        return None;
    }
    let n = lines.next()?.strip_prefix("copy ")?.parse().ok()?;
    let phase = match lines.next()?.strip_prefix("phase ")? {
        "backup" => Phase::Backup,
        "moving" => Phase::Moving,
        _ => return None,
    };
    let mut ops = Vec::new();
    for line in lines {
        let parts: Vec<&str> = line.split(' ').collect();
        match parts.as_slice() {
            ["mkdir", s, d] => ops.push(Op::Mkdir(Side::of(s)?, safe_rel(backend, d)?)),
            ["mv", s, f, t] => ops.push(Op::Rename(
                Side::of(s)?,
                safe_rel(backend, f)?,
                safe_rel(backend, t)?,
            )),
            _ => return None,
        }
    }
    Some(Journal { phase, n, ops })
}

/// A file written whole or not at all: private (0600), synced, renamed into
/// place, and the folder synced.
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    // A stale or planted file (or link) of that name goes first; `create_new` then never
    // follows a link.
    let _ = fs::remove_file(&tmp);
    let result = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
        .and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    } else if let Some(dir) = path.parent() {
        sync_dir(dir);
    }
    result
}

fn sync_dir(dir: &Path) {
    if let Ok(d) = fs::File::open(dir) {
        let _ = d.sync_all();
    }
}

/// A folder (and its parents) with mode 0700; an existing folder loses its group
/// and other bits.
fn private_dir(dir: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let m = fs::symlink_metadata(dir)?;
    if m.is_dir() && m.permissions().mode() & 0o077 != 0 {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// For the fuzz target: a journal text is untrusted. What parses names only safe
/// paths, and written again it parses to the same journal.
#[doc(hidden)]
pub fn check_journal_text(backend: &str, text: &str) {
    if let Some(j) = parse_journal(text, backend) {
        for op in &j.ops {
            let paths: Vec<&Path> = match op {
                Op::Mkdir(_, d) => vec![d],
                Op::Rename(_, f, t) => vec![f, t],
            };
            for p in paths {
                assert!(p.is_relative());
                assert!(p.components().all(|c| matches!(c, Component::Normal(_))));
            }
        }
        assert_eq!(parse_journal(&journal_text(backend, &j), backend), Some(j));
    }
}

// ---- failure injection (tests) ----

/// Counts the steps of a move and, in a test, stops at one of them: as an error
/// of the system (the move rolls back) or as a death of the process (nothing runs
/// after it).
#[derive(Debug, Default)]
pub(crate) struct Inject {
    at: Option<usize>,
    crash: bool,
    seen: usize,
    /// The free space the copy sees, instead of the file system's (tests).
    free: Option<u64>,
    /// At the step, the process kills itself (`SIGKILL`) instead (tests).
    #[cfg(test)]
    kill: bool,
}

impl Inject {
    pub(crate) fn none() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub(crate) fn at(step: usize, crash: bool) -> Self {
        Self {
            at: Some(step),
            crash,
            ..Self::default()
        }
    }

    /// A run whose process is killed at `step`.
    #[cfg(test)]
    pub(crate) fn kill_at(step: usize) -> Self {
        Self {
            at: Some(step),
            kill: true,
            ..Self::default()
        }
    }

    /// A run that sees only `bytes` of free space and stops nowhere else.
    #[cfg(test)]
    pub(crate) fn free_space(bytes: u64) -> Self {
        Self {
            at: Some(usize::MAX),
            free: Some(bytes),
            ..Self::default()
        }
    }

    fn active(&self) -> bool {
        self.at.is_some()
    }

    fn step(&mut self) -> Result<(), Stop> {
        let here = self.seen;
        self.seen += 1;
        #[cfg(test)]
        if self.kill && self.at == Some(here) {
            // SAFETY: a plain system call; nothing runs after it.
            unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
        }
        match self.at {
            Some(n) if n == here => Err(if self.crash {
                Stop::Crash
            } else {
                Stop::Io(io::Error::other("injected"))
            }),
            _ => Ok(()),
        }
    }

    fn step_after_marker(&mut self) -> Result<(), Stop> {
        self.step().map_err(|_| Stop::Crash)
    }

    #[cfg(test)]
    pub(crate) fn steps_seen(&self) -> usize {
        self.seen
    }
}

#[cfg(test)]
mod tests;
