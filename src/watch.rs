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
//! seal, a fingerprint of its manifest, kept outside the repository. All copies of one call
//! are in one file, because writing a file is slow on Windows, and the manifest has the
//! fingerprint of each. So the check after a call opens that file only when something changed,
//! and it takes nothing from it that is not what it was. A copy whose
//! seal does not match, or that lost its seal or its files, tells lock nothing it can
//! trust: lock then puts locked text back to the last commit and drops open in-chat
//! tickets instead of judging the call against the copy.

use crate::ask;
use crate::direct::{self, Settings as GitSettings, at_once};
use crate::guard;
use crate::head;
use crate::history::Branch;
use crate::hook::{HOOK_CONFIGS, canonical_existing, common_dir, protected_dirs};
use crate::install::{
    commit_script, git_hooks_dir, husky_scripts, keep_git_hook, keeps_check, runs_check,
    up_to_check,
};
use crate::paths::slash;
use crate::pending;
use crate::regions::{
    Guarded, decode, hash, keep_guarded, regions, splice, supports_markers, text_left,
};
use crate::repo::{
    APPROVALS, Approval, FILE_LOCKS, Records, View, WHOLE_FILE, added_approvals,
    committed_approvals, disk_approvals, disk_locks, epoch_seconds, feed, git, git_dir, git_text,
    index_entries, inventory, leads, lock_state, odd_name, parse_approval, parse_file_locks,
    read_disk, read_disks, unsupported_among, used_approvals, violations_between,
    violations_to_repair,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::cell::{Cell, OnceCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, UNIX_EPOCH};

/// A copy older than this belongs to a command that never reported back.
const STALE_SECONDS: u64 = 6 * 60 * 60;
/// No host runs a foreground command this long (Claude Code stops one after 10
/// minutes), so a foreground snapshot older than this belongs to a call that ended.
const FOREGROUND_SECONDS: u64 = 30 * 60;
const MANIFEST: &str = "manifest.json";
/// The copies, one after another. The manifest says where each one starts, how long it is, and
/// its fingerprint.
const COPIES: &str = "copies";
const INDEX: &str = "index";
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
                std::thread::sleep(Duration::from_millis(2));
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

/// Whether git would start this file as a hook. Windows has no such mode.
#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|found| found.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(_path: &Path) -> bool {
    false
}

/// Makes the hooks executable again that were so before a call. git skips one that is not.
fn restore_modes(root: &Path, snapshot: &Snapshot) -> Result<Vec<String>, String> {
    let mut changed = Vec::new();
    let recorded = snapshot
        .manifest
        .get("executable")
        .and_then(Value::as_array);
    for path in recorded.into_iter().flatten().filter_map(Value::as_str) {
        let path = Path::new(path);
        if is_executable(path) || !path.is_file() {
            continue;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::metadata(path)
                .and_then(|found| {
                    let mut mode = found.permissions();
                    mode.set_mode(mode.mode() | 0o111);
                    fs::set_permissions(path, mode)
                })
                .map_err(|error| format!("could not restore {}: {error}", path.display()))?;
        }
        changed.push(shown(root, path));
    }
    Ok(changed)
}

fn key(session: &str, command: &str) -> String {
    format!(
        "{}-{}",
        &hash(session.as_bytes())[..12],
        &hash(command.trim().as_bytes())[..16]
    )
}

fn walk(root: &Path, dir: &str, found: &mut Vec<String>) -> Result<(), String> {
    let entries = match fs::read_dir(root.join(dir)) {
        Ok(entries) => entries,
        Err(_) if !root.join(dir).is_dir() => return Ok(()),
        Err(error) => return Err(format!("could not read {dir}: {error}")),
    };
    for entry in entries {
        let entry = entry.map_err(|error| format!("could not read {dir}: {error}"))?;
        let name = entry.file_name();
        let name = name
            .to_str()
            .ok_or_else(|| odd_name(&name.to_string_lossy()))?;
        let path = format!("{dir}/{name}");
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            walk(root, &path, found)?;
        } else {
            found.push(path);
        }
    }
    Ok(())
}

fn pre_commit_script(root: &Path, settings: Option<&GitSettings>) -> (String, bool) {
    let hooks = settings.and_then(|settings| direct::hooks_folder(root, settings));
    let hooks = hooks.unwrap_or_else(|| {
        git_text(root, &["rev-parse", "--git-path", "hooks"])
            .unwrap_or_else(|_| ".git/hooks".into())
    });
    let hooks = PathBuf::from(slash(&hooks));
    let husky = husky_scripts(&root.join(&hooks)).is_some();
    let script = if husky {
        hooks.with_file_name("pre-commit")
    } else {
        hooks.join("pre-commit")
    };
    (slash(&script.to_string_lossy()), husky)
}

/// The git configuration of this repository and of this worktree.
fn config_files(root: &Path) -> [PathBuf; 2] {
    let dir = git_dir(root);
    [common_dir(&dir).join("config"), dir.join("config.worktree")]
}

/// The commits that lock did not accept and could not undo, each with the last commit
/// before it that lock accepted. No agent call may change this list.
fn unaccepted(root: &Path) -> PathBuf {
    git_dir(root).join("lock").join("unaccepted")
}

/// The commit that a call is judged against: HEAD, or the one that `unaccepted` has for
/// it.
fn accepted(root: &Path, head: Option<&str>) -> Option<String> {
    let head = head?;
    let list = crate::paths::read_text(unaccepted(root)).unwrap_or_default();
    match list
        .lines()
        .filter_map(|line| line.split_once(' '))
        .find(|(commit, _)| *commit == head)
    {
        Some((_, "-")) => None,
        Some((_, trusted)) => Some(trusted.to_string()),
        None => Some(head.to_string()),
    }
}

fn is_pre_commit(path: &str) -> bool {
    path.ends_with("/pre-commit")
}

/// The whole-file locks that hold before a command. A list in the working tree that is
/// broken does not take the locks away; the last commit has them.
fn whole_locks(root: &Path, head: Option<&str>) -> Result<Vec<String>, String> {
    let error = match disk_locks(root) {
        Ok(listed) => return Ok(listed),
        Err(error) => error,
    };
    match head {
        Some(head) => {
            let head = View::Commit(head.to_string());
            parse_file_locks(head.read(root, FILE_LOCKS)?.as_deref())
        }
        None => Err(error),
    }
}

/// Every file whose change lock must check after a command. `marked` lists the files that
/// mention a marker in the working tree, the index, or HEAD.
fn watched(
    root: &Path,
    pre_commit: &str,
    marked: Vec<String>,
    head: Option<&str>,
) -> Result<Vec<String>, String> {
    let mut paths = marked;
    paths.extend(whole_locks(root, head)?);
    walk(root, ".locks", &mut paths)?;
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

/// Every file in a snapshot except the index, which decides nothing, and the copies, which the
/// manifest has the fingerprints of. `None` when one cannot be read.
fn read_files(dir: &Path) -> Option<BTreeMap<String, Vec<u8>>> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(dir).ok()? {
        let name = entry.ok()?.file_name().into_string().ok()?;
        if name != INDEX && name != COPIES {
            let bytes = crate::paths::read(dir.join(&name)).ok()?;
            found.insert(name, bytes);
        }
    }
    Some(found)
}

/// The fingerprint of the files in a snapshot.
fn seal(files: &BTreeMap<String, Vec<u8>>) -> String {
    let mut digest = Sha256::new();
    for (name, bytes) in files {
        seal_file(&mut digest, name, bytes);
    }
    hex(&digest.finalize())
}

