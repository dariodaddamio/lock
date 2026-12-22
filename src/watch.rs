//! Shell commands and other tools that cannot be replayed. A command cannot be checked
//! before it runs the way an edit can, because a script decides at run time what it
//! writes. So lock checks what the call did instead. Before an agent runs one, lock
//! copies every file that holds a lock, the lock configuration, the hook files, the
//! agent settings in the home folder, and git's `core.hooksPath` into the git
//! directory. After the call, it compares them. A locked region that changed without
//! an approval is put back, an approval record the call wrote is removed, a setting
//! that turns hooks off is restored, and the agent is told why. lock's own state in the
//! git directory and the git hooks are copied too, and any change the call made to them
//! is undone before the call is judged. A command that runs in the background keeps its
//! copy until the turn ends and is checked then. The copies are removed when the call
//! ends, or when the agent's turn ends.
//!
//! The copies sit in the git directory, which the call can write. So each copy has a
//! seal, a fingerprint of all of its files, kept outside the repository. A copy whose
//! seal does not match, or that lost its seal or its files, tells lock nothing it can
//! trust: lock then puts locked text back to the last commit and drops open in-chat
//! tickets instead of judging the call against the copy.

use crate::ask;
use crate::guard;
use crate::head;
use crate::hook::{HOOK_CONFIGS, canonical_existing, common_dir, protected_dirs};
use crate::install::{ensure_git_hook, husky_scripts, keeps_check, up_to_check};
use crate::pending;
use crate::regions::{
    Guarded, decode, hash, keep_guarded, regions, splice, supports_markers, text_left,
};
use crate::repo::{
    APPROVALS, Approval, FILE_LOCKS, Records, View, WHOLE_FILE, added_approvals,
    committed_approvals, disk_approvals, epoch_seconds, git, git_dir, git_text, lock_state,
    parse_approval, parse_file_locks, unsupported_among, violations, violations_to_repair,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// A copy older than this belongs to a command that never reported back.
const STALE_SECONDS: u64 = 6 * 60 * 60;
/// No host runs a foreground command this long (Claude Code stops one after 10
/// minutes), so a foreground snapshot older than this belongs to a call that ended.
const FOREGROUND_SECONDS: u64 = 30 * 60;
const MANIFEST: &str = "manifest.json";
/// Agents running at once in one repository queue here; each check holds the lock briefly.
/// It stays under the hook's own watchdog (`hook::WATCHDOG_SECONDS`), so a check that
/// waits too long says why instead of only that it took too long.
pub(crate) const SYNCHRONIZE_WAIT_SECONDS: u64 = 40;

/// Held for one hook transaction, including approval recording and snapshot cleanup.
/// The OS releases it on process exit; never unlink this shared coordination file.
pub fn synchronize(root: &Path) -> Result<File, String> {
    let directory = git_dir(root).join("lock");
    fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.join("watch.lock"))
        .map_err(|error| format!("could not open snapshot coordination: {error}"))?;
    let deadline = Instant::now() + Duration::from_secs(SYNCHRONIZE_WAIT_SECONDS);
    loop {
        match fs2::FileExt::try_lock_exclusive(&file) {
            Ok(()) => {
                crate::trace::step("snapshot lock taken");
                return Ok(file);
            }
            Err(error) if error.raw_os_error() == fs2::lock_contended_error().raw_os_error() => {
                if Instant::now() >= deadline {
                    return Err(format!(
                        "another agent's lock check on this repository was still running after \
                         {SYNCHRONIZE_WAIT_SECONDS} s, so this call was not checked and was blocked; \
                         run it again"
                    ));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => return Err(format!("could not synchronize locked snapshots: {error}")),
        }
    }
}

fn runs(root: &Path) -> PathBuf {
    git_dir(root).join("lock").join("runs")
}

fn marker_dir(root: &Path) -> PathBuf {
    let canonical = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    std::env::temp_dir()
        .join("lock-runs")
        .join(&hash(canonical.to_string_lossy().as_bytes())[..12])
}

fn marker(root: &Path, snapshot: &str) -> PathBuf {
    marker_dir(root).join(snapshot)
}

#[cfg(unix)]
fn file_mode(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .ok()
        .map(|metadata| metadata.permissions().mode())
}

#[cfg(not(unix))]
fn file_mode(_path: &Path) -> Option<u32> {
    None
}

fn key(session: &str, command: &str) -> String {
    format!(
        "{}-{}",
        &hash(session.as_bytes())[..12],
        &hash(command.trim().as_bytes())[..16]
    )
}

fn walk(root: &Path, dir: &str, found: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(root.join(dir)) else {
        return;
    };
    for entry in entries.flatten() {
        let path = format!("{dir}/{}", entry.file_name().to_string_lossy());
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            walk(root, &path, found);
        } else {
            found.push(path);
        }
    }
}

fn hooks_and_head(root: &Path) -> (String, bool, Option<String>) {
    let hooks = git_text(root, &["rev-parse", "--git-path", "hooks"])
        .unwrap_or_else(|_| ".git/hooks".into());
    let hooks = PathBuf::from(hooks.trim().replace('\\', "/"));
    let husky = husky_scripts(&root.join(&hooks)).is_some();
    let script = if husky {
        hooks.with_file_name("pre-commit")
    } else {
        hooks.join("pre-commit")
    };
    (
        script.to_string_lossy().replace('\\', "/"),
        husky,
        head::head(root),
    )
}

fn is_pre_commit(path: &str) -> bool {
    path.ends_with("/pre-commit")
}

/// Every file whose change lock must check after a command. `worktree` lists the
/// files in the working tree that mention a marker.
fn watched(root: &Path, pre_commit: &str, worktree: &[String]) -> Result<Vec<String>, String> {
    let mut paths = View::marked_anywhere(root, worktree)?;
    paths.extend(
        parse_file_locks(fs::read(root.join(FILE_LOCKS)).ok().as_deref()).unwrap_or_default(),
    );
    walk(root, ".locks", &mut paths);
    paths.extend(HOOK_CONFIGS.map(String::from));
    paths.push(pre_commit.to_string());
    paths.sort();
    paths.dedup();
    Ok(paths)
}

/// lock's own state and the git hooks, which no agent call may change: every file in
/// the protected folders except the snapshots, the coordination lock, and the commit
/// hook, which is watched with the repository's files.
fn state_files(root: &Path, dirs: &[PathBuf], pre_commit: &str) -> Vec<PathBuf> {
    let snapshots = canonical_existing(&runs(root));
    let skipped: Vec<PathBuf> = [
        git_dir(root).join("lock").join("watch.lock"),
        root.join(pre_commit),
    ]
    .iter()
    .filter_map(|path| canonical_existing(path))
    .collect();
    let mut found = Vec::new();
    for dir in dirs {
        collect(dir, snapshots.as_deref(), &mut found);
    }
    found.retain(|path| !skipped.contains(path));
    found.sort();
    found.dedup();
    found
}

fn collect(dir: &Path, skip: Option<&Path>, found: &mut Vec<PathBuf>) {
    if dir.is_file() {
        found.push(dir.to_path_buf());
        return;
    }
    if skip.is_some_and(|skip| dir.starts_with(skip)) {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            collect(&path, skip, found);
        } else {
            found.push(path);
        }
    }
}