fn seal_file(digest: &mut Sha256, name: &str, bytes: &[u8]) {
    digest.update(name.as_bytes());
    digest.update([0]);
    digest.update((bytes.len() as u64).to_le_bytes());
    digest.update(bytes);
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The files of a new copy, one after another, and where each one is.
#[derive(Default)]
struct Copies {
    bytes: Vec<u8>,
    places: Map<String, Value>,
}

impl Copies {
    /// Adds a copy and returns its fingerprint.
    fn add(&mut self, name: &str, bytes: &[u8]) -> Option<String> {
        let print = fingerprint(Some(bytes));
        let place = json!([self.bytes.len(), bytes.len(), print]);
        self.places.insert(name.to_string(), place);
        self.bytes.extend_from_slice(bytes);
        print
    }

    /// Writes the copies and the manifest and seals them. The seal is made from what lock
    /// meant to write. Reading the files again would be slow, and it would seal what another
    /// process put in their place.
    fn write(self, dir: &Path, manifest: &Value) -> Result<String, String> {
        let manifest = format!("{manifest:#}\n").into_bytes();
        for (name, bytes) in [(COPIES, &self.bytes), (MANIFEST, &manifest)] {
            fs::write(dir.join(name), bytes)
                .map_err(|error| format!("could not copy locked files: {error}"))?;
        }
        Ok(seal(&BTreeMap::from([(MANIFEST.to_string(), manifest)])))
    }
}

/// The exact bytes of a file, fingerprinted. Unlike `regions::hash` it does not treat
/// CRLF and LF alike, because a copy must match its file byte for byte.
fn fingerprint(bytes: Option<&[u8]>) -> Option<String> {
    bytes.map(|bytes| hex(&Sha256::digest(bytes)))
}

/// A copy of the watched files that is made before the snapshot lock is taken, in a
/// private folder under `runs`. Copying is the slow part of the check before a call:
/// it looks for the files that hold locks and reads every one. Doing it outside the lock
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

/// The files a copy lists, besides the watched ones: lock's own state and the hooks, given
/// here, and the lock configuration.
fn listing(root: &Path, mut state: Vec<PathBuf>) -> Result<Vec<PathBuf>, String> {
    let mut locks = Vec::new();
    walk(root, ".locks", &mut locks)?;
    state.extend(locks.iter().map(|path| root.join(path)));
    Ok(state)
}

/// What a copy holds besides the watched files. Reading it takes one thread about as long as
/// the others look for the watched files.
struct Beside {
    /// See `inspect`.
    suspects: Vec<String>,
    /// Agent settings outside the repository, which decide whether lock runs at all.
    external: Vec<(PathBuf, Option<Vec<u8>>)>,
    /// lock's own state and the git hooks. No agent call may change them.
    state: Vec<(PathBuf, Option<Vec<u8>>)>,
    /// The local git configuration holds core.hooksPath; the global one is an external file.
    configs: Vec<(PathBuf, Option<Vec<u8>>)>,
    listed: Vec<PathBuf>,
    links: Map<String, Value>,
    hooks_paths: guard::HooksPaths,
    owner: Option<Value>,
}

impl Beside {
    fn read(
        root: &Path,
        dir: &Path,
        settings: Option<&GitSettings>,
        state_dirs: &[PathBuf],
        pre_commit: &str,
    ) -> Result<Beside, String> {
        let suspects = inspect(root, SWEEP_PER_EVENT);
        crate::trace::step("beside: inspected older snapshots");
        let content = |path: PathBuf| {
            let bytes = crate::paths::read(&path).ok();
            (path, bytes)
        };
        let external: Vec<_> = guard::external()
            .into_iter()
            .map(|(path, _)| content(path))
            .collect();
        let state = state_files(root, state_dirs, pre_commit);
        let listed = listing(root, state.clone())?;
        let state: Vec<_> = state.into_iter().map(content).collect();
        crate::trace::step("beside: read lock's own state");
        let configs = config_files(root)
            .into_iter()
            .map(|path| read_disk(&path).map(|bytes| (path, bytes)))
            .collect::<Result<Vec<_>, _>>()?;
        let (from, to) = (git_dir(root).join("index"), dir.join(INDEX));
        if from.is_file() {
            fs::hard_link(&from, &to)
                .or_else(|_| fs::copy(&from, &to).map(|_| ()))
                .map_err(|error| format!("could not copy the index: {error}"))?;
        }
        let git = git_dir(root);
        let folders = [
            root.join(APPROVALS),
            git.join("hooks"),
            git.join("lock").join("runs"),
            common_dir(&git).join("lock"),
        ];
        let always: Vec<PathBuf> = HOOK_CONFIGS
            .iter()
            .chain([&pre_commit])
            .map(|path| root.join(path))
            .collect();
        let paths = [&external, &state, &configs].into_iter().flatten();
        let paths = paths.map(|(path, _)| path.as_path());
        let more = [&listed, &always].into_iter().flatten().chain(&folders);
        let links = links_among(root, paths.chain(more.map(PathBuf::as_path)));
        crate::trace::step("beside: looked for links");
        let beside = Beside {
            suspects,
            links,
            hooks_paths: guard::hooks_paths(root, settings),
            owner: crate::owner::current(),
            external,
            state,
            configs,
            listed,
        };
        crate::trace::step("beside: read settings and state");
        Ok(beside)
    }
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
        suspects: Vec::new(),
        committed: false,
    };
    let dir = prepared.dir.clone();
    let mut copies = Copies::default();
    let head = head::head(root)?;
    // What lock cannot read itself, it asks git for.
    let settings = GitSettings::from_files(root);
    let (pre_commit, husky) = pre_commit_script(root, settings.as_ref());
    let state_dirs = protected_dirs(root, settings.as_ref());
    let index = index_state(root);
    crate::trace::step("prepare: found the commit hook");
    let settings = settings.as_ref();
    let beside = || Beside::read(root, &dir, settings, &state_dirs, &pre_commit);
    let (mut scan, beside) = std::thread::scope(|scope| {
        let thread = std::thread::Builder::new().spawn_scoped(scope, beside);
        let scan = direct::scan(root, settings, head.as_deref());
        // Without a thread left, this one does the work.
        let beside = match thread {
            Ok(thread) => thread
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            Err(_) => beside(),
        };
        (scan, beside)
    });
    let Beside {
        suspects,
        external: external_files,
        state: state_contents,
        configs: config_contents,
        listed,
        mut links,
        hooks_paths: (local, global),
        owner,
    } = beside?;
    prepared.suspects = suspects;
    prepared.listed = listed;
    crate::trace::step(match &scan {
        Some(_) => "prepare: looked for markers",
        None => "prepare: git has to look for markers",
    });
    let worktree = match &scan {
        Some(scan) => scan.worktree.clone(),
        None => View::marked_on_disk(root)?,
    };
    prepared.unsupported = unsupported_among(root, &worktree);
    let marked = match &scan {
        Some(scan) => [worktree, scan.committed.clone()].concat(),
        None => View::marked_anywhere(root, &worktree, head.as_deref())?,
    };
    let watched = watched(root, &pre_commit, marked, head.as_deref())?;
    note_clone(root)?;
    let mut scanned = match &mut scan {
        Some(scan) => std::mem::take(&mut scan.contents),
        None => HashMap::new(),
    };
    let others: Vec<String> = watched
        .iter()
        .filter(|path| !scanned.contains_key(*path))
        .cloned()
        .collect();
    let mut others_read = read_disks(root, &others)?.into_iter();
    let contents: Vec<Option<Vec<u8>>> = watched
        .iter()
        .map(|path| {
            scanned
                .remove(path)
                .or_else(|| others_read.next().flatten())
        })
        .collect();
    crate::trace::step("prepare: read watched files");
    // The check after the call compares with HEAD, so git has to have it. This says before
    // the call what is damaged.
    if let Some(commit) = &head
        && !scan.as_ref().is_some_and(|scan| scan.keeps(&watched))
    {
        View::Commit(commit.clone()).read_all(root, &watched)?;
    }
    crate::trace::step("prepare: found the watched files in HEAD");
    // Each file that is there gets a real copy, also when HEAD has the same content: the call
    // can destroy what git has, or keep git from starting.
    let mut files = Map::new();
    let mut hashes = Map::new();
    for (index, (path, bytes)) in watched.iter().zip(&contents).enumerate() {
        let (entry, print) = match bytes {
            Some(bytes) => {
                let name = index.to_string();
                let print = copies.add(&name, bytes);
                (json!(name), print)
            }
            None => (Value::Null, None),
        };
        hashes.insert(path.clone(), json!(print));
        prepared.sources.push((root.join(path), print));
        files.insert(path.clone(), entry);
    }
    let mut external = Map::new();
    for (index, (path, bytes)) in external_files.into_iter().enumerate() {
        let (entry, print) = match &bytes {
            Some(bytes) => {
                let name = format!("external-{index}");
                let print = copies.add(&name, bytes);
                (json!(name), print)
            }
            None => (Value::Null, None),
        };
        external.insert(path.to_string_lossy().into_owned(), entry);
        prepared.sources.push((path, print));
    }
    let mut state = Map::new();
    for (index, (path, bytes)) in state_contents.into_iter().enumerate() {
        let mut print = None;
        if let Some(bytes) = bytes {
            let name = format!("state-{index}");
            print = copies.add(&name, &bytes);
            state.insert(path.to_string_lossy().into_owned(), json!(name));
        }
        prepared.sources.push((path, print));
    }
    let mut configs = Map::new();
    for (index, (path, bytes)) in config_contents.into_iter().enumerate() {
        let (entry, print) = match &bytes {
            Some(bytes) => {
                let name = format!("config-{index}");
                let print = copies.add(&name, bytes);
                (json!(name), print)
            }
            None => (Value::Null, None),
        };
        configs.insert(path.to_string_lossy().into_owned(), entry);
        prepared.sources.push((path, print));
    }
    let commit_hook = root.join(&pre_commit);
    let executable: Vec<String> = state
        .keys()
        .map(Path::new)
        .chain([commit_hook.as_path()])
        .filter(|path| is_executable(path))
        .map(|path| path.to_string_lossy().into_owned())
        .collect();
    // The scan follows no link, so a file that it read has none on the way to it.
    // The files that are always watched were looked at with the settings.
    let unseen = others
        .iter()
        .filter(|path| !HOOK_CONFIGS.contains(&path.as_str()))
        .filter(|path| **path != pre_commit)
        .map(|path| root.join(path));
    let unseen: Vec<PathBuf> = unseen
        .filter(|path| !prepared.listed.contains(path))
        .collect();
    links.extend(links_among(root, unseen.iter().map(PathBuf::as_path)));
    let shared: Map<String, Value> = prepared
        .sources
        .iter()
        .filter_map(|(path, _)| {
            Some((path.to_string_lossy().into_owned(), json!(shared_id(path)?)))
        })
        .collect();
    let manifest = json!({
        "session": session,
        "started": epoch_seconds(),
        "background": background,
        "head": head,
        "trusted": accepted(root, head.as_deref()),
        "configs": configs,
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
        "owner": owner,
        "inProgress": in_progress(root),
        "index": index,
        "branch": head::branch(root),
        "executable": executable,
        "links": links,
        "shared": shared,
        "copies": copies.places,
    });
    crate::trace::step("prepare: described the copy");
    prepared.seal = copies.write(&dir, &manifest)?;
    if let Value::Object(manifest) = manifest {
        prepared.manifest = manifest;
    }
    crate::trace::step("prepare: wrote and sealed the copy");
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
        let listed = || {
            let settings = GitSettings::from_files(root);
            let dirs = protected_dirs(root, settings.as_ref());
            listing(root, state_files(root, &dirs, pre_commit)).as_ref() == Ok(&self.listed)
        };
        let same = || {
            at_once(&self.sources, |(path, print)| {
                fingerprint(crate::paths::read(path).ok().as_deref()) == *print
            })
            .into_iter()
            .all(|same| same)
        };
        // On Windows each of the two waits for the disk most of the time.
        let unchanged = std::thread::scope(|scope| {
            let thread = std::thread::Builder::new().spawn_scoped(scope, listed);
            let same = same();
            match thread {
                Ok(thread) => same && thread.join().unwrap_or(false),
                Err(_) => same && listed(),
            }
        });
        unchanged
            && head::head(root).is_ok_and(|head| field("head") == Some(&json!(head)))
            && field("inProgress") == Some(&json!(in_progress(root)))
            && field("index") == Some(&json!(index_state(root)))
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
        let field = |name: &str| self.manifest.get(name).and_then(Value::as_str);
        let origin = Origin {
            head: field("head").map(str::to_string),
            branch: field("branch").map(str::to_string),
            trusted: field("trusted").map(str::to_string),
        };
        crate::paths::write(marker(&root, name), origin.mark(&self.seal, false))
            .map_err(|error| format!("could not write command marker: {error}"))
    }
}

/// Where HEAD was before a call. The mark of a snapshot, outside the repository, holds it
/// next to the seal, so lock can undo a commit even when the call spoiled the copy.
#[derive(Clone, Default)]
struct Origin {
    head: Option<String>,
    branch: Option<String>,
    /// The commit that the call is judged against; see `accepted`.
    trusted: Option<String>,
}

/// The line in a mark for a snapshot that lock could not settle yet.
const UNSETTLED: &str = "unsettled";

impl Origin {
    fn mark(&self, seal: &str, unsettled: bool) -> String {
        format!(
            "{seal}\n{}\n{}\n{}\n{}\n",
            self.head.as_deref().unwrap_or("-"),
            self.branch.as_deref().unwrap_or("-"),
            if unsettled { UNSETTLED } else { "-" },
            self.trusted.as_deref().unwrap_or("-")
        )
    }

    /// What the mark says, or the copy itself when the mark is gone.
    fn of(root: &Path, name: &str) -> Option<Origin> {
        let known = |text: &str| (text != "-").then(|| text.to_string());
        if let Ok(mark) = crate::paths::read_text(marker(root, name))
            && let [_, head, branch, _, trusted] = mark.lines().collect::<Vec<_>>()[..]
        {
            return Some(Origin {
                head: known(head),
                branch: known(branch),
                trusted: known(trusted),
            });
        }
        Snapshot::load(runs(root).join(name)).map(|snapshot| snapshot.origin())
    }
}