/// The fingerprint of every file in a snapshot, or `None` when one cannot be read.
fn seal(dir: &Path) -> Option<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.file_name())
        .collect();
    names.sort();
    let mut digest = Sha256::new();
    for name in names {
        let bytes = fs::read(dir.join(&name)).ok()?;
        digest.update(name.to_string_lossy().as_bytes());
        digest.update([0]);
        digest.update((bytes.len() as u64).to_le_bytes());
        digest.update(&bytes);
    }
    Some(
        digest
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

/// The exact bytes of a file, fingerprinted. Unlike `regions::hash` it does not treat
/// CRLF and LF alike, because a copy must match its file byte for byte.
fn fingerprint(bytes: Option<&[u8]>) -> Option<String> {
    bytes.map(|bytes| {
        Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    })
}

/// A copy of the watched files that is made before the snapshot lock is taken, in a
/// private folder under `runs`. Copying is the slow part of the check before a call:
/// it asks git which files hold locks and reads every one. Doing it outside the lock
/// lets other agents' checks run meanwhile. The copy becomes a snapshot only in
/// `before`, under the lock, after it was checked against the files once more.
pub struct Prepared {
    root: PathBuf,
    dir: PathBuf,
    manifest: Map<String, Value>,
    /// Every file the copy was made from, with the fingerprint of what was read, or
    /// `None` when it did not exist.
    sources: Vec<(PathBuf, Option<String>)>,
    /// The files found in lock's own folders and in `.locks`, so a file that appears
    /// later is noticed too.
    listed: Vec<PathBuf>,
    /// Files in the working tree that mention a marker but cannot hold one.
    pub unsupported: Vec<String>,
    /// The seal of the finished copy, made before the lock too.
    seal: String,
    /// Snapshots that looked broken or stale when the copy was made; see `inspect`.
    suspects: Vec<String>,
    committed: bool,
}

impl Drop for Prepared {
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
}

const PREPARED_PREFIX: &str = ".prepared-";
/// A private copy older than this belongs to a check that was killed before it ended.
const PREPARED_STALE_SECONDS: u64 = 10 * 60;

/// The files a copy lists, besides the watched ones: lock's own state and the hooks,
/// and the lock configuration.
fn listing(root: &Path, dirs: &[PathBuf], pre_commit: &str) -> Vec<PathBuf> {
    let mut found = state_files(root, dirs, pre_commit);
    let mut locks = Vec::new();
    walk(root, ".locks", &mut locks);
    found.extend(locks.iter().map(|path| root.join(path)));
    found
}

/// Copies the watched files into a new private folder and seals the copy. Takes no
/// lock, so it may run while other checks change files; `Prepared::current` tells
/// whether they did.
pub fn prepare(root: &Path, session: &str, background: bool) -> Result<Prepared, String> {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|time| time.as_nanos())
        .unwrap_or_default();
    let dir = runs(root).join(format!("{PREPARED_PREFIX}{}-{nonce}", std::process::id()));
    fs::create_dir_all(&dir).map_err(|error| format!("could not copy locked files: {error}"))?;
    let mut prepared = Prepared {
        root: root.to_path_buf(),
        dir,
        manifest: Map::new(),
        sources: Vec::new(),
        listed: Vec::new(),
        unsupported: Vec::new(),
        seal: String::new(),
        suspects: inspect(root, SWEEP_PER_EVENT),
        committed: false,
    };
    crate::trace::step("prepare: inspected older snapshots");
    let dir = prepared.dir.clone();
    let (pre_commit, husky, head) = hooks_and_head(root);
    let worktree = View::Worktree.marked(root)?;
    prepared.unsupported = unsupported_among(root, &worktree);
    let watched = watched(root, &pre_commit, &worktree)?;
    crate::trace::step("prepare: listed watched files");
    let contents: Vec<Option<Vec<u8>>> = watched
        .iter()
        .map(|path| fs::read(root.join(path)).ok())
        .collect();
    // One git process reads every watched file as HEAD has it.
    let committed = match &head {
        Some(commit) => View::Commit(commit.clone()).read_all(root, &watched),
        None => vec![None; watched.len()],
    };
    let mut files = Map::new();
    let mut hashes = Map::new();
    for (index, ((path, bytes), at_head)) in
        watched.iter().zip(&contents).zip(&committed).enumerate()
    {
        let entry = match bytes {
            Some(bytes) if at_head.as_ref() == Some(bytes) => json!("HEAD"),
            Some(bytes) => {
                let name = index.to_string();
                fs::write(dir.join(&name), bytes)
                    .map_err(|error| format!("could not copy {path}: {error}"))?;
                json!(name)
            }
            None => Value::Null,
        };
        let print = fingerprint(bytes.as_deref());
        hashes.insert(path.clone(), json!(print));
        prepared.sources.push((root.join(path), print));
        files.insert(path.clone(), entry);
    }
    crate::trace::step("prepare: copied watched files");
    // Agent settings outside the repository, and core.hooksPath, which decide
    // whether lock runs at all.
    let mut external = Map::new();
    for (index, (path, _)) in guard::external().into_iter().enumerate() {
        let bytes = fs::read(&path).ok();
        let entry = match &bytes {
            Some(bytes) => {
                let name = format!("external-{index}");
                fs::write(dir.join(&name), bytes)
                    .map_err(|error| format!("could not copy {}: {error}", path.display()))?;
                json!(name)
            }
            None => Value::Null,
        };
        prepared
            .sources
            .push((path.clone(), fingerprint(bytes.as_deref())));
        external.insert(path.to_string_lossy().into_owned(), entry);
    }
    // lock's own state and the git hooks. No agent call may change them.
    let state_dirs = protected_dirs(root);
    let mut state = Map::new();
    for (index, path) in state_files(root, &state_dirs, &pre_commit)
        .into_iter()
        .enumerate()
    {
        let bytes = fs::read(&path).ok();
        prepared
            .sources
            .push((path.clone(), fingerprint(bytes.as_deref())));
        let Some(bytes) = bytes else {
            continue;
        };
        let name = format!("state-{index}");
        fs::write(dir.join(&name), bytes)
            .map_err(|error| format!("could not copy {}: {error}", path.display()))?;
        state.insert(path.to_string_lossy().into_owned(), json!(name));
    }
    // The local git configuration holds core.hooksPath; the global one is an
    // external file above.
    let config = git_dir(root).join("config");
    let config_bytes = fs::read(&config).ok();
    prepared
        .sources
        .push((config, fingerprint(config_bytes.as_deref())));
    prepared.listed = listing(root, &state_dirs, &pre_commit);
    crate::trace::step("prepare: copied settings and state");
    let (local, global) = guard::hooks_paths(root);
    let manifest = json!({
        "session": session,
        "started": epoch_seconds(),
        "background": background,
        "head": head,
        "preCommit": pre_commit,
        "husky": husky,
        "files": files,
        "hashes": hashes,
        "external": external,
        "state": state,
        "stateDirs": state_dirs
            .iter()
            .map(|dir| dir.to_string_lossy().into_owned())
            .collect::<Vec<_>>(),
        "hooksPath": [local, global],
        "askedBy": crate::card::requester().0,
        "agentSays": crate::card::requester().1,
        "owner": crate::owner::current(),
        "inProgress": in_progress(root),
        "index": index_state(root),
        "branch": branch(root),
        "preCommitMode": file_mode(&root.join(&pre_commit)),
    });
    fs::write(dir.join(MANIFEST), format!("{manifest:#}\n"))
        .map_err(|error| format!("could not copy locked files: {error}"))?;
    if let Value::Object(manifest) = manifest {
        prepared.manifest = manifest;
    }
    prepared.seal = seal(&dir).ok_or("could not seal the copy of locked files")?;
    Ok(prepared)
}

impl Prepared {
    /// Whether every file the copy was made from still holds what was copied, no file
    /// appeared in lock's folders, and HEAD and a merge in progress are as they were.
    /// Run under the snapshot lock, so no other check can change them until the copy
    /// is sealed.
    fn current(&self) -> bool {
        let root = &self.root;
        let field = |name: &str| self.manifest.get(name);
        let pre_commit = field("preCommit")
            .and_then(Value::as_str)
            .unwrap_or_default();
        self.sources
            .iter()
            .all(|(path, print)| fingerprint(fs::read(path).ok().as_deref()) == *print)
            && field("head") == Some(&json!(head::head(root)))
            && field("inProgress") == Some(&json!(in_progress(root)))
            && listing(root, &protected_dirs(root), pre_commit) == self.listed
    }

    /// Turns the copy into the snapshot `name`: names it and keeps its seal outside the
    /// repository. The seal covers the files, not the folder's name, so it still holds.
    fn commit(mut self, name: &str) -> Result<(), String> {
        let root = self.root.clone();
        let dir = runs(&root).join(name);
        // On Windows a virus scanner or indexer can hold a file that was just written,
        // and then the rename fails for a moment. A rename that keeps failing blocks
        // the call, like any other error.
        let mut tries = 0;
        while let Err(error) = fs::rename(&self.dir, &dir) {
            tries += 1;
            if tries == 20 {
                return Err(format!("could not copy locked files: {error}"));
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        self.committed = true;
        fs::create_dir_all(marker_dir(&root)).map_err(|error| error.to_string())?;
        fs::write(marker(&root, name), &self.seal)
            .map_err(|error| format!("could not write command marker: {error}"))
    }
}

/// Makes the snapshot of the watched files before an agent command runs. The caller
/// holds the snapshot lock. `prepared` holds the copies made before the lock was taken;
/// the one for this root is used if nothing changed since, and otherwise the copy is
/// made again here, under the lock.
/// A command that runs in the background reports back before it is done, so its copy
/// stays until the turn ends and is checked then. Files that still match HEAD are not
/// copied byte for byte; the settle step reads them from that commit instead.
pub fn before(
    root: &Path,
    session: &str,
    command: &str,
    background: bool,
    prepared: &mut Vec<Prepared>,
) -> Result<(), String> {
    crate::trace::step("before: start");
    let ready = prepared
        .iter()
        .position(|copy| copy.root == root)
        .map(|at| prepared.swap_remove(at));
    // A broken snapshot is settled and a stale one removed only here, under the lock,
    // and only after `open` verified it once more: while the copy was made, another
    // check may have been writing it.
    let messages = match &ready {
        Some(ready) => act_on(root, &ready.suspects)?,
        None => sweep(root, Some(SWEEP_PER_EVENT))?,
    };
    for message in messages {
        eprintln!("{message}");
    }
    crate::trace::step("before: swept");
    let name = key(session, command);
    // A snapshot with the same key belongs to an earlier run of the same command that
    // never reached its after-check, such as one that failed or was interrupted on a
    // host that sends no call id. Taking a new snapshot over it would make that run's
    // changes the new baseline, so it is settled first.
    // A broken one under the same key is settled like the sweep settles it, so it
    // cannot stand in the way of the new copy.
    match open(root, &name) {
        Found::Sealed(earlier) => {
            if let Some(message) = settle(root, &earlier)? {
                eprintln!("{message}");
            }
            discard(root, &name);
        }
        Found::Broken => {
            discard(root, &name);
            eprintln!("{}", fail_closed(root)?);
        }
        Found::Missing => {}
    }
    remove_abandoned_copies(root);
    let ready = ready.filter(Prepared::current);
    crate::trace::step(if ready.is_some() {
        "before: copy made before the lock is current"
    } else {
        "before: copying under the lock"
    });
    let ready = match ready {
        Some(ready) => ready,
        None => prepare(root, session, background)?,
    };
    ready.commit(&name)?;
    crate::trace::step("before: sealed");
    Ok(())
}

struct Snapshot {
    dir: PathBuf,
    manifest: Value,
}

impl Snapshot {
    fn load(dir: PathBuf) -> Option<Snapshot> {
        let manifest = serde_json::from_slice(&fs::read(dir.join(MANIFEST)).ok()?).ok()?;
        Some(Snapshot { dir, manifest })
    }

    fn field(&self, name: &str) -> Option<&str> {
        self.manifest.get(name).and_then(Value::as_str)
    }

    fn files(&self) -> Vec<String> {
        self.manifest
            .get("files")
            .and_then(Value::as_object)
            .map(|files| files.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// `None` when the file was not watched; `Some(None)` when it did not exist.
    /// A `"HEAD"` entry means the file matched the snapshot's commit, so the bytes
    /// come from that commit instead of a copy.
    fn read(&self, root: &Path, path: &str) -> Result<Option<Option<Vec<u8>>>, String> {
        let Some(entry) = self.manifest.get("files").and_then(|files| files.get(path)) else {
            return Ok(None);
        };
        let Some(name) = entry.as_str() else {
            return Ok(Some(None));
        };
        if name == "HEAD" {
            let Some(commit) = self.field("head") else {
                return Ok(Some(None));
            };
            // The snapshot keeps the fingerprint of each file it took from HEAD. A file
            // that still matches it holds those same bytes, and reading it is much
            // faster than starting git. A snapshot made by an older lock has none.
            let now = fs::read(root.join(path)).ok();
            let recorded = self
                .manifest
                .get("hashes")
                .and_then(|hashes| hashes.get(path))
                .and_then(Value::as_str);
            if now.is_some()
                && recorded.is_some()
                && fingerprint(now.as_deref()).as_deref() == recorded
            {
                return Ok(Some(now));
            }
            return Ok(Some(git(root, &["show", &format!("{commit}:{path}")]).ok()));
        }
        fs::read(self.dir.join(name))
            .map(|bytes| Some(Some(bytes)))
            .map_err(|error| format!("could not read snapshot copy of {path}: {error}"))
    }

    /// Who ran the command this snapshot was taken for, as the check before it heard.
    fn requester(&self) -> (Option<&str>, Option<&str>) {
        match self.field("askedBy") {
            Some(asked_by) => (Some(asked_by), self.field("agentSays")),
            None => crate::card::requester(),
        }
    }

    fn fresh(&self) -> bool {
        let started = self.manifest.get("started").and_then(Value::as_u64);
        started.is_some_and(|at| epoch_seconds().saturating_sub(at) < STALE_SECONDS)
    }

    /// Whether the command this snapshot was taken for may still be running. Not when
    /// the agent that ran it has exited. Not when it ran in the foreground longer ago
    /// than any host lets a foreground command run: the call ended, and its check after
    /// never came because another hook denied it or the agent was stopped. A snapshot
    /// from an older lock records no agent, so only its age counts.
    fn running(&self) -> bool {
        if !self.fresh() {
            return false;
        }
        let age = self
            .manifest
            .get("started")
            .and_then(Value::as_u64)
            .map_or(u64::MAX, |at| epoch_seconds().saturating_sub(at));
        match self.manifest.get("owner").filter(|owner| !owner.is_null()) {
            Some(owner) => {
                crate::owner::alive(owner) != Some(false)
                    && (self.manifest.get("background") == Some(&Value::Bool(true))
                        || age < FOREGROUND_SECONDS)
            }
            None => age < FOREGROUND_SECONDS,
        }
    }

    fn name(&self) -> String {
        self.dir
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }

    /// Writes a manifest that lock itself changed, and seals the copy again.
    fn save(&self, root: &Path) {
        if fs::write(self.dir.join(MANIFEST), format!("{:#}\n", self.manifest)).is_ok()
            && let Some(seal) = seal(&self.dir)
        {
            let _ = fs::write(marker(root, &self.name()), seal);
        }
    }
}

/// What lock finds under one snapshot name.
enum Found {
    /// No copy and no seal: no call is tracked under this name.
    Missing,
    /// A copy that matches its seal.
    Sealed(Snapshot),
    /// A copy that changed, or lost its seal or its files, after lock made it.
    Broken,
}

fn open(root: &Path, name: &str) -> Found {
    let dir = runs(root).join(name);
    let recorded = fs::read_to_string(marker(root, name)).ok();
    if recorded.is_none() && !dir.exists() {
        return Found::Missing;
    }
    match (recorded, Snapshot::load(dir.clone())) {
        (Some(recorded), Some(snapshot)) if seal(&dir).as_deref() == Some(recorded.trim()) => {
            Found::Sealed(snapshot)
        }
        _ => Found::Broken,
    }
}

/// Snapshot folders that were discarded under the snapshot lock and wait to be deleted
/// after it is released. Deleting a folder of copies is slow on a busy disk, and once
/// it has a private name no check reads it.
static TRASH: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

fn discard(root: &Path, name: &str) {
    let _ = fs::remove_file(marker(root, name));
    let dir = runs(root).join(name);
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|time| time.as_nanos())
        .unwrap_or_default();
    let trash = runs(root).join(format!(
        "{PREPARED_PREFIX}discarded-{}-{nonce}",
        std::process::id()
    ));
    match fs::rename(&dir, &trash) {
        Ok(()) => TRASH
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .push(trash),
        Err(_) => {
            let _ = fs::remove_dir_all(&dir);
        }
    }
}

/// Deletes the discarded snapshot folders. Call after the snapshot lock is released.
pub fn empty_trash() {
    let trash = std::mem::take(&mut *TRASH.lock().unwrap_or_else(|poison| poison.into_inner()));
    for dir in trash {
        let _ = fs::remove_dir_all(dir);
    }
}

/// Every snapshot name, from the copies in the git directory and from the seals.
fn names(root: &Path) -> Vec<String> {
    let mut found: Vec<String> = [runs(root), marker_dir(root)]
        .iter()
        .filter_map(|dir| fs::read_dir(dir).ok())
        .flat_map(|entries| entries.flatten())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with(PREPARED_PREFIX))
        .collect();
    found.sort();
    found.dedup();
    found
}

fn sealed(root: &Path) -> Vec<Snapshot> {
    names(root)
        .iter()
        .filter_map(|name| match open(root, name) {
            Found::Sealed(snapshot) => Some(snapshot),
            _ => None,
        })
        .collect()
}

/// How many snapshots each check before a call verifies. Verifying one reads every file
/// in it, and a repository can hold many: each call that another hook denied leaves
/// one until the agent's turn ends, and each background command keeps one until then.
/// Verifying them all on every call made each check slower than the last.
const SWEEP_PER_EVENT: usize = 4;

/// Verifies the snapshots that were verified longest ago, up to `limit`, and returns
/// the names of those that are broken or stale. It only reads, so it runs without the
/// lock; `act_on` deals with what it found. Each snapshot's seal file records, in its
/// modified time, when it was last verified, so every snapshot comes up in turn. A
/// snapshot is also verified whenever it is used.
fn inspect(root: &Path, limit: usize) -> Vec<String> {
    let checked = |name: &String| {
        fs::metadata(marker(root, name))
            .and_then(|metadata| metadata.modified())
            .ok()
    };
    let mut order: Vec<_> = names(root)
        .into_iter()
        .map(|name| (checked(&name), name))
        .collect();
    order.sort();
    let mut suspects = Vec::new();
    for (_, name) in order.into_iter().take(limit) {
        match open(root, &name) {
            Found::Sealed(snapshot) if snapshot.running() => {
                let _ = OpenOptions::new()
                    .write(true)
                    .open(marker(root, &name))
                    .and_then(|file| file.set_modified(std::time::SystemTime::now()));
            }
            Found::Missing => {}
            _ => suspects.push(name),
        }
    }
    suspects
}

/// Under the lock: settles each suspect that is still broken the only safe way, see
/// `fail_closed`, and removes each that is stale.
fn act_on(root: &Path, suspects: &[String]) -> Result<Vec<String>, String> {
    let mut messages = Vec::new();
    for name in suspects {
        match open(root, name) {
            Found::Broken => {
                discard(root, name);
                messages.push(fail_closed(root)?);
            }
            Found::Sealed(snapshot) if !snapshot.running() => discard(root, name),
            _ => {}
        }
    }
    Ok(messages)
}

/// `inspect` and `act_on` in one go, for a caller that already holds the lock. Private
/// copies left by a check that was killed are removed here too.
fn sweep(root: &Path, limit: Option<usize>) -> Result<Vec<String>, String> {
    let messages = act_on(root, &inspect(root, limit.unwrap_or(usize::MAX)))?;
    remove_abandoned_copies(root);
    Ok(messages)
}

/// Removes private copies left by a check that was killed before it ended.
fn remove_abandoned_copies(root: &Path) {
    if let Ok(entries) = fs::read_dir(runs(root)) {
        for entry in entries.flatten() {
            let old = entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .ok()
                .and_then(|at| at.elapsed().ok())
                .is_some_and(|age| age.as_secs() > PREPARED_STALE_SECONDS);
            if old
                && entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(PREPARED_PREFIX)
            {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

/// The snapshots that say they belong to `session`. Only each manifest is read, which
/// is cheap however many snapshots there are; the caller verifies each one it uses
/// with `open`. A snapshot whose manifest was changed to hide its session is found
/// broken by the full sweep at the end of each turn.
fn of_session(root: &Path, session: &str) -> Vec<String> {
    names(root)
        .into_iter()
        .filter(|name| {
            fs::read(runs(root).join(name).join(MANIFEST))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                .is_some_and(|manifest| {
                    manifest.get("session").and_then(Value::as_str) == Some(session)
                })
        })
        .collect()
}

/// Removes every copy of a session whose turn has ended, so none of its commands is
/// still running. Stale copies of other sessions go in `inspect`'s turn.
pub fn prune(root: &Path, session: &str) {
    for name in of_session(root, session) {
        if let Found::Sealed(_) = open(root, &name) {
            discard(root, &name);
        }
    }
}

/// Copies of agent commands that are running now.
fn running(root: &Path) -> Vec<Snapshot> {
    sealed(root).into_iter().filter(Snapshot::running).collect()
}

/// Removes the snapshots of calls that have ended: their agent exited, or they ran in
/// the foreground longer than any host allows. Their check after the call will never
/// come, and keeping them would make a person's `lock approve` wait for nothing.
/// Broken snapshots are left for the sweep before an agent call, which settles them.
/// Returns how many were removed.
pub fn remove_finished(root: &Path) -> Result<usize, String> {
    let _guard = synchronize(root)?;
    let mut removed = 0;
    for name in names(root) {
        if let Found::Sealed(snapshot) = open(root, &name)
            && !snapshot.running()
        {
            discard(root, &name);
            removed += 1;
        }
    }
    drop(_guard);
    empty_trash();
    Ok(removed)
}

/// Whether an agent command may be running in this repository now. A broken copy
/// counts, because its command may still be running.
pub fn agent_running(root: &Path) -> bool {
    names(root).iter().any(|name| match open(root, name) {
        Found::Sealed(snapshot) => snapshot.running(),
        Found::Broken => true,
        Found::Missing => false,
    })
}

/// Adds a record that a person approved to every running copy, so the check after an
/// agent command does not take it for the command's own work.
pub fn keep(root: &Path, file: &str) {
    let Ok(bytes) = fs::read(root.join(file)) else {
        return;
    };
    for mut snapshot in running(root) {
        let name = format!("kept-{}", &hash(file.as_bytes())[..12]);
        if fs::write(snapshot.dir.join(&name), &bytes).is_err() {
            continue;
        }
        if let Some(files) = snapshot
            .manifest
            .get_mut("files")
            .and_then(Value::as_object_mut)
        {
            files.insert(file.to_string(), json!(name));
        }
        snapshot.save(root);
    }
}

/// Takes a settings file outside the repository, as a person just wrote it with
/// `lock approve`, into every running copy, so the check after an agent command does
/// not put it back as the command's own change.
pub fn keep_setting(root: &Path, path: &str) {
    let bytes = fs::read(path).ok();
    for mut snapshot in running(root) {
        let entry = match &bytes {
            Some(bytes) => {
                let name = format!("external-kept-{}", &hash(path.as_bytes())[..12]);
                if fs::write(snapshot.dir.join(&name), bytes).is_err() {
                    continue;
                }
                json!(name)
            }
            None => Value::Null,
        };
        let Some(external) = snapshot
            .manifest
            .get_mut("external")
            .and_then(Value::as_object_mut)
        else {
            continue;
        };
        if !external.contains_key(path) {
            continue;
        }
        external.insert(path.to_string(), entry);
        snapshot.save(root);
    }
}

/// Adds a change that lock itself made to its own state, such as an in-chat ticket or
/// a pending proposal, to every running copy, so the check after an agent command does
/// not undo it as the command's own work.
pub fn keep_state(root: &Path, file: &Path) {
    let Some(file) = canonical_existing(file) else {
        return;
    };
    let path = file.to_string_lossy().into_owned();
    let bytes = fs::read(&file).ok();
    for mut snapshot in running(root) {
        let entry = match &bytes {
            Some(bytes) => {
                let name = format!("state-kept-{}", &hash(path.as_bytes())[..12]);
                if fs::write(snapshot.dir.join(&name), bytes).is_err() {
                    continue;
                }
                Some(json!(name))
            }
            None => None,
        };
        let Some(state) = snapshot
            .manifest
            .get_mut("state")
            .and_then(Value::as_object_mut)
        else {
            continue;
        };
        match entry {
            Some(entry) => state.insert(path.clone(), entry),
            None => state.remove(&path),
        };
        snapshot.save(root);
    }
}

fn in_progress(root: &Path) -> bool {
    let dir = git_dir(root);
    [
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "rebase-merge",
        "rebase-apply",
    ]
    .iter()
    .any(|name| dir.join(name).exists())
}

fn index_state(root: &Path) -> Option<String> {
    let index = fs::metadata(git_dir(root).join("index")).ok()?;
    let changed = index.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some(format!("{} {}", index.len(), changed.as_nanos()))
}

fn put(root: &Path, path: &str, bytes: Option<&[u8]>) -> Result<(), String> {
    let full = root.join(path);
    match bytes {
        Some(bytes) => {
            if let Some(dir) = full.parent() {
                let _ = fs::create_dir_all(dir);
            }
            fs::write(&full, bytes).map_err(|error| format!("could not restore {path}: {error}"))
        }
        None if full.exists() => {
            fs::remove_file(&full).map_err(|error| format!("could not remove {path}: {error}"))
        }
        None => Ok(()),
    }
}

fn count(bytes: Option<&[u8]>, needle: &str) -> usize {
    bytes.map_or(0, |bytes| {
        String::from_utf8_lossy(bytes).matches(needle).count()
    })
}

fn fetched(root: &Path) -> Result<Vec<String>, String> {
    let refs = git_text(
        root,
        &[
            "for-each-ref",
            "--format=%(objectname) %(refname)",
            "refs/remotes",
        ],
    )?;
    let logs = common_dir(&git_dir(root)).join("logs");
    Ok(refs
        .lines()
        .filter_map(|line| line.split_once(' '))
        .filter_map(|(tip, name)| match fs::read_to_string(logs.join(name)) {
            Ok(log) => log
                .lines()
                .rev()
                .find(|entry| !entry.ends_with("update by push"))
                .and_then(|entry| entry.split(' ').nth(1))
                .filter(|commit| git(root, &["cat-file", "-e", commit]).is_ok())
                .map(str::to_string),
            Err(_) => Some(tip.to_string()),
        })
        .collect())
}

fn branch(root: &Path) -> Option<String> {
    let head = fs::read_to_string(git_dir(root).join("HEAD")).ok()?;
    head.strip_prefix("ref: ")
        .map(|name| name.trim().to_string())
}

struct HeadMove<'a> {
    root: &'a Path,
    snapshot: &'a Snapshot,
    old: Option<String>,
    clean: Option<bool>,
    known: Option<HashSet<String>>,
}

impl HeadMove<'_> {
    fn new<'a>(root: &'a Path, snapshot: &'a Snapshot) -> HeadMove<'a> {
        HeadMove {
            root,
            snapshot,
            old: snapshot.field("head").map(str::to_string),
            clean: None,
            known: None,
        }
    }

    fn known(&mut self) -> Result<&HashSet<String>, String> {
        if self.known.is_none() {
            let mut known = pending::remembered_approvals(self.root);
            let mut revs = fetched(self.root)?;
            revs.extend(self.old.clone());
            let revs: Vec<&str> = revs.iter().map(String::as_str).collect();
            let committed = committed_approvals(self.root, &revs)?;
            known.extend(committed.iter().map(Approval::print));
            for path in self.snapshot.files() {
                if path.starts_with(&format!("{APPROVALS}/"))
                    && let Some(bytes) = self.snapshot.read(self.root, &path)?.flatten()
                    && let Ok(record) = parse_approval(&path, &bytes)
                {
                    known.insert(record.print());
                }
            }
            self.known = Some(known);
        }
        Ok(self.known.get_or_insert_default())
    }

    fn unknown_approvals(&mut self, from: &str, to: &View) -> Result<Vec<String>, String> {
        let added = added_approvals(self.root, from, to)?;
        if added.is_empty() {
            return Ok(Vec::new());
        }
        let known = self.known()?;
        Ok(added
            .into_iter()
            .filter(|(_, record)| !record.as_ref().is_some_and(|r| known.contains(&r.print())))
            .map(|(path, _)| path)
            .collect())
    }

    fn check(&mut self, old: &str, new: &str) -> Result<bool, String> {
        let base = git_text(self.root, &["merge-base", old, new])?;
        let head = View::Commit("HEAD".into());
        Ok(violations(self.root, &head, &base)?.is_empty()
            && self.unknown_approvals(&base, &head)?.is_empty())
    }

    fn is_clean(&mut self) -> bool {
        if let Some(clean) = self.clean {
            return clean;
        }
        let new = git_text(self.root, &["rev-parse", "--verify", "-q", "HEAD"]).ok();
        let clean = match (self.old.clone(), new) {
            (Some(old), Some(new)) if old != new => self.check(&old, &new).unwrap_or(false),
            _ => true,
        };
        self.clean = Some(clean);
        clean
    }

    fn brought(&mut self, path: &str, now: Option<&[u8]>) -> bool {
        self.old.is_some()
            && head::head(self.root) != self.old
            && as_committed(self.root, path, self.old.as_deref(), now)
            && self.is_clean()
    }
}

/// Whether `to` is a state the command may leave a lock in: unchanged, approved, or
/// the state it has in HEAD after a clean move of HEAD, such as a checkout or a pull.
struct Judge<'a> {
    root: &'a Path,
    records: Records<'a>,
    head: HeadMove<'a>,
    head_files: HashMap<String, Option<Vec<u8>>>,
}

impl Judge<'_> {
    fn returned_to_head(&mut self, path: &str, now: Option<&[u8]>) -> bool {
        as_committed(self.root, path, self.head.old.as_deref(), now) && self.head.is_clean()
    }

    fn head_state(&mut self, path: &str, id: &str) -> Option<String> {
        let root = self.root;
        let bytes = self
            .head_files
            .entry(path.to_string())
            .or_insert_with(|| git(root, &["show", &format!("HEAD:{path}")]).ok())
            .clone()?;
        lock_state(path, id, &bytes)
    }

    fn allows(&mut self, path: &str, id: &str, from: Option<&str>, to: Option<&str>) -> bool {
        if self.records.allow(path, id, from, to).unwrap_or(false) {
            return true;
        }
        to.is_some() && self.head_state(path, id).as_deref() == to && self.head.is_clean()
    }
}

/// Checks and repairs what an agent command changed. Returns a message for the agent
/// when lock put something back.
/// At the end of a turn: checks each background command of the session.
pub fn settle_background(root: &Path, session: &str) -> Result<Option<String>, String> {
    // The turn ends once, so every snapshot is verified here, whatever order `inspect`
    // would pick: the order comes from a file's modified time, which an agent can set.
    let mut messages = sweep(root, None)?;
    for name in of_session(root, session) {
        let Found::Sealed(snapshot) = open(root, &name) else {
            continue;
        };
        let result = settle(root, &snapshot);
        discard(root, &snapshot.name());
        messages.extend(result?);
    }
    Ok((!messages.is_empty()).then(|| {
        messages.join(
            "

",
        )
    }))
}

pub fn after(root: &Path, session: &str, command: &str) -> Result<Option<String>, String> {
    let snapshot_key = key(session, command);
    let snapshot = match open(root, &snapshot_key) {
        Found::Missing => return Ok(None),
        Found::Broken => {
            discard(root, &snapshot_key);
            return fail_closed(root).map(Some);
        }
        Found::Sealed(snapshot) => snapshot,
    };
    crate::trace::step("after: opened snapshot");
    let result = settle(root, &snapshot);
    crate::trace::step("after: settled");
    let result = match result {
        Err(error) => recover_deleted(root).map(|restored| {
            Some(format!(
                "{}\n\nlock could not read its snapshot: {error}",
                restored.map_or_else(
                    || "lock could not verify this call against its original snapshot".into(),
                    |list| format!("lock put the locked text back to the last commit: {list}.")
                )
            ))
        }),
        other => other,
    };
    discard(root, &snapshot_key);
    result
}

/// A snapshot that changed or went missing during a call cannot say what the call
/// changed, so lock assumes the worst: locked text that no approval covers goes back
/// to the last commit, open in-chat tickets are dropped, and the commit hook is put
/// back. Nothing the call wrote is trusted.
fn fail_closed(root: &Path) -> Result<String, String> {
    ask::drop_tickets(root);
    pending::forget_approvals(root);
    let restored = recover_deleted(root)?;
    Ok(format!(
        "lock: its snapshot of this call was changed or deleted while the call ran, so lock cannot tell what the call changed. It dropped open approval prompts and put locked text that no approval covers back to the last commit{}. Do not touch lock's files in the git directory. Ask the user to run `lock check`.",
        restored
            .map(|list| format!(" ({list})"))
            .unwrap_or_default()
    ))
}

fn restore_unreadable(root: &Path) -> Result<Vec<String>, String> {
    let mut restored = Vec::new();
    let head = View::Commit("HEAD".into());
    if git(root, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_err() {
        return Ok(restored);
    }
    if parse_file_locks(fs::read(root.join(FILE_LOCKS)).ok().as_deref()).is_err() {
        put(root, FILE_LOCKS, head.read(root, FILE_LOCKS).as_deref())?;
        restored.push(FILE_LOCKS.to_string());
    }
    let marked = head.marked(root)?;
    let unreadable =
        |path: &str, bytes: &[u8]| !bytes.contains(&0) && regions(path, &decode(bytes).0).is_err();
    for (path, committed) in marked.iter().zip(head.read_all(root, &marked)) {
        let now = fs::read(root.join(path)).ok();
        let Some(committed) = committed.filter(|bytes| now.as_ref() != Some(bytes)) else {
            continue;
        };
        if unreadable(path, &committed) || now.is_some_and(|now| unreadable(path, &now)) {
            put(root, path, Some(&committed))?;
            restored.push(format!("{path} (broken markers)"));
        }
    }
    Ok(restored)
}

fn recover_deleted(root: &Path) -> Result<Option<String>, String> {
    let mut restored = restore_unreadable(root)?;
    let problems = violations_to_repair(root)?;
    for problem in problems {
        if problem.before.id == WHOLE_FILE && problem.after.is_none() {
            let list = fs::read(root.join(FILE_LOCKS)).ok();
            let mut files = parse_file_locks(list.as_deref())?;
            files.push(problem.before.path.clone());
            let text = format!("{:#}\n", json!({ "files": files }));
            put(root, FILE_LOCKS, Some(text.as_bytes()))?;
        }
        let head = View::Commit("HEAD".into()).read(root, &problem.before.path);
        let full = root.join(&problem.before.path);
        let bytes = match (
            problem.before.id.as_str(),
            head.as_deref(),
            fs::read(&full).ok(),
        ) {
            (WHOLE_FILE, Some(head), _) => head.to_vec(),
            (id, Some(head), Some(current)) => {
                splice(&problem.before.path, head, &current, &[id]).unwrap_or_else(|| head.to_vec())
            }
            (_, Some(head), None) => head.to_vec(),
            _ => continue,
        };
        put(root, &problem.before.path, Some(&bytes))?;
        restored.push(format!("{} :: {}", problem.before.path, problem.before.id));
    }
    ensure_git_hook(root)?;
    Ok((!restored.is_empty()).then(|| restored.join(", ")))
}

/// Puts lock's own state and the git hooks back as the snapshot has them. It runs
/// before anything is judged, so a ticket or a record that the call wrote grants
/// nothing. Returns what it put back.
fn restore_state(root: &Path, snapshot: &Snapshot) -> Result<Vec<String>, String> {
    let recorded = snapshot
        .manifest
        .get("state")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let dirs: Vec<PathBuf> = snapshot
        .manifest
        .get("stateDirs")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(PathBuf::from)
        .collect();
    let pre_commit = snapshot.field("preCommit").unwrap_or_default();
    let mut paths = state_files(root, &dirs, pre_commit);
    paths.extend(recorded.keys().map(PathBuf::from));
    paths.sort();
    paths.dedup();
    let base = canonical_existing(root).unwrap_or_else(|| root.to_path_buf());
    let git = canonical_existing(&git_dir(root));
    let old_head = snapshot.field("head");
    let mut changed = Vec::new();
    for path in paths {
        let key = path.to_string_lossy();
        let before = recorded
            .get(key.as_ref())
            .and_then(Value::as_str)
            .map(|name| fs::read(snapshot.dir.join(name)))
            .transpose()
            .map_err(|error| format!("could not read snapshot copy of {key}: {error}"))?;
        let now = fs::read(&path).ok();
        if before == now {
            continue;
        }
        // A hooks folder inside the working tree, such as one that core.hooksPath
        // points to, holds tracked files that a checkout or a pull updates. A file that
        // git put where its commit has it is not the call's own work.
        let tracked = path
            .strip_prefix(&base)
            .ok()
            .filter(|_| !git.as_ref().is_some_and(|git| path.starts_with(git)))
            .map(|rel| rel.to_string_lossy().replace('\\', "/"));
        if tracked.is_some_and(|rel| as_committed(root, &rel, old_head, now.as_deref())) {
            continue;
        }
        match &before {
            Some(bytes) => {
                if let Some(dir) = path.parent() {
                    let _ = fs::create_dir_all(dir);
                }
                fs::write(&path, bytes)
            }
            None => fs::remove_file(&path),
        }
        .map_err(|error| format!("could not restore {key}: {error}"))?;
        let shown = path.strip_prefix(&base).unwrap_or(&path);
        changed.push(shown.to_string_lossy().replace('\\', "/"));
    }
    Ok(changed)
}

/// Whether a tracked file is as git has it after a call: it holds its content at
/// HEAD, or it is gone because HEAD moved away from the commit that had it. This is
/// the state that a checkout, a pull, or a merge leaves, and returning a file to its
/// committed state is allowed, as it is for locked text.
fn as_committed(root: &Path, rel: &str, old_head: Option<&str>, now: Option<&[u8]>) -> bool {
    let at = |commit: &str| git(root, &["show", &format!("{commit}:{rel}")]).ok();
    match now {
        Some(now) => at("HEAD").is_some_and(|committed| hash(&committed) == hash(now)),
        None => at("HEAD").is_none() && old_head.is_some_and(|old| at(old).is_some()),
    }
}

fn settle(root: &Path, snapshot: &Snapshot) -> Result<Option<String>, String> {
    // lock's own state goes back first, whatever else the call did.
    let state = restore_state(root, snapshot)?;
    let state_note = (!state.is_empty()).then(|| {
        format!(
            "lock: this command changed {}, which holds lock's own state or the git hooks, so lock put it back. Do not touch these files.",
            state.join(", ")
        )
    });
    if snapshot.manifest.get("inProgress") == Some(&Value::Bool(true)) && in_progress(root) {
        // A merge or rebase stopped on a conflict; the commit hook judges the result.
        return Ok(state_note);
    }
    let mut undone: Vec<String> = Vec::new();
    let mut put_back: Vec<ask::Ask> = Vec::new();
    let copied = snapshot.files();

    let mut head = HeadMove::new(root, snapshot);

    // The lock configuration: an agent may add whole-file locks and nothing else.
    let mut config: Vec<String> = copied
        .iter()
        .filter(|path| path.starts_with(".locks/"))
        .cloned()
        .collect();
    let mut present = Vec::new();
    walk(root, ".locks", &mut present);
    for path in present {
        if !config.contains(&path) {
            config.push(path);
        }
    }
    for path in config {
        let before = snapshot.read(root, &path)?.unwrap_or(None);
        let now = fs::read(root.join(&path)).ok();
        if now == before {
            continue;
        }
        if path == FILE_LOCKS
            && let (Ok(old), Ok(new)) = (
                parse_file_locks(before.as_deref()),
                parse_file_locks(now.as_deref()),
            )
            && old.iter().all(|item| new.contains(item))
        {
            continue;
        }
        if head.brought(&path, now.as_deref()) {
            continue;
        }
        put(root, &path, before.as_deref())?;
        undone.push(path);
    }

    let husky = snapshot.manifest.get("husky") == Some(&Value::Bool(true));

    // The hook files must keep running lock.
    for path in &copied {
        let config = HOOK_CONFIGS.contains(&path.as_str());
        if !config && !is_pre_commit(path) {
            continue;
        }
        let before = snapshot.read(root, path)?.unwrap_or(None);
        let now = fs::read(root.join(path)).ok();
        if before == now {
            continue;
        }
        let weakened = if config {
            !(path == ".claude/settings.json"
                && guard::safe_change(
                    guard::Kind::Claude,
                    before
                        .as_deref()
                        .and_then(|bytes| std::str::from_utf8(bytes).ok()),
                    now.as_deref()
                        .and_then(|bytes| std::str::from_utf8(bytes).ok()),
                ))
        } else {
            !husky && count(now.as_deref(), "# lock") < count(before.as_deref(), "# lock")
        };
        // The commit hook may follow its committed content, as a pull or a checkout
        // updates it, but it may not lose lock's check or go away.
        let script = |bytes: &Option<Vec<u8>>| bytes.as_deref().map(|bytes| decode(bytes).0);
        let (old, new) = (script(&before), script(&now));
        let checks = |script: &Option<String>| {
            up_to_check(script.as_deref().unwrap_or_default(), husky).is_some()
        };
        let hook_changed = !config
            && !(husky && keeps_check(old.as_deref(), new.as_deref()))
            && !(now.is_some()
                && as_committed(root, path, None, now.as_deref())
                && count(now.as_deref(), "# lock") >= count(before.as_deref(), "# lock")
                && (!checks(&old) || checks(&new)));
        if weakened || hook_changed {
            put(root, path, before.as_deref())?;
            #[cfg(unix)]
            if hook_changed
                && let Some(mode) = snapshot
                    .manifest
                    .get("preCommitMode")
                    .and_then(Value::as_u64)
                    .filter(|mode| mode & 0o111 != 0)
                && let Ok(metadata) = fs::metadata(root.join(path))
            {
                use std::os::unix::fs::PermissionsExt;
                let mut permissions = metadata.permissions();
                permissions.set_mode(mode as u32);
                let _ = fs::set_permissions(root.join(path), permissions);
            }
            undone.push(path.clone());
        }
    }

    // Agent settings outside the repository may not turn hooks off.
    let mut settings_kept = false;
    let mut husky_moved = false;
    let external = snapshot
        .manifest
        .get("external")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (path, copy) in external {
        let full = PathBuf::from(&path);
        let Some(kind) = guard::external_kind(&full) else {
            continue;
        };
        let before = copy
            .as_str()
            .map(|name| fs::read(snapshot.dir.join(name)))
            .transpose()
            .map_err(|error| format!("could not read snapshot copy of {path}: {error}"))?;
        let now = fs::read(&full).ok();
        let text = |bytes: &Option<Vec<u8>>| {
            bytes
                .as_deref()
                .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
        };
        if guard::weakens(kind, text(&before).as_deref(), text(&now).as_deref()) {
            match &before {
                Some(bytes) => fs::write(&full, bytes),
                None => fs::remove_file(&full),
            }
            .map_err(|error| format!("could not restore {path}: {error}"))?;
            // Lock cannot tell whether the command or a person outside it made this
            // change while the command ran, so it does not throw the change away: it
            // keeps it for `lock approve`, where a person can apply it again.
            pending::save_setting(
                root,
                &path,
                before.as_deref(),
                now.as_deref(),
                snapshot.requester(),
            );
            undone.push(path);
            settings_kept = true;
        }
    }
    if let Some([local, global]) = snapshot
        .manifest
        .get("hooksPath")
        .and_then(Value::as_array)
        .and_then(|pair| <&[Value; 2]>::try_from(pair.as_slice()).ok())
    {
        let text = |value: &Value| value.as_str().map(str::to_string);
        if let Some(moved) = guard::restore_hooks_paths(root, &(text(local), text(global))) {
            undone.push("core.hooksPath".into());
            husky_moved = moved.0.is_some_and(|path| path.ends_with("/_"));
        }
    }

    let mut judge = Judge {
        root,
        records: disk_approvals(root, None)?,
        head,
        head_files: HashMap::new(),
    };
    let mut head_note = None;
    if let Some(old) = judge.head.old.clone()
        && let Some(new) = head::head(root)
        && old != new
        && !judge.head.is_clean()
    {
        let ancestor = git(root, &["merge-base", "--is-ancestor", &old, &new]).is_ok();
        let rewritten = snapshot.field("branch").is_some()
            && snapshot.field("branch") == branch(root).as_deref();
        if ancestor || rewritten {
            let commits = git_text(root, &["log", "--format=%h", &format!("{old}..{new}")])
                .unwrap_or_default();
            git(root, &["reset", "--soft", &old]).map_err(|error| {
                format!("could not undo commits that skipped the lock hook: {error}")
            })?;
            judge.head.clean = None;
            head_note = Some(format!(
                "lock: HEAD moved through commits with a locked change or an approval that no person approved, so lock undid them ({}) and kept their other changes staged.\n",
                commits.lines().collect::<Vec<_>>().join(", ")
            ));
        } else {
            head_note = Some(format!(
                "lock: HEAD moved with locked changes; `lock check --base {old}` fails, so lock could not undo the commits.\n"
            ));
        }
    }

    if snapshot.field("index") != index_state(root).as_deref()
        && let Ok(unknown) = judge.head.unknown_approvals("HEAD", &View::Index)
        && !unknown.is_empty()
    {
        let mut args = vec!["--literal-pathspecs", "reset", "-q", "--"];
        args.extend(unknown.iter().map(String::as_str));
        git(root, &args)
            .map_err(|error| format!("could not unstage approvals no person gave: {error}"))?;
        undone.extend(unknown);
        undone.sort();
        undone.dedup();
    }

    // Whole-file locks, as the configuration listed them before the command.
    let whole: Vec<String> =
        parse_file_locks(snapshot.read(root, FILE_LOCKS)?.flatten().as_deref()).unwrap_or_default();
    // Locked files that the command moved or deleted, which lock brings back.
    let mut brought_back: Vec<String> = Vec::new();
    for path in &whole {
        let Some(before) = snapshot.read(root, path)? else {
            continue;
        };
        let now = fs::read(root.join(path)).ok();
        let (from, to) = (before.as_deref().map(hash), now.as_deref().map(hash));
        if judge.allows(path, WHOLE_FILE, from.as_deref(), to.as_deref())
            || ask::expecting(root, path, WHOLE_FILE, to.as_deref())
        {
            continue;
        }
        put(root, path, before.as_deref())?;
        if now.is_none() && before.is_some() {
            brought_back.push(path.clone());
        }
        pending::save(
            root,
            path,
            WHOLE_FILE,
            (
                from,
                &String::from_utf8_lossy(before.as_deref().unwrap_or_default()),
            ),
            (
                to,
                &String::from_utf8_lossy(now.as_deref().unwrap_or_default()),
            ),
            None,
            snapshot.requester(),
        );
        put_back.push(ask::Ask {
            path: path.clone(),
            id: WHOLE_FILE.to_string(),
            before: None,
            after: None,
            before_text: String::from_utf8_lossy(before.as_deref().unwrap_or_default())
                .into_owned(),
            after_text: now
                .as_deref()
                .map(|bytes| String::from_utf8_lossy(bytes).into_owned()),
            stays: None,
            lines: None,
            note: String::new(),
        });
    }

    let mut broken: Vec<String> = Vec::new();

    // Locked regions inside files.
    for path in &copied {
        if path.starts_with(".locks/") || !supports_markers(path) || whole.contains(path) {
            continue;
        }
        let Some(Some(before)) = snapshot.read(root, path)? else {
            continue;
        };
        let now = fs::read(root.join(path)).ok();
        if now.as_deref() == Some(before.as_slice()) {
            continue;
        }
        let (before_text, _) = decode(&before);
        let old = match regions(path, &before_text) {
            Ok(old) => old,
            Err(error) => {
                if judge.returned_to_head(path, now.as_deref()) {
                    continue;
                }
                let (bytes, kept) = match now.as_deref() {
                    Some(now) => match keep_guarded(path, &before, now) {
                        Guarded::Unchanged => continue,
                        Guarded::Restored(bytes) => (bytes, true),
                        Guarded::Unclear => (before.clone(), false),
                    },
                    None => (before.clone(), false),
                };
                put(root, path, Some(&bytes))?;
                if now.is_none() {
                    brought_back.push(path.clone());
                }
                broken.push(format!(
                    "lock: this command changed {path}, whose lock markers are broken ({error}), so lock cannot tell which text is locked. {} Ask the user to repair the markers.",
                    if kept {
                        "Lock put back everything from the first marker to the last and kept the command's changes outside it."
                    } else {
                        "Lock put the whole file back."
                    }
                ));
                continue;
            }
        };
        if old.is_empty() {
            continue;
        }
        let now_text = now.as_deref().map(|bytes| decode(bytes).0);
        let new = now_text
            .as_deref()
            .and_then(|text| regions(path, text).ok());
        let mut whole_file = new.is_none();
        let mut spliced: Vec<String> = Vec::new();
        for region in &old {
            let next = new
                .as_ref()
                .and_then(|found| found.iter().find(|candidate| candidate.id == region.id));
            let to = next.map(|candidate| candidate.hash.as_str());
            if judge.allows(path, &region.id, Some(&region.hash), to)
                || ask::expecting(root, path, &region.id, to)
            {
                continue;
            }
            let stays = match (next, now_text.as_deref()) {
                (None, Some(now)) => text_left(&region.text, &before_text, now),
                _ => None,
            };
            pending::save(
                root,
                path,
                &region.id,
                (Some(region.hash.clone()), &region.text),
                (
                    to.map(str::to_string),
                    next.map(|candidate| candidate.text.as_str())
                        .unwrap_or_default(),
                ),
                stays.as_deref(),
                snapshot.requester(),
            );
            put_back.push(ask::Ask {
                path: path.clone(),
                id: region.id.clone(),
                before: None,
                after: None,
                before_text: region.text.clone(),
                after_text: next.map(|candidate| candidate.text.clone()),
                stays,
                lines: Some(region.lines),
                note: region.note.clone(),
            });
            match next {
                Some(_) => spliced.push(region.id.clone()),
                None => whole_file = true,
            }
        }
        // Only the locked bytes go back; the rest of the file keeps the command's
        // changes, its own bytes, and its line endings.
        if whole_file && put_back.iter().any(|done| &done.path == path) {
            put(root, path, Some(&before))?;
            if now.is_none() {
                brought_back.push(path.clone());
            }
        } else if !spliced.is_empty() {
            let ids: Vec<&str> = spliced.iter().map(String::as_str).collect();
            match now
                .as_deref()
                .and_then(|now| splice(path, &before, now, &ids))
            {
                Some(bytes) => put(root, path, Some(&bytes))?,
                None => put(root, path, Some(&before))?,
            }
        }
    }

    // A move such as git mv also stages the deletion of the old path. With the file
    // back on disk, its index entry goes back to HEAD too, so git status shows no
    // staged move. A copy that the command made at a new path stays.
    if !brought_back.is_empty() {
        let mut args = vec!["reset", "-q", "--"];
        args.extend(brought_back.iter().map(String::as_str));
        let _ = git(root, &args);
    }

    if undone.is_empty() && put_back.is_empty() && broken.is_empty() && state_note.is_none() {
        return Ok(head_note);
    }
    let mut lines = Vec::new();
    if !put_back.is_empty() {
        lines.push(ask::put_back(&put_back, snapshot.requester()));
    }
    lines.extend(broken);
    if !undone.is_empty() {
        lines.push(format!(
            "lock: this command changed {}, which only a person may change, so lock put it back.{}",
            undone.join(", "),
            if settings_kept {
                " If the user changed the settings themselves while the command ran, nothing is lost: they can apply the change again with `lock approve` in their own terminal."
            } else if husky_moved {
                " This looks like the setup of Husky. Ask the user to run it once themselves, for example with `npx husky`. After that, installing packages changes nothing here."
            } else {
                ""
            }
        ));
    }
    if !brought_back.is_empty() {
        lines.push(format!(
            "lock: the command moved or deleted {}, so lock put it back and unstaged the move. Moving or deleting locked text needs the user's approval. A copy the command made at a new path is still there.",
            brought_back.join(", ")
        ));
    }
    lines.extend(state_note);
    if let Some(note) = head_note {
        lines.insert(0, note);
    }
    Ok(Some(lines.join("\n\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(started_ago: u64, background: bool, owner: Value) -> Snapshot {
        Snapshot {
            dir: PathBuf::new(),
            manifest: json!({
                "started": epoch_seconds() - started_ago,
                "background": background,
                "owner": owner,
            }),
        }
    }

    /// Why: leftover snapshots of calls whose agent had exited, or that ended without
    /// their check after, made `lock approve` tell the person to wait for agents that
    /// were no longer working.
    #[test]
    fn a_snapshot_runs_only_while_its_agent_lives_and_a_foreground_call_could_still_run() {
        let me = std::process::id();
        let alive = json!({ "pid": me, "started": crate::owner::tests_started(me) });
        let dead = json!({ "pid": me, "started": "1" });
        assert!(snapshot(60, false, alive.clone()).running());
        assert!(snapshot(2 * 60 * 60, true, alive.clone()).running());
        assert!(!snapshot(FOREGROUND_SECONDS + 60, false, alive).running());
        assert!(!snapshot(60, true, dead.clone()).running());
        assert!(!snapshot(60, false, dead).running());
        assert!(snapshot(60, true, Value::Null).running());
        assert!(!snapshot(FOREGROUND_SECONDS + 60, true, Value::Null).running());
        assert!(!snapshot(STALE_SECONDS + 60, true, Value::Null).running());
    }
}