fn is_unsettled(root: &Path, name: &str) -> bool {
    crate::paths::read_text(marker(root, name))
        .is_ok_and(|mark| mark.lines().nth(3) == Some(UNSETTLED))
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
            if let Some(message) = finish(root, &earlier)? {
                eprintln!("{message}");
            }
        }
        Found::Broken => eprintln!("{}", finish_broken(root, &name)?),
        Found::Missing => {}
    }
    remove_abandoned_copies(root);
    crate::trace::step("before: settled earlier calls");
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
    /// Its files as they were when the seal was checked, so nothing that is put in their place
    /// later counts. Empty in a snapshot that was only loaded.
    kept: BTreeMap<String, Vec<u8>>,
    /// The file with the copies, read when the first one is needed.
    copies: OnceCell<Vec<u8>>,
    /// Whether a copy was not what the manifest says. Then the call changed it, and the
    /// snapshot counts as broken.
    spoiled: Cell<bool>,
}

impl Snapshot {
    fn load(dir: PathBuf) -> Option<Snapshot> {
        let manifest =
            serde_json::from_slice(&crate::paths::read(dir.join(MANIFEST)).ok()?).ok()?;
        Some(Snapshot::new(dir, manifest, BTreeMap::new()))
    }

    fn new(dir: PathBuf, manifest: Value, kept: BTreeMap<String, Vec<u8>>) -> Snapshot {
        Snapshot {
            dir,
            manifest,
            kept,
            copies: OnceCell::new(),
            spoiled: Cell::new(false),
        }
    }

    /// Where a copy is, and its fingerprint. `None` for one that has a file of its own: it was
    /// added while the call ran, or an older lock made it.
    fn place(&self, name: &str) -> Option<&Value> {
        self.manifest.get("copies")?.get(name)
    }

    /// Whether these bytes are the ones of the copy with this name.
    fn has(&self, name: &str, bytes: &[u8]) -> bool {
        match self.place(name) {
            Some(place) => {
                place.get(2).and_then(Value::as_str) == fingerprint(Some(bytes)).as_deref()
            }
            None => self.kept.get(name).is_some_and(|kept| kept == bytes),
        }
    }

    /// The copy with this name. An error when it is not what lock wrote.
    fn copy(&self, name: &str) -> Result<&[u8], String> {
        let Some(place) = self.place(name) else {
            let kept = self.kept.get(name).map(Vec::as_slice);
            return kept.ok_or_else(|| format!("the snapshot has no copy {name}"));
        };
        let all = self
            .copies
            .get_or_init(|| crate::paths::read(self.dir.join(COPIES)).unwrap_or_default());
        let number = |at: usize| usize::try_from(place.get(at)?.as_u64()?).ok();
        let part = || {
            let from = number(0)?;
            all.get(from..from.checked_add(number(1)?)?)
        };
        part().filter(|bytes| self.has(name, bytes)).ok_or_else(|| {
            self.spoiled.set(true);
            "the call changed the copies that lock made before it".to_string()
        })
    }

    /// Adds a copy, which counts when `save` seals it.
    fn add_copy(&mut self, name: &str, bytes: &[u8]) -> bool {
        let written = fs::write(self.dir.join(name), bytes).is_ok();
        if written {
            self.kept.insert(name.to_string(), bytes.to_vec());
        }
        written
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

    fn origin(&self) -> Origin {
        Origin {
            head: self.field("head").map(str::to_string),
            branch: self.field("branch").map(str::to_string),
            // A snapshot of an older lock has no such field.
            trusted: match self.manifest.get("trusted") {
                Some(trusted) => trusted.as_str().map(str::to_string),
                None => self.field("head").map(str::to_string),
            },
        }
    }

    /// `None` when the file was not watched; `Some(None)` when it did not exist.
    /// A `"HEAD"` entry is one of an older lock: the file matched the snapshot's commit, so
    /// the bytes come from that commit instead of a copy.
    fn read(&self, root: &Path, path: &str) -> Result<Option<Option<Vec<u8>>>, String> {
        let Some(entry) = self.manifest.get("files").and_then(|files| files.get(path)) else {
            return Ok(None);
        };
        let Some(name) = entry.as_str() else {
            return Ok(Some(None));
        };
        if name == "HEAD" {
            // The snapshot keeps the fingerprint of each file it took from HEAD. A file
            // that still matches it holds those same bytes, and reading it is much
            // faster than starting git. A snapshot made by an older lock has none.
            let now = crate::paths::read(root.join(path)).ok();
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
            let committed = match self.field("head") {
                Some(commit) => View::Commit(commit.to_string()).read(root, path)?,
                None => None,
            };
            return match committed {
                // git reads folders without a look at their hash, so a call can write one
                // that leads to another file.
                Some(bytes)
                    if recorded.is_some() && fingerprint(Some(&bytes)).as_deref() != recorded =>
                {
                    Err(format!(
                        "git does not return {path} as it was in the commit before this call. Run `git fsck` to see what is damaged"
                    ))
                }
                Some(bytes) => Ok(Some(Some(bytes))),
                None => Err(format!("the commit before this call does not have {path}")),
            };
        }
        if let Ok(now) = crate::paths::read(root.join(path))
            && self.has(name, &now)
        {
            return Ok(Some(Some(now)));
        }
        self.copy(name).map(|bytes| Some(Some(bytes.to_vec())))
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
        if !self.fresh() || self.unsettled() {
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

    /// Whether the call has ended, but lock could not check it.
    fn unsettled(&self) -> bool {
        self.manifest.get(UNSETTLED) == Some(&Value::Bool(true))
    }

    fn name(&self) -> String {
        self.dir
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }

    /// Writes a manifest that lock itself changed, and seals the copy again.
    fn save(&mut self, root: &Path) {
        let manifest = format!("{:#}\n", self.manifest).into_bytes();
        if self.add_copy(MANIFEST, &manifest) {
            let mark = self.origin().mark(&seal(&self.kept), self.unsettled());
            let _ = crate::paths::write(marker(root, &self.name()), mark);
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
    let recorded = crate::paths::read_text(marker(root, name)).ok();
    if recorded.is_none() && !dir.exists() {
        return Found::Missing;
    }
    let sealed = || {
        let kept = read_files(&dir)?;
        if Some(seal(&kept).as_str()) != recorded.as_deref()?.lines().next() {
            return None;
        }
        let manifest = serde_json::from_slice(kept.get(MANIFEST)?).ok()?;
        Some(Snapshot::new(dir.clone(), manifest, kept))
    };
    sealed().map_or(Found::Broken, Found::Sealed)
}

/// Snapshot folders that were discarded under the snapshot lock and wait to be deleted
/// after it is released. Deleting a folder of copies is slow on a busy disk, and once
/// it has a private name no check reads it.
static TRASH: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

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
        .map(|name| (!is_unsettled(root, &name), checked(&name), name))
        .collect();
    order.sort();
    let mut suspects = Vec::new();
    for (_, _, name) in order.into_iter().take(limit) {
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
/// `fail_closed`, tries again on each that could not be settled, and removes each that
/// is stale.
fn act_on(root: &Path, suspects: &[String]) -> Result<Vec<String>, String> {
    let mut messages = Vec::new();
    for name in suspects {
        match open(root, name) {
            Found::Broken => messages.push(finish_broken(root, name)?),
            Found::Sealed(snapshot) if snapshot.unsettled() => {
                messages.extend(finish(root, &snapshot)?);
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
            crate::paths::read(runs(root).join(name).join(MANIFEST))
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                .is_some_and(|manifest| {
                    manifest.get("session").and_then(Value::as_str) == Some(session)
                })
        })
        .collect()
}

/// Removes every copy of a session whose turn has ended, so none of its commands is
/// still running. One that lock could not settle stays for the next check. Stale copies of other sessions go in `inspect`'s turn.
pub fn prune(root: &Path, session: &str) {
    for name in of_session(root, session) {
        if let Found::Sealed(snapshot) = open(root, &name)
            && !snapshot.unsettled()
        {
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
            && !snapshot.unsettled()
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
    let Ok(bytes) = crate::paths::read(root.join(file)) else {
        return;
    };
    for mut snapshot in running(root) {
        let name = format!("kept-{}", &hash(file.as_bytes())[..12]);
        if !snapshot.add_copy(&name, &bytes) {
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
    let bytes = crate::paths::read(path).ok();
    for mut snapshot in running(root) {
        let entry = match &bytes {
            Some(bytes) => {
                let name = format!("external-kept-{}", &hash(path.as_bytes())[..12]);
                if !snapshot.add_copy(&name, bytes) {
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
    let bytes = crate::paths::read(&file).ok();
    for mut snapshot in running(root) {
        let entry = match &bytes {
            Some(bytes) => {
                let name = format!("state-kept-{}", &hash(path.as_bytes())[..12]);
                if !snapshot.add_copy(&name, bytes) {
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

/// Writes a file whatever a command put in its way: a folder at this path or a file where
/// its folder belongs is moved aside, and a file that cannot be written is replaced.
fn overwrite(root: &Path, full: &Path, bytes: &[u8]) -> std::io::Result<()> {
    without_new_links(root, full)?;
    if let Some(dir) = full.parent()
        && fs::create_dir_all(dir).is_err()
    {
        if let Some(blocker) = dir.ancestors().find(|dir| dir.is_file()) {
            move_aside(blocker)?;
        }
        fs::create_dir_all(dir)?;
    }
    if full.is_dir() {
        move_aside(full)?;
    }
    if is_foreign(full) {
        fs::remove_file(full)?;
    }
    // Writing into a pipe waits for a program that reads from it.
    if fs::symlink_metadata(full)
        .is_ok_and(|found| !found.is_file() && !found.is_dir() && !found.is_symlink())
    {
        fs::remove_file(full)?;
    }
    fs::write(full, bytes).or_else(|error| {
        let mode = fs::metadata(full).ok().map(|found| found.permissions());
        fs::remove_file(full).map_err(|_| error)?;
        fs::write(full, bytes)?;
        match mode {
            Some(mode) => fs::set_permissions(full, mode),
            None => Ok(()),
        }
    })
}

/// Renames what a command put in the way, so nothing of it is lost.
fn move_aside(path: &Path) -> std::io::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".moved-by-lock-{}", epoch_seconds()));
    fs::rename(path, path.with_file_name(name))
}

fn remove(root: &Path, full: &Path) -> std::io::Result<()> {
    without_new_links(root, full)?;
    match fs::symlink_metadata(full) {
        Ok(found) if found.is_dir() => move_aside(full),
        Ok(_) => fs::remove_file(full),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(())
        }
        Err(error) => Err(error),
    }
}

fn set(root: &Path, full: &Path, bytes: Option<&[u8]>) -> std::io::Result<()> {
    match bytes {
        Some(bytes) => overwrite(root, full, bytes),
        None => remove(root, full),
    }
}

fn put(root: &Path, path: &str, bytes: Option<&[u8]>) -> Result<(), String> {
    set(root, &root.join(path), bytes).map_err(|error| format!("could not restore {path}: {error}"))
}

struct Places {
    links: HashMap<PathBuf, (PathBuf, Option<PathBuf>)>,
    shared: HashMap<PathBuf, String>,
}

static PLACES: Mutex<Option<Places>> = Mutex::new(None);

fn known_places() -> std::sync::MutexGuard<'static, Option<Places>> {
    PLACES.lock().unwrap_or_else(|poison| poison.into_inner())
}

#[cfg(unix)]
fn shared_id(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    let found = fs::metadata(path).ok()?;
    (found.is_file() && found.nlink() > 1).then(|| format!("{}:{}", found.dev(), found.ino()))
}

#[cfg(not(unix))]
fn shared_id(_path: &Path) -> Option<String> {
    None
}

fn is_foreign(path: &Path) -> bool {
    shared_id(path).is_some_and(|id| {
        let places = known_places();
        places.as_ref().and_then(|places| places.shared.get(path)) != Some(&id)
    })
}

fn leads_to(link: &Path, target: &Path) -> Option<PathBuf> {
    canonical_existing(&link.parent()?.join(target))
}

/// The links on the way to these paths, each looked at once.
fn links_among<'a>(root: &Path, paths: impl Iterator<Item = &'a Path>) -> Map<String, Value> {
    let mut seen: HashSet<&Path> = HashSet::new();
    let mut parts = Vec::new();
    for path in paths {
        for part in path.ancestors().take_while(|part| *part != root) {
            if !seen.insert(part) {
                break;
            }
            parts.push(part);
        }
    }
    let targets = at_once(&parts, |part| fs::read_link(part).ok());
    let mut found = Map::new();
    for (part, target) in parts.into_iter().zip(targets) {
        if let Some(target) = target {
            let place = leads_to(part, &target);
            found.insert(
                part.to_string_lossy().into_owned(),
                json!([
                    target.to_string_lossy(),
                    place.map(|place| place.to_string_lossy().into_owned())
                ]),
            );
        }
    }
    found
}

#[cfg(unix)]
fn link(target: &Path, at: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, at)
}

#[cfg(windows)]
fn link(target: &Path, at: &Path) -> std::io::Result<()> {
    if at.parent().unwrap_or(at).join(target).is_dir() {
        std::os::windows::fs::symlink_dir(target, at)
    } else {
        std::os::windows::fs::symlink_file(target, at)
    }
}

/// The folders in which every link on the way to a file of lock counts.
fn own_folders(root: &Path) -> [PathBuf; 3] {
    let git = git_dir(root);
    let common = common_dir(&git);
    [root.to_path_buf(), git, common]
}

/// Whether `without_new_links` would find nothing to do for any of these paths. They share
/// most of their folders, and this looks at each one once.
fn has_no_new_links<'a>(root: &Path, paths: impl Iterator<Item = &'a Path>) -> bool {
    let places = known_places();
    let folders = own_folders(root);
    let ours = |part: &Path| {
        let mut folders = folders.iter();
        folders.any(|dir| part != dir && part.starts_with(dir))
    };
    let mut seen: HashSet<&Path> = HashSet::new();
    let mut parts = Vec::new();
    for path in paths {
        for part in path.ancestors().take_while(|part| *part != root) {
            if !seen.insert(part) {
                break;
            }
            if places.is_some() || ours(part) {
                parts.push(part);
            }
        }
    }
    let links = places.as_ref().map(|places| &places.links);
    let same = |part: &&Path| match (
        fs::read_link(part).ok(),
        links.and_then(|links| links.get(*part)),
    ) {
        (None, None) => true,
        (Some(now), Some((target, place))) => now == *target && leads_to(part, &now) == *place,
        _ => false,
    };
    at_once(&parts, same).into_iter().all(|same| same)
}

fn without_new_links(root: &Path, path: &Path) -> std::io::Result<bool> {
    let places = known_places();
    let folders = own_folders(root);
    let ours = |part: &Path| {
        let mut folders = folders.iter();
        folders.any(|dir| part != dir && part.starts_with(dir))
    };
    let mut parts: Vec<&Path> = path
        .ancestors()
        .take_while(|part| *part != root)
        .filter(|part| places.is_some() || ours(part))
        .collect();
    parts.reverse();
    let mut changed = false;
    for part in parts {
        let now = fs::read_link(part).ok();
        let before = places.as_ref().and_then(|places| places.links.get(part));
        if let (Some((target, place)), Some(now)) = (before, &now)
            && target == now
        {
            if leads_to(part, now) == *place {
                continue;
            }
            return Err(std::io::Error::other(format!(
                "the link {} leads somewhere else now",
                part.display()
            )));
        }
        if now.is_some() {
            if part == root.join(".git") {
                return Err(std::io::Error::other(".git is a link now"));
            }
            // Windows removes a link to a folder like a folder. Neither call follows it.
            fs::remove_file(part).or_else(|_| fs::remove_dir(part))?;
            changed = true;
        }
        if let Some((target, _)) = before
            && fs::symlink_metadata(part).is_err()
        {
            link(target, part)?;
            changed = true;
        }
    }
    Ok(changed)
}

fn real_places(root: &Path, snapshot: Option<&Snapshot>) -> Result<Vec<String>, String> {
    let field = |name: &str| snapshot.and_then(|snapshot| snapshot.manifest.get(name));
    let text = |value: &Value| value.as_str().map(PathBuf::from);
    *known_places() = field("links")
        .and_then(Value::as_object)
        .map(|links| Places {
            links: links
                .iter()
                .filter_map(|(path, to)| Some((path.into(), (text(&to[0])?, text(&to[1])))))
                .collect(),
            shared: field("shared")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .filter_map(|(path, id)| Some((path.into(), id.as_str()?.to_string())))
                .collect(),
        });
    let git = git_dir(root);
    let own = [git.join("lock"), common_dir(&git).join("lock")];
    let mut paths = vec![
        own[0].join("runs"),
        own[1].clone(),
        git.join("hooks"),
        root.join(APPROVALS),
        root.join(FILE_LOCKS),
    ];
    match snapshot {
        Some(snapshot) => {
            let dirs = field("stateDirs").and_then(Value::as_array);
            paths.extend(dirs.into_iter().flatten().filter_map(text));
            paths.extend(HOOK_CONFIGS.map(|path| root.join(path)));
            paths.extend(config_files(root));
            paths.extend(snapshot.field("preCommit").map(|path| root.join(path)));
            let external = field("external").and_then(Value::as_object);
            paths.extend(
                external
                    .into_iter()
                    .flat_map(|files| files.keys())
                    .map(PathBuf::from),
            );
        }
        None => {
            let home = canonical_existing(root);
            let hook = git_hooks_dir(root).map(|dir| commit_script(&dir))?;
            if hook.is_symlink()
                && !canonical_existing(&hook)
                    .zip(home)
                    .is_some_and(|(hook, home)| hook.starts_with(home))
            {
                paths.push(hook);
            }
        }
    }
    let mut changed = Vec::new();
    let mut clear = |path: &Path| match without_new_links(root, path) {
        Ok(true) => {
            changed.push(shown(root, path));
            Ok(())
        }
        Ok(false) => Ok(()),
        Err(error) => Err(format!("could not restore {}: {error}", path.display())),
    };
    if !has_no_new_links(root, paths.iter().map(PathBuf::as_path)) {
        for path in paths {
            clear(&path)?;
        }
    }
    for dir in &own {
        let mut files = Vec::new();
        collect(dir, None, &mut files);
        for file in files.iter().filter(|file| file.is_symlink()) {
            clear(file)?;
        }
    }
    remove_odd_names(root, ".locks", &mut changed)?;
    changed.dedup();
    Ok(changed)
}

fn remove_odd_names(root: &Path, dir: &str, removed: &mut Vec<String>) -> Result<(), String> {
    for entry in fs::read_dir(root.join(dir)).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let is_folder = entry.file_type().is_ok_and(|kind| kind.is_dir());
        if let Some(name) = name.to_str() {
            if is_folder {
                remove_odd_names(root, &format!("{dir}/{name}"), removed)?;
            }
            continue;
        }
        let path = entry.path();
        let done = if is_folder {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
        done.map_err(|error| format!("could not remove {}: {error}", path.display()))?;
        removed.push(format!("{dir}/{}", name.to_string_lossy()));
    }
    Ok(())
}

fn shown(root: &Path, path: &Path) -> String {
    let path = path.strip_prefix(root).unwrap_or(path);
    slash(&path.to_string_lossy())
}

fn count(bytes: Option<&[u8]>, needle: &str) -> usize {
    bytes.map_or(0, |bytes| {
        String::from_utf8_lossy(bytes).matches(needle).count()
    })
}

/// The remote branches that had no reflog when lock first ran in this clone, with the
/// commits they were at: `git clone` writes none. No agent call may change this list.
fn clone_notes(root: &Path) -> PathBuf {
    common_dir(&git_dir(root)).join("lock").join("cloned")
}

/// Writes that list once, before the first agent command that lock checks here.
fn note_clone(root: &Path) -> Result<(), String> {
    let file = clone_notes(root);
    if file.exists() {
        return Ok(());
    }
    let mut text = String::new();
    for (tip, name) in remote_branches(root)? {
        if remote_log(root, &name).is_none() {
            text.push_str(&format!("{tip} {name}\n"));
        }
    }
    fs::create_dir_all(file.parent().unwrap_or(&file))
        .and_then(|_| crate::paths::write(&file, text))
        .map_err(|error| format!("could not note the remote branches: {error}"))
}

fn remote_branches(root: &Path) -> Result<Vec<(String, String)>, String> {
    let refs = git_text(
        root,
        &[
            "for-each-ref",
            "--format=%(objectname) %(refname)",
            "refs/remotes",
        ],
    )?;
    Ok(refs
        .lines()
        .filter_map(|line| line.split_once(' '))
        .map(|(tip, name)| (tip.to_string(), name.to_string()))
        .collect())
}

/// Each move of a remote branch, oldest first, as the commit it moved to and why, or
/// `None` when git keeps no reflog for it.
fn remote_log(root: &Path, name: &str) -> Option<Vec<(String, String)>> {
    let common = common_dir(&git_dir(root));
    if common.join("reftable").is_dir() {
        let text = git_text(root, &["log", "-g", "--format=%H %gs", name, "--"]).ok()?;
        let moves: Vec<(String, String)> = text
            .lines()
            .rev()
            .filter_map(|line| line.split_once(' '))
            .map(|(commit, why)| (commit.to_string(), why.to_string()))
            .collect();
        return (!moves.is_empty()).then_some(moves);
    }
    let bytes = crate::paths::read(common.join("logs").join(name)).ok()?;
    Some(
        String::from_utf8_lossy(&bytes)
            .lines()
            .filter_map(|entry| {
                let commit = entry.split(' ').nth(1)?;
                Some((commit.to_string(), entry.to_string()))
            })
            .collect(),
    )
}

/// The commits that remote branches had after a fetch or the clone, and the branches
/// whose origin nothing in this clone tells. A push also moves a remote branch, so
/// without a reflog a branch proves nothing.
fn fetched(root: &Path) -> Result<(Vec<String>, Vec<String>), String> {
    let cloned = crate::paths::read_text(clone_notes(root)).unwrap_or_default();
    let (mut commits, mut unknown) = (Vec::new(), Vec::new());
    for (tip, name) in remote_branches(root)? {
        let Some(moves) = remote_log(root, &name) else {
            if cloned.lines().any(|line| line == format!("{tip} {name}")) {
                commits.push(tip);
            } else {
                unknown.push(name.trim_start_matches("refs/remotes/").to_string());
            }
            continue;
        };
        let last = moves
            .iter()
            .rev()
            .find(|(_, why)| !why.ends_with("update by push"));
        if let Some((commit, _)) = last
            && git(root, &["cat-file", "-e", commit]).is_ok()
        {
            commits.push(commit.clone());
        }
    }
    Ok((commits, unknown))
}

struct HeadMove<'a> {
    root: &'a Path,
    /// `None` when the snapshot cannot be trusted. Then lock's own notes cannot either.
    snapshot: Option<&'a Snapshot>,
    old: Option<String>,
    branch: Option<String>,
    /// The commit that HEAD is compared with: `old`, unless lock did not accept that.
    trusted: Option<String>,
    clean: Option<bool>,
    known: Option<HashSet<String>>,
    /// Why lock could not tell something, for the person.
    doubts: Vec<String>,
}

impl HeadMove<'_> {
    fn new<'a>(root: &'a Path, origin: Origin, snapshot: Option<&'a Snapshot>) -> HeadMove<'a> {
        HeadMove {
            root,
            snapshot,
            old: origin.head,
            branch: origin.branch,
            trusted: origin.trusted,
            clean: None,
            known: None,
            doubts: Vec::new(),
        }
    }

    fn doubt(&mut self, why: String) {
        if !self.doubts.contains(&why) {
            self.doubts.push(why);
        }
    }

    /// The approvals that a person gave here or that came from a remote.
    fn known(&mut self) -> Result<&HashSet<String>, String> {
        if self.known.is_none() {
            let mut known = HashSet::new();
            let (mut revs, unknown) = fetched(self.root)?;
            revs.extend(self.trusted.clone());
            let revs: Vec<&str> = revs.iter().map(String::as_str).collect();
            let committed = committed_approvals(self.root, &revs)?;
            known.extend(committed.iter().map(Approval::print));
            if let Some(snapshot) = self.snapshot {
                known.extend(pending::remembered_approvals(self.root));
                for path in snapshot.files() {
                    if path.starts_with(&format!("{APPROVALS}/"))
                        && let Some(bytes) = snapshot.read(self.root, &path)?.flatten()
                        && let Ok(record) = parse_approval(&path, &bytes)
                    {
                        known.insert(record.print());
                    }
                }
            }
            if !unknown.is_empty() {
                self.doubt(format!(
                    "git keeps no reflog for {}, so lock cannot tell whether its approvals were fetched or written here. The user can run the command themselves. For later fetches, they can run `git config core.logAllRefUpdates true`.",
                    unknown.join(", ")
                ));
            }
            self.known = Some(known);
        }
        Ok(self.known.get_or_insert_default())
    }

    fn unknown_approvals(&mut self, from: Option<&str>, to: &View) -> Result<Vec<String>, String> {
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

    fn knows_all(&mut self, branch: &Branch) -> Result<bool, String> {
        for record in branch.brought() {
            match record {
                Some(record) if self.known()?.contains(&record.print()) => {}
                _ => return Ok(false),
            }
        }
        Ok(true)
    }

    fn check(&mut self, old: &str, new: &str) -> Result<bool, String> {
        let root = self.root;
        let base = git_text(root, &["merge-base", old, new])?;
        let head = View::Commit(new.to_string());
        if !violations_between(root, &base, new)?.is_empty()
            || !self.unknown_approvals(Some(&base), &head)?.is_empty()
        {
            return Ok(false);
        }
        let (fetched, _) = fetched(root)?;
        let mut branch = Branch::read(root, Some(&base), new, &fetched)?;
        Ok(self.knows_all(&branch)?
            && branch
                .unapproved(|| used_approvals(root, &base))?
                .is_empty())
    }

    /// Whether the first commits of a branch hold locked text as it was before the call.
    /// There is no commit to compare with, only the copy.
    fn check_first(&mut self, new: &str) -> Result<bool, String> {
        let (fetched, _) = fetched(self.root)?;
        let left_out: Vec<String> = fetched.iter().map(|commit| format!("^{commit}")).collect();
        let mut args = vec!["rev-list", new];
        args.extend(left_out.iter().map(String::as_str));
        let added = git_text(self.root, &args)?;
        for commit in added.lines().chain([new]) {
            if !self.holds_copy(commit)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn holds_copy(&mut self, new: &str) -> Result<bool, String> {
        let Some(snapshot) = self.snapshot else {
            return Ok(false);
        };
        let root = self.root;
        let head = View::Commit(new.to_string());
        if !self.unknown_approvals(None, &head)?.is_empty() {
            return Ok(false);
        }
        let approvals: Vec<Approval> = added_approvals(root, None, &head)?
            .into_iter()
            .filter_map(|(_, record)| record)
            .collect();
        let same = |path: &str, id: &str, before: &str, now: Option<&str>| {
            now == Some(before) || leads(approvals.iter(), path, id, Some(before), now)
        };
        let locks = inventory(root, &head)?;
        let files = snapshot.files();
        let committed = head.read_all(root, &files)?;
        let whole = parse_file_locks(snapshot.read(root, FILE_LOCKS)?.flatten().as_deref())?;
        for (path, now) in files.iter().zip(committed) {
            // A file that is not committed yet did not change.
            let (Some(now), Some(before)) = (now, snapshot.read(root, path)?.flatten()) else {
                continue;
            };
            if whole.contains(path) && !same(path, WHOLE_FILE, &hash(&before), Some(&hash(&now))) {
                return Ok(false);
            }
            for region in regions(path, &decode(&before).0).unwrap_or_default() {
                let now = locks
                    .get(&(path.clone(), region.id.clone()))
                    .and_then(|entry| entry.hash.as_deref());
                if !same(path, &region.id, &region.hash, now) {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// Whether HEAD is at a commit that lock accepts, or moved only through such commits.
    /// What lock cannot tell is not clean.
    fn is_clean(&mut self) -> bool {
        if let Some(clean) = self.clean {
            return clean;
        }
        let judged = head::head(self.root).and_then(|new| match (self.trusted.clone(), new) {
            (old, new) if old == new => Ok(true),
            (Some(old), Some(new)) => self.check(&old, &new),
            (None, Some(new)) => self.check_first(&new),
            _ => Ok(false),
        });
        let clean = judged.unwrap_or_else(|error| {
            self.doubt(error);
            false
        });
        self.clean = Some(clean);
        clean
    }

    /// Notes a commit that stays although lock does not accept it, so that a later command
    /// cannot take its locked text or its approvals as given.
    fn do_not_accept(&self, commit: Option<&str>) -> Result<(), String> {
        let Some(commit) = commit else {
            return Ok(());
        };
        if accepted(self.root, Some(commit)).as_deref() != Some(commit) {
            return Ok(());
        }
        let file = unaccepted(self.root);
        let mut list = crate::paths::read_text(&file).unwrap_or_default();
        list.push_str(&format!(
            "{commit} {}\n",
            self.trusted.as_deref().unwrap_or("-")
        ));
        fs::create_dir_all(git_dir(self.root).join("lock"))
            .and_then(|_| crate::paths::write(&file, list))
            .map_err(|error| format!("could not note a commit: {error}"))?;
        keep_state(self.root, &file);
        Ok(())
    }

    fn had_branch(&self, branch: &str) -> bool {
        let log = common_dir(&git_dir(self.root)).join("logs").join(branch);
        let changed = |path: &Path| fs::metadata(path).and_then(|found| found.modified()).ok();
        self.snapshot.is_some_and(|snapshot| {
            changed(&log)
                .zip(changed(&snapshot.dir.join(MANIFEST)))
                .is_some_and(|(branch, call)| branch < call)
        })
    }

    /// Takes HEAD back to where it was when it moved through a commit that lock does not
    /// accept. The other changes of those commits stay staged.
    fn undo(&mut self) -> Result<Option<String>, String> {
        let root = self.root;
        let new = head::head(root)?;
        if self.is_clean() {
            return Ok(None);
        }
        if new == self.old {
            self.do_not_accept(new.as_deref())?;
            return Ok(None);
        }
        let now_on = head::branch(root);
        let same_branch = now_on.is_some() && now_on == self.branch;
        let cannot =
            |error: String| format!("could not undo commits that skipped the lock hook: {error}");
        let note = match (self.old.clone(), new, now_on) {
            (Some(old), Some(new), now_on) => {
                let ancestor = git(root, &["merge-base", "--is-ancestor", &old, &new]).is_ok();
                let own = same_branch || !now_on.is_some_and(|branch| self.had_branch(&branch));
                if own && (ancestor || same_branch) {
                    let commits = git_text(root, &["log", "--format=%h", &format!("{old}..{new}")])
                        .unwrap_or_default();
                    // git refuses a soft reset while a merge is in progress.
                    if in_progress(root) {
                        git(root, &["update-ref", "HEAD", &old, &new]).map_err(cannot)?;
                    } else {
                        git(root, &["reset", "--soft", &old]).map_err(cannot)?;
                    }
                    format!(
                        "lock: HEAD moved through commits with a locked change or an approval that no person approved, so lock undid them ({}) and kept their other changes staged.\n",
                        commits.lines().collect::<Vec<_>>().join(", ")
                    )
                } else {
                    self.do_not_accept(Some(&new))?;
                    return Ok(Some(format!(
                        "lock: HEAD moved with locked changes; `lock check --base {old}` fails, and lock left the commits as they are. Locked text goes back to what it was before them, and agents cannot commit on top of them. The user can approve the changes with `lock approve --base {old}` and commit the approval.\n"
                    )));
                }
            }
            (Some(old), None, Some(branch)) if same_branch => {
                git(root, &["update-ref", &branch, &old]).map_err(cannot)?;
                "lock: the current branch lost its commits, and with them the history of its approvals, so lock put them back.\n".to_string()
            }
            (None, Some(new), Some(branch)) if same_branch => {
                git(root, &["update-ref", "-d", &branch, &new]).map_err(cannot)?;
                "lock: the first commit holds a locked change or an approval that no person approved, so lock undid it and kept its other changes staged.\n".to_string()
            }
            (_, new, _) => {
                self.do_not_accept(new.as_deref())?;
                return Ok(None);
            }
        };
        self.clean = None;
        if self.old != self.trusted {
            self.do_not_accept(self.old.as_deref())?;
        }
        Ok(Some(note))
    }

    fn brought(&mut self, path: &str, now: Option<&[u8]>) -> Result<bool, String> {
        Ok(self.old.is_some()
            && head::head(self.root)? != self.old
            && as_committed(self.root, path, self.old.as_deref(), now)?
            && self.is_clean())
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
    fn returned_to_head(&mut self, path: &str, now: Option<&[u8]>) -> Result<bool, String> {
        Ok(as_committed(self.root, path, self.head.old.as_deref(), now)? && self.head.is_clean())
    }

    fn head_state(&mut self, path: &str, id: &str) -> Result<Option<String>, String> {
        if !self.head_files.contains_key(path) {
            let bytes = committed(self.root, head::head(self.root)?.as_deref(), path)?;
            self.head_files.insert(path.to_string(), bytes);
        }
        let bytes = self.head_files.get(path).and_then(Option::as_deref);
        Ok(bytes.and_then(|bytes| lock_state(path, id, bytes)))
    }

    fn allows(
        &mut self,
        path: &str,
        id: &str,
        from: Option<&str>,
        to: Option<&str>,
    ) -> Result<bool, String> {
        match self.records.allow(path, id, from, to) {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            // An approval that cannot be judged does not count, and the person hears why.
            Err(error) => self.head.doubt(error),
        }
        Ok(to.is_some() && self.head_state(path, id)?.as_deref() == to && self.head.is_clean())
    }
}

/// A file as a commit has it, or `None` when the commit does not have it.
fn committed(root: &Path, commit: Option<&str>, path: &str) -> Result<Option<Vec<u8>>, String> {
    match commit {
        Some(commit) => View::Commit(commit.to_string()).read(root, path),
        None => Ok(None),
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
        match finish(root, &snapshot) {
            Ok(message) => messages.extend(message),
            Err(error) => messages.push(format!("lock: {error}")),
        }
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
        Found::Broken => return finish_broken(root, &snapshot_key).map(Some),
        Found::Sealed(snapshot) => snapshot,
    };
    crate::trace::step("after: opened snapshot");
    let result = finish(root, &snapshot);
    crate::trace::step("after: settled");
    result
}

/// How a person gets past a check that keeps failing.
fn left_open(root: &Path, name: &str, error: &str) -> String {
    format!(
        "lock could not check what this command changed: {error}. Until it can, agent commands do not start here. Ask the user to repair what git or lock could not read. If that is not possible, the user can run `lock check`, look at the last commits, and then delete {} and {}",
        runs(root).join(name).display(),
        marker(root, name).display()
    )
}

/// Settles a snapshot, and lets go of it only when that worked. When settling fails, the
/// locked text goes back to the commit from before the call. When that fails too, the
/// snapshot stays, and the next check tries again.
fn finish(root: &Path, snapshot: &Snapshot) -> Result<Option<String>, String> {
    let name = snapshot.name();
    let settled = settle(root, snapshot);
    if settled.is_err() && snapshot.spoiled.get() {
        return finish_broken(root, &name).map(Some);
    }
    let result = settled.or_else(|error: String| -> Result<_, String> {
        let restored = recover(root, snapshot.origin(), Some(snapshot)).map_err(|second| {
            if second == error {
                error.clone()
            } else {
                format!("{error}; {second}")
            }
        })?;
        Ok(Some(format!(
            "lock could not check this call completely: {error}.\n\n{}",
            if restored.is_empty() {
                "No locked text differs from the last commit without an approval.".into()
            } else {
                format!("lock went back to the commit before the call.\n{restored}")
            }
        )))
    });
    match result {
        Ok(message) => {
            discard(root, &name);
            Ok(message)
        }
        Err(error) => {
            // git cannot tell which changes were approved, but lock has the text from before.
            let restored = put_copies_back(root, snapshot);
            let mut kept = Snapshot::new(
                snapshot.dir.clone(),
                snapshot.manifest.clone(),
                snapshot.kept.clone(),
            );
            if let Some(manifest) = kept.manifest.as_object_mut() {
                manifest.insert(UNSETTLED.into(), json!(true));
            }
            kept.save(root);
            let error = left_open(root, &name, &error);
            Err(match restored.is_empty() {
                true => error,
                false => format!(
                    "{error}. Until then lock put locked text back to what it was before this command: {}. The user finds the changes in `lock approve`",
                    restored.join(", ")
                ),
            })
        }
    }
}

/// Puts locked text back from the copy when git cannot say what a call changed or whether it
/// was approved. The person can still approve each change. Only a merge or rebase of the
/// person may change locked text without an approval, so it is left alone.
fn put_copies_back(root: &Path, snapshot: &Snapshot) -> Vec<String> {
    let mut restored = Vec::new();
    if snapshot.manifest.get("inProgress") == Some(&Value::Bool(true)) && in_progress(root) {
        return restored;
    }
    let copy = |path: &str| {
        let name = snapshot.manifest.get("files")?.get(path)?.as_str()?;
        snapshot.copy(name).ok()
    };
    let whole = parse_file_locks(copy(FILE_LOCKS)).unwrap_or_default();
    for path in snapshot.files() {
        let now = crate::paths::read(root.join(&path)).ok();
        let Some(before) = copy(&path).filter(|before| now.as_deref() != Some(before)) else {
            continue;
        };
        if path == FILE_LOCKS {
            // An agent may add locks and nothing else.
            let listed = parse_file_locks(now.as_deref()).unwrap_or_default();
            if !whole.iter().all(|path| listed.contains(path))
                && put(root, &path, Some(before)).is_ok()
            {
                restored.push(path);
            }
            continue;
        }
        let save = |id: &str, old: (Option<String>, &str), new: (Option<String>, &str)| {
            pending::save(root, &path, id, old, new, None, snapshot.requester());
        };
        if whole.contains(&path) {
            if now.as_deref().map(hash) != Some(hash(before))
                && put(root, &path, Some(before)).is_ok()
            {
                let text = |bytes: Option<&[u8]>| {
                    String::from_utf8_lossy(bytes.unwrap_or_default()).into_owned()
                };
                save(
                    WHOLE_FILE,
                    (Some(hash(before)), &text(Some(before))),
                    (now.as_deref().map(hash), &text(now.as_deref())),
                );
                restored.push(path.clone());
            }
            continue;
        }
        let old = match regions(&path, &decode(before).0) {
            Ok(old) => old,
            Err(_) => {
                // The markers were broken before the call, so all between them counts as locked.
                let kept = now.as_deref().map(|now| keep_guarded(&path, before, now));
                let bytes = match &kept {
                    Some(Guarded::Unchanged) => continue,
                    Some(Guarded::Restored(bytes)) => bytes,
                    Some(Guarded::Unclear) | None => before,
                };
                if put(root, &path, Some(bytes)).is_ok() {
                    restored.push(path.clone());
                }
                continue;
            }
        };
        let text = now.as_deref().map(|now| decode(now).0);
        let new = text.and_then(|text| regions(&path, &text).ok());
        let new = new.unwrap_or_default();
        let found = |id: &str| new.iter().find(|region| region.id == id);
        let changed: Vec<_> = old
            .iter()
            .filter(|region| found(&region.id).is_none_or(|now| now.hash != region.hash))
            .collect();
        if changed.is_empty() {
            continue;
        }
        let ids: Vec<&str> = changed.iter().map(|region| region.id.as_str()).collect();
        let kept = now
            .as_deref()
            .filter(|_| ids.iter().all(|id| found(id).is_some()))
            .and_then(|now| splice(&path, before, now, &ids));
        if put(root, &path, Some(kept.as_deref().unwrap_or(before))).is_err() {
            continue;
        }
        for region in changed {
            let now = found(&region.id);
            save(
                &region.id,
                (Some(region.hash.clone()), &region.text),
                (
                    now.map(|now| now.hash.clone()),
                    now.map_or("", |now| now.text.as_str()),
                ),
            );
            restored.push(format!("{path} :: {}", region.id));
        }
    }
    restored
}

/// The same for a snapshot that changed or went missing during its call.
fn finish_broken(root: &Path, name: &str) -> Result<String, String> {
    let message =
        fail_closed(root, Origin::of(root, name)).map_err(|error| left_open(root, name, &error))?;
    discard(root, name);
    Ok(message)
}

/// A snapshot that changed or went missing during a call cannot say what the call
/// changed, so lock assumes the worst: commits that hold a locked change are undone,
/// locked text goes back to the last commit, open in-chat tickets and approvals that are
/// not committed are dropped, and the commit hook is put back. Nothing the call wrote is
/// trusted.
fn fail_closed(root: &Path, origin: Option<Origin>) -> Result<String, String> {
    real_places(root, None)?;
    ask::drop_tickets(root);
    pending::forget_approvals(root);
    let notes = clone_notes(root);
    overwrite(root, &notes, b"")
        .map_err(|error| format!("could not reset lock's notes: {error}"))?;
    let origin = match origin {
        Some(origin) => origin,
        None => Origin {
            trusted: accepted(root, head::head(root)?.as_deref()),
            head: head::head(root)?,
            branch: head::branch(root),
        },
    };
    let restored = recover(root, origin, None)?;
    Ok(format!(
        "lock: its snapshot of this call was changed or deleted while the call ran, so lock cannot tell what the call changed. It dropped open approval prompts and approvals that were not committed, and put locked text back to the last commit. The user finds text that was put back in `lock approve`.{} Do not touch lock's files in the git directory. Ask the user to run `lock check`.",
        if restored.is_empty() {
            String::new()
        } else {
            format!("\n{restored}\n")
        }
    ))
}

/// Locked files that lock cannot read, or whose committed version it cannot read, go back
/// to `base`.
fn restore_unreadable(root: &Path, base: &str) -> Result<Vec<String>, String> {
    let mut restored = Vec::new();
    let base = View::Commit(base.to_string());
    if disk_locks(root).is_err() {
        put(root, FILE_LOCKS, base.read(root, FILE_LOCKS)?.as_deref())?;
        restored.push(FILE_LOCKS.to_string());
    }
    let marked = base.marked(root)?;
    let unreadable =
        |path: &str, bytes: &[u8]| !bytes.contains(&0) && regions(path, &decode(bytes).0).is_err();
    for (path, committed) in marked.iter().zip(base.read_all(root, &marked)?) {
        let now = read_disk(&root.join(path));
        let Some(committed) = committed.filter(|bytes| now != Ok(Some(bytes.clone()))) else {
            continue;
        };
        let broken = match &now {
            Ok(now) => now.as_ref().is_some_and(|now| unreadable(path, now)),
            Err(_) => true,
        };
        if broken || unreadable(path, &committed) {
            put(root, path, Some(&committed))?;
            restored.push(format!("{path} (broken markers)"));
        }
    }
    Ok(restored)
}

/// Removes the approvals in the working tree that neither a person gave here nor a fetch
/// brought, so they allow nothing.
fn drop_unknown_approvals(root: &Path, head: &mut HeadMove) -> Result<Vec<String>, String> {
    let mut files = Vec::new();
    walk(root, APPROVALS, &mut files)?;
    let commit = head::head(root)?;
    let committed = match &commit {
        Some(commit) => View::Commit(commit.clone()).read_all(root, &files)?,
        None => vec![None; files.len()],
    };
    let mut dropped = Vec::new();
    for (path, committed) in files.iter().zip(committed) {
        let now = read_disk(&root.join(path)).unwrap_or_default();
        if now.is_some() && now == committed {
            continue;
        }
        let known = match now.as_deref().map(|now| parse_approval(path, now)) {
            Some(Ok(record)) => head.known()?.contains(&record.print()),
            _ => false,
        };
        if !known {
            put(root, path, committed.as_deref())?;
            dropped.push(path.clone());
        }
    }
    let staged = head.unknown_approvals(commit.as_deref(), &View::Index)?;
    unstage(root, &staged)?;
    dropped.extend(staged);
    dropped.sort();
    dropped.dedup();
    Ok(dropped)
}

fn unstage(root: &Path, paths: &[String]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut args = vec!["--literal-pathspecs", "reset", "-q", "--"];
    args.extend(paths.iter().map(String::as_str));
    git(root, &args)
        .map(|_| ())
        .map_err(|error| format!("could not unstage approvals no person gave: {error}"))
}

/// Goes back to the commit from before a call that lock could not settle. Every part runs
/// although another one fails, HEAD first: comparing with a commit that the call made
/// would find nothing. Returns what it put back, one line each.
fn recover(root: &Path, origin: Origin, snapshot: Option<&Snapshot>) -> Result<String, String> {
    let mut errors: Vec<String> = Vec::new();
    let mut lines = real_places(root, snapshot)?;
    if let Some(snapshot) = snapshot {
        match restore_state(root, snapshot) {
            Ok(state) => lines.extend(state),
            Err(error) => errors.push(error),
        }
    }
    let mut head = HeadMove::new(root, origin, snapshot);
    match head.undo() {
        Ok(note) => lines.extend(note.map(|note| note.trim().to_string())),
        Err(error) => errors.push(error),
    }
    if let Some(snapshot) = snapshot {
        match restore_hook_files(root, snapshot) {
            Ok(files) => lines.extend(files),
            Err(error) => errors.push(error),
        }
        match restore_settings(root, snapshot) {
            Ok(settings) => lines.extend(settings.undone),
            Err(error) => errors.push(error),
        }
    }
    match drop_unknown_approvals(root, &mut head) {
        Ok(dropped) => lines.extend(dropped),
        Err(error) => errors.push(error),
    }
    // A commit that lock does not accept and could not undo is nothing to go back to.
    let now = head::head(root)?;
    let base = if head.is_clean() {
        now
    } else {
        head.trusted.clone()
    };
    match base {
        Some(base) => match restore_text(root, &base) {
            Ok(restored) => lines.extend(restored),
            Err(error) => errors.push(error),
        },
        None if snapshot.is_some() => {
            errors.push("there is no commit to go back to".into());
        }
        None => {}
    }
    if let Err(error) = keep_git_hook(root) {
        errors.push(error);
    }
    errors.sort();
    errors.dedup();
    if !errors.is_empty() {
        return Err(errors.join("; "));
    }
    lines.extend(head.doubts);
    Ok(lines
        .iter()
        .map(|line| format!("  {line}"))
        .collect::<Vec<_>>()
        .join("\n"))
}

/// Puts locked text that no approval covers back to `base`. The person can still approve
/// what it was.
fn restore_text(root: &Path, base: &str) -> Result<Vec<String>, String> {
    let mut restored = restore_unreadable(root, base)?;
    let commit = View::Commit(base.to_string());
    for problem in violations_to_repair(root, base)? {
        let (path, id) = (&problem.before.path, &problem.before.id);
        if *id == WHOLE_FILE && problem.after.is_none() {
            let mut files = disk_locks(root)?;
            files.push(path.clone());
            let text = format!("{:#}\n", json!({ "files": files }));
            put(root, FILE_LOCKS, Some(text.as_bytes()))?;
        }
        let Some(old) = commit.read(root, path)? else {
            continue;
        };
        let bytes = match read_disk(&root.join(path)) {
            Ok(Some(current)) if id != WHOLE_FILE => {
                splice(path, &old, &current, &[id]).unwrap_or(old)
            }
            _ => old,
        };
        put(root, path, Some(&bytes))?;
        let after = problem.after.as_ref();
        pending::save(
            root,
            path,
            id,
            (problem.before.hash.clone(), &problem.before.text),
            (
                after.and_then(|entry| entry.hash.clone()),
                after.map_or("", |entry| entry.text.as_str()),
            ),
            problem.stays.as_deref(),
            crate::card::requester(),
        );
        restored.push(format!("{path} :: {id}"));
    }
    Ok(restored)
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
    let mut failed = None;
    let clean = has_no_new_links(root, paths.iter().map(PathBuf::as_path));
    for path in paths {
        if !clean {
            without_new_links(root, &path)
                .map_err(|error| format!("could not restore {}: {error}", path.display()))?;
        }
        let key = path.to_string_lossy();
        let before = recorded.get(key.as_ref()).and_then(Value::as_str);
        let now = crate::paths::read(&path).ok();
        let same = match (before, &now) {
            (Some(name), Some(now)) => snapshot.has(name, now),
            (before, now) => before.is_none() && now.is_none(),
        };
        if same {
            continue;
        }
        let before = before.map(|name| snapshot.copy(name)).transpose()?;
        // A hooks folder inside the working tree, such as one that core.hooksPath
        // points to, holds tracked files that a checkout or a pull updates. A file that
        // git put where its commit has it is not the call's own work.
        let tracked = path
            .strip_prefix(&base)
            .ok()
            .filter(|_| !git.as_ref().is_some_and(|git| path.starts_with(git)))
            .map(|rel| slash(&rel.to_string_lossy()));
        if let Some(rel) = tracked
            && as_committed(root, &rel, old_head, now.as_deref())?
        {
            continue;
        }
        // The other files go back all the same.
        if let Err(error) = set(root, &path, before) {
            failed = Some(format!("could not restore {key}: {error}"));
            continue;
        }
        changed.push(shown(&base, &path));
    }
    match failed {
        Some(error) => Err(error),
        None => Ok(changed),
    }
}

/// Whether a tracked file is as git has it after a call: it holds its content at
/// HEAD, or it is gone because HEAD moved away from the commit that had it. This is
/// the state that a checkout, a pull, or a merge leaves, and returning a file to its
/// committed state is allowed, as it is for locked text.
fn as_committed(
    root: &Path,
    rel: &str,
    old_head: Option<&str>,
    now: Option<&[u8]>,
) -> Result<bool, String> {
    let at_head = committed(root, head::head(root)?.as_deref(), rel)?;
    Ok(match now {
        Some(now) => at_head.is_some_and(|committed| hash(&committed) == hash(now)),
        None => at_head.is_none() && committed(root, old_head, rel)?.is_some(),
    })
}

/// Puts back the hook files that a call changed so that lock may no longer run.
fn restore_hook_files(root: &Path, snapshot: &Snapshot) -> Result<Vec<String>, String> {
    let husky = snapshot.manifest.get("husky") == Some(&Value::Bool(true));

    let mut undone = Vec::new();
    for path in &snapshot.files() {
        let config = HOOK_CONFIGS.contains(&path.as_str());
        if !config && !is_pre_commit(path) {
            continue;
        }
        let before = snapshot.read(root, path)?.unwrap_or(None);
        let now = crate::paths::read(root.join(path)).ok();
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
            let script = script.as_deref().unwrap_or_default();
            u8::from(up_to_check(script, husky).is_some()) + u8::from(runs_check(script, husky))
        };
        let hook_changed = !config
            && !(husky && keeps_check(old.as_deref(), new.as_deref()))
            && !(now.is_some()
                && as_committed(root, path, None, now.as_deref())?
                && count(now.as_deref(), "# lock") >= count(before.as_deref(), "# lock")
                && checks(&new) >= checks(&old));
        if weakened || hook_changed {
            put(root, path, before.as_deref())?;
            undone.push(path.clone());
        }
    }
    for path in restore_modes(root, snapshot)? {
        if !undone.contains(&path) {
            undone.push(path);
        }
    }
    Ok(undone)
}

fn restore_configs(root: &Path, snapshot: &Snapshot) -> Result<(), String> {
    let copies = snapshot.manifest.get("configs").and_then(Value::as_object);
    for path in config_files(root) {
        let shown = path.to_string_lossy();
        let Some(copy) = copies.and_then(|copies| copies.get(shown.as_ref())) else {
            continue;
        };
        let done = match copy.as_str() {
            Some(name) => overwrite(root, &path, snapshot.copy(name)?),
            None => remove(root, &path),
        };
        done.map_err(|error| format!("could not restore {shown}: {error}"))?;
    }
    Ok(())
}

struct Settings {
    undone: Vec<String>,
    /// Whether a change was kept for the person to apply again.
    kept: bool,
    husky_moved: bool,
}

/// Puts back settings outside the repository that a call used to turn hooks off.
fn restore_settings(root: &Path, snapshot: &Snapshot) -> Result<Settings, String> {
    let mut undone = Vec::new();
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
        let now = crate::paths::read(&full).ok();
        let same = match (copy.as_str(), &now) {
            (Some(name), Some(now)) => snapshot.has(name, now),
            (name, now) => name.is_none() && now.is_none(),
        };
        if same {
            continue;
        }
        let Some(kind) = guard::external_kind(&full) else {
            continue;
        };
        let before = copy.as_str().map(|name| snapshot.copy(name)).transpose()?;
        let before = before.map(<[u8]>::to_vec);
        let text = |bytes: &Option<Vec<u8>>| {
            bytes
                .as_deref()
                .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
        };
        if guard::weakens(kind, text(&before).as_deref(), text(&now).as_deref()) {
            set(root, &full, before.as_deref())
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
        let before = (text(local), text(global));
        if let Some(moved) = guard::restore_hooks_paths(root, &before) {
            // The value can also come from an included file or from the worktree. Then the
            // configuration files go back as they were.
            if guard::hooks_paths(root, None) != before {
                restore_configs(root, snapshot)?;
            }
            if guard::hooks_paths(root, None) != before {
                return Err("git still takes its hooks from another folder than before the call. Check `git config --show-origin --get-all core.hooksPath`".into());
            }
            undone.push("core.hooksPath".into());
            husky_moved = moved.0.is_some_and(|path| path.ends_with("/_"));
        }
    }
    Ok(Settings {
        undone,
        kept: settings_kept,
        husky_moved,
    })
}

/// What a call may not do while a merge or a rebase of the person is in progress. Locked
/// text may change then, but what is committed is judged like any other commit, and the
/// hook that judges the result has to stay.
fn settle_merge(
    root: &Path,
    snapshot: &Snapshot,
    unlinked: Vec<String>,
    state_note: Option<String>,
) -> Result<Option<String>, String> {
    let mut undone = unlinked;
    undone.extend(restore_hook_files(root, snapshot)?);
    undone.extend(restore_settings(root, snapshot)?.undone);
    let mut head = HeadMove::new(root, snapshot.origin(), Some(snapshot));
    let note = head.undo()?;
    let commit = head::head(root)?;
    let before = snapshot.files();
    let mut approvals = Vec::new();
    walk(root, APPROVALS, &mut approvals)?;
    for path in approvals {
        let old = snapshot.read(root, &path)?.flatten();
        let now = read_disk(&root.join(&path))?;
        let known = now == old
            || now == committed(root, commit.as_deref(), &path)?
            || match now.as_deref().map(|now| parse_approval(&path, now)) {
                Some(Ok(record)) => head.known()?.contains(&record.print()),
                _ => false,
            };
        if !known {
            put(root, &path, old.as_deref())?;
            undone.push(path);
        }
    }
    let mut staged = head.unknown_approvals(commit.as_deref(), &View::Index)?;
    staged.retain(|path| !before.contains(path));
    unstage(root, &staged)?;
    undone.extend(staged);
    undone.sort();
    undone.dedup();
    let undone = (!undone.is_empty()).then(|| {
        format!(
            "lock: this command changed {}, which only a person may change, so lock put it back.",
            undone.join(", ")
        )
    });
    let mut lines: Vec<String> = note.into_iter().chain(undone).collect();
    if !lines.is_empty() {
        lines.extend(head.doubts.iter().map(|doubt| format!("lock: {doubt}")));
    }
    lines.extend(state_note);
    Ok((!lines.is_empty()).then(|| lines.join("\n\n")))
}

const EMPTY_BLOBS: [&str; 2] = [
    "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391",
    "473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813",
];

fn restore_index(root: &Path, snapshot: &Snapshot, paths: &[String]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let head = head::head(root)?;
    if head.as_deref() != snapshot.field("head") {
        let mut args = vec!["--literal-pathspecs", "reset", "-q", "--"];
        args.extend(paths.iter().map(String::as_str));
        return git(root, &args).map(|_| ());
    }
    let copy = snapshot.dir.join(INDEX);
    let before = if copy.exists() {
        index_entries(root, Some(&copy), paths)?
    } else {
        Vec::new()
    };
    let now = index_entries(root, None, paths)?;
    let mut input = String::new();
    let mut announced = Vec::new();
    for path in paths {
        let of = |entries: &[(String, String)]| -> Vec<String> {
            let entries = entries.iter().filter(|(_, name)| name == path);
            entries.map(|(entry, _)| entry.clone()).collect()
        };
        let (old, new) = (of(&before), of(&now));
        if old == new {
            continue;
        }
        let object = |entry: &String| entry.split(' ').nth(1).map(str::to_string);
        let length = old
            .iter()
            .chain(&new)
            .find_map(object)
            .map_or(40, |id| id.len());
        input.push_str(&format!("0 {}\t{path}\0", "0".repeat(length)));
        let is_empty = |entry| object(entry).is_some_and(|id| EMPTY_BLOBS.contains(&id.as_str()));
        if old.iter().any(is_empty)
            && read_disk(&root.join(path))?.is_some_and(|bytes| !bytes.is_empty())
            && committed(root, head.as_deref(), path)?.is_none()
        {
            announced.push(path.as_str());
            continue;
        }
        for entry in old {
            input.push_str(&format!("{entry}\t{path}\0"));
        }
    }
    if input.is_empty() {
        return Ok(());
    }
    feed(root, &["update-index", "-z", "--index-info"], input)?;
    if !announced.is_empty() {
        let mut args = vec!["--literal-pathspecs", "add", "-f", "-N", "--"];
        args.extend(announced);
        git(root, &args)?;
    }
    Ok(())
}

fn settle(root: &Path, snapshot: &Snapshot) -> Result<Option<String>, String> {
    let unlinked = real_places(root, Some(snapshot))?;
    crate::trace::step("settle: looked for links");
    // lock's own state goes back first, whatever else the call did.
    let state = restore_state(root, snapshot)?;
    let state_note = (!state.is_empty()).then(|| {
        format!(
            "lock: this command changed {}, which holds lock's own state or the git hooks, so lock put it back. Do not touch these files.",
            state.join(", ")
        )
    });
    crate::trace::step("settle: compared lock's own state");
    if snapshot.manifest.get("inProgress") == Some(&Value::Bool(true)) && in_progress(root) {
        // A merge or rebase stopped on a conflict; the commit hook judges the result.
        return settle_merge(root, snapshot, unlinked, state_note);
    }
    let mut undone: Vec<String> = unlinked;
    let mut put_back: Vec<ask::Ask> = Vec::new();
    let copied = snapshot.files();

    let mut head = HeadMove::new(root, snapshot.origin(), Some(snapshot));

    // The lock configuration: an agent may add whole-file locks and nothing else.
    let mut config: Vec<String> = copied
        .iter()
        .filter(|path| path.starts_with(".locks/"))
        .cloned()
        .collect();
    let mut present = Vec::new();
    walk(root, ".locks", &mut present)?;
    for path in present {
        if !config.contains(&path) {
            config.push(path);
        }
    }
    for path in config {
        let before = snapshot.read(root, &path)?.unwrap_or(None);
        let now = crate::paths::read(root.join(&path)).ok();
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
        if head.brought(&path, now.as_deref())? {
            continue;
        }
        put(root, &path, before.as_deref())?;
        undone.push(path);
    }

    crate::trace::step("settle: compared the lock configuration");
    // The hook files must keep running lock.
    undone.extend(restore_hook_files(root, snapshot)?);
    crate::trace::step("settle: compared hook files");
    let settings = restore_settings(root, snapshot)?;
    crate::trace::step("settle: compared settings");
    undone.extend(settings.undone);
    undone.sort();
    undone.dedup();

    let mut judge = Judge {
        root,
        records: disk_approvals(root, None, true)?,
        head,
        head_files: HashMap::new(),
    };
    let head_note = judge.head.undo()?;
    crate::trace::step("settle: looked at HEAD and the approvals");

    if snapshot.field("index") != index_state(root).as_deref() {
        let now = head::head(root)?;
        let unknown = judge.head.unknown_approvals(now.as_deref(), &View::Index)?;
        unstage(root, &unknown)?;
        undone.extend(unknown);
        undone.sort();
        undone.dedup();
    }

    // Whole-file locks, as the configuration listed them before the command.
    // A list that was broken before it takes no lock away; the last commit has them.
    let whole = match parse_file_locks(snapshot.read(root, FILE_LOCKS)?.flatten().as_deref()) {
        Ok(listed) => listed,
        Err(_) => {
            let list = committed(root, snapshot.field("head"), FILE_LOCKS)?;
            parse_file_locks(list.as_deref())?
        }
    };
    // Locked files that the command moved or deleted, which lock brings back.
    let mut brought_back: Vec<String> = Vec::new();
    for path in &whole {
        let Some(before) = snapshot.read(root, path)? else {
            continue;
        };
        let now = crate::paths::read(root.join(path)).ok();
        let (from, to) = (before.as_deref().map(hash), now.as_deref().map(hash));
        if judge.allows(path, WHOLE_FILE, from.as_deref(), to.as_deref())?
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

    crate::trace::step("settle: compared files locked as a whole");
    // Locked regions inside files.
    let hashes = snapshot.manifest.get("hashes");
    let unchanged = at_once(&copied, |path| {
        let now = crate::paths::read(root.join(path)).ok();
        let recorded = hashes.and_then(|all| all.get(path));
        now.is_some() && recorded == Some(&json!(fingerprint(now.as_deref())))
    });
    for (path, unchanged) in copied.iter().zip(unchanged) {
        if unchanged {
            continue;
        }
        if path.starts_with(".locks/") || !supports_markers(path) || whole.contains(path) {
            continue;
        }
        let Some(Some(before)) = snapshot.read(root, path)? else {
            continue;
        };
        let now = crate::paths::read(root.join(path)).ok();
        if now.as_deref() == Some(before.as_slice()) {
            continue;
        }
        let (before_text, _) = decode(&before);
        let old = match regions(path, &before_text) {
            Ok(old) => old,
            Err(error) => {
                if judge.returned_to_head(path, now.as_deref())? {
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
            if judge.allows(path, &region.id, Some(&region.hash), to)?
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

    crate::trace::step("settle: compared locked regions");
    // A move such as git mv also stages the deletion of the old path. With the file
    // back on disk, its index entry goes back too, so git status shows no staged move.
    // A copy that the command made at a new path stays.
    let staged = restore_index(root, snapshot, &brought_back);

    // What lock could not tell matters only when it put something back.
    let doubts = judge.head.doubts;
    let head_note = head_note.map(|note| {
        if put_back.is_empty() && !doubts.is_empty() {
            format!("{note}\nlock: {}", doubts.join("\nlock: "))
        } else {
            note
        }
    });
    if undone.is_empty() && put_back.is_empty() && broken.is_empty() && state_note.is_none() {
        return Ok(head_note);
    }
    let mut lines = Vec::new();
    if !put_back.is_empty() {
        lines.push(ask::put_back(&put_back, snapshot.requester()));
        lines.extend(doubts.iter().map(|doubt| format!("lock: {doubt}")));
    }
    lines.extend(broken);
    if !undone.is_empty() {
        lines.push(format!(
            "lock: this command changed {}, which only a person may change, so lock put it back.{}",
            undone.join(", "),
            if settings.kept {
                " If the user changed the settings themselves while the command ran, nothing is lost: they can apply the change again with `lock approve` in their own terminal."
            } else if settings.husky_moved {
                " This looks like the setup of Husky. Ask the user to run it once themselves, for example with `npx husky`. After that, installing packages changes nothing here."
            } else {
                ""
            }
        ));
    }
    if !brought_back.is_empty() {
        lines.push(format!(
            "lock: the command moved or deleted {}, so lock put it back. Moving or deleting locked text needs the user's approval. A copy the command made at a new path is still there.",
            brought_back.join(", ")
        ));
    }
    if let Err(error) = staged {
        lines.push(format!(
            "lock could not put back what was staged for {}: {error}. Ask the user to look at `git status`.",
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
        let manifest = json!({
            "started": epoch_seconds() - started_ago,
            "background": background,
            "owner": owner,
        });
        Snapshot::new(PathBuf::new(), manifest, BTreeMap::new())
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
