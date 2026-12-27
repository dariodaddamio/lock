//! Which files mention a lock marker, in the working tree, in the index and in HEAD: what
//! `git grep` answers, without git.
//!
//! The index and HEAD name each file by the hash of its content. Most files in the working
//! tree hold that same content, and lock reads them all anyway, so it hashes what it read.
//! Where the hash is the one in the index or in HEAD, the committed content is known, and no
//! object has to be unpacked. Only for the others lock reads the object itself.
//!
//! Hashing takes longer than reading, so lock does it only where the committed content can
//! hold a lock: not for an image, and not for a file that is watched anyway because the
//! marker is in the working tree.

use super::config::{Settings, plain_environment};
use super::ignore::{Patterns, Rules};
use super::index;
use super::objects::{Id, Store, blob_id, from_hex, tree_id};
use super::{LONGEST_COMMITTED, MOST_BYTES, at_once, fill, read, read_rest};
use crate::hook::common_dir;
use crate::paths::{open, plain, read_text};
use crate::regions::supports_markers;
use crate::repo::{MOST_CONTENT, git_dir};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};

/// What lock looks for.
const MARKER: &[u8] = b"LOCKED:";
/// Larger files are left to git, so that some of them at once cannot use up the memory.
const LARGEST: u64 = 1 << 26;
/// git for Windows does not open longer paths unless it is told to.
const LONGEST: usize = if cfg!(windows) { 240 } else { 1_000 };
/// How many threads read. More only wait for the disk and for the virus scanner.
const READERS: usize = 8;
/// How much of a file is read at first. Few files are larger.
const AT_ONCE: usize = 1 << 16;
/// A few small folder objects can name each other so often that a commit seems to hold
/// billions of files. More files than this are left to git.
const MOST_FILES: usize = 1_000_000;
/// Each level takes some of the stack, and Windows gives a program little of it.
const MOST_LEVELS: usize = 200;

pub struct Scan {
    /// What `git grep --untracked` finds.
    pub worktree: Vec<String>,
    /// What `git grep --cached` and `git grep <HEAD>` find besides that, as far as a lock in
    /// it would count.
    pub committed: Vec<String>,
    /// The content of the files in `worktree`.
    pub contents: HashMap<String, Vec<u8>>,
    held: Committed,
    store: Store,
}

impl Scan {
    #[cfg(test)]
    pub fn at_head(&self, path: &str) -> Option<&Id> {
        self.held.head.get(path.as_bytes())
    }

    /// Whether git can give back all of these files as HEAD has them, as far as HEAD has them.
    /// The hash of a file on disk does not say that git still has it.
    pub fn keeps(&self, paths: &[String]) -> bool {
        let mut wanted: BTreeSet<Id> = self.held.commit.into_iter().collect();
        for path in paths {
            let Some(ids) = self.held.on_the_way(path.as_bytes()) else {
                return false;
            };
            wanted.extend(ids);
        }
        let wanted: Vec<Id> = wanted.into_iter().collect();
        at_once(&wanted, |id| self.store.keeps_once(id))
            .into_iter()
            .all(|kept| kept)
    }
}

/// Looks for markers. `None` when lock is not sure to find the same files as git.
/// `settings` are those that lock read from the files; without them it asks git.
pub fn scan(root: &Path, settings: Option<&Settings>, head: Option<&str>) -> Option<Scan> {
    if !super::ON || !plain_environment() {
        return None;
    }
    let listed;
    let settings = match settings {
        Some(settings) => settings,
        None => {
            listed = Settings::from_git(root)?;
            &listed
        }
    };
    // An error in this code must not end the hook: agents take that as a yes.
    std::panic::catch_unwind(|| search(root, settings, head)).ok()?
}

/// What the index and HEAD say about the working tree.
struct Committed {
    /// The objects of each file that can hold a lock.
    wanted: HashMap<Vec<u8>, Vec<Id>>,
    /// Every file in HEAD with the object that holds it.
    head: HashMap<Vec<u8>, Id>,
    /// The folders in HEAD, each with a slash at the end, with their objects.
    folders: HashMap<Vec<u8>, Id>,
    commit: Option<Id>,
}

impl Committed {
    /// The objects that git reads to get at a file in HEAD: its folders and the file itself.
    /// Nothing for a file that HEAD does not have, and `None` when a folder is not known.
    fn on_the_way(&self, path: &[u8]) -> Option<Vec<Id>> {
        let Some(id) = self.head.get(path) else {
            return Some(Vec::new());
        };
        let slashes = memchr::memchr_iter(b'/', path).map(|at| at + 1);
        let folders = [0].into_iter().chain(slashes);
        let mut ids = folders
            .map(|end| self.folders.get(&path[..end]).copied())
            .collect::<Option<Vec<Id>>>()?;
        ids.push(*id);
        Some(ids)
    }
}

/// Whether a lock in this file would count. lock cannot tell for a name that is no text.
fn can_hold_locks(path: &[u8]) -> bool {
    std::str::from_utf8(path).map_or(true, supports_markers)
}

fn committed(git: &Path, store: &Store, head: Option<&str>) -> Option<Committed> {
    let staged = index::read(&git.join("index"))?;
    let mut folders = HashMap::new();
    let (commit, files) = match head {
        Some(head) => {
            let commit = from_hex(head)?;
            let tree = tree_of(store, &commit)?;
            (Some(commit), files_of(store, tree, &staged, &mut folders)?)
        }
        None => (None, Vec::new()),
    };
    let mut wanted: HashMap<Vec<u8>, Vec<Id>> = HashMap::new();
    let staged = staged.iter().filter(|entry| entry.is_searched());
    let searched = files.iter().filter(|file| file.is_searched());
    for (path, id) in staged
        .map(|entry| (&entry.path, entry.id))
        .chain(searched.map(|file| (&file.path, file.id)))
        .filter(|(path, _)| can_hold_locks(path))
    {
        let ids = wanted.entry(path.clone()).or_default();
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Some(Committed {
        wanted,
        head: files.into_iter().map(|file| (file.path, file.id)).collect(),
        folders,
        commit,
    })
}

fn search(root: &Path, settings: &Settings, head: Option<&str>) -> Option<Scan> {
    let git = git_dir(root);
    let common = common_dir(&git);
    let whole = settings.suit_git() && has_whole_refs(&common);
    if !whole || !is_plain(root, &git, &common, settings)? {
        return None;
    }
    crate::trace::step("scan: checked the repository");
    let store = Store::new(&common);
    let outside = Rules::new(Patterns::read(&settings.excludes_file()?, 0)?, None);
    let own = Patterns::read(&common.join("info").join("exclude"), 0)?;
    let walk = Walk {
        root,
        store: &store,
        longest: match cfg!(windows) && settings.is_true("core.longpaths")? {
            true => LONGEST_COMMITTED,
            false => LONGEST,
        },
        content: AtomicU64::new(0),
        fold: settings.is_true("core.ignorecase")?,
        committed: OnceLock::new(),
        state: Mutex::new(State {
            jobs: vec![Job::Folder(String::new(), Rules::new(own, Some(outside)))],
            open: 1,
            unsure: false,
        }),
        changed: Condvar::new(),
    };
    let found = walk.run(|| committed(&git, &store, head))?;
    crate::trace::step("scan: read the working tree");
    let mut held = walk.committed.into_inner()??;
    let wanted = std::mem::take(&mut held.wanted);

    // A file that git tracks and ignores, that is gone, or that changed is not known yet.
    let contents: HashMap<String, Vec<u8>> = found.files.into_iter().collect();
    let mut unknown = BTreeSet::new();
    let mut marked = found.marked;
    for (path, ids) in &wanted {
        let on_disk = std::str::from_utf8(path).is_ok_and(|path| contents.contains_key(path));
        if !on_disk {
            unknown.extend(ids.iter().filter(|id| !marked.contains_key(*id)));
        }
    }
    let unknown: Vec<Id> = unknown.into_iter().collect();
    let read = at_once(&unknown, |id| {
        let (kind, content) = store.read(id)?;
        (kind == "blob").then(|| memchr::memmem::find(&content, MARKER).is_some())
    });
    for (id, holds) in unknown.into_iter().zip(read) {
        marked.insert(id, holds?);
    }
    let mut committed = BTreeSet::new();
    for (path, ids) in wanted {
        if ids.iter().any(|id| marked.get(id) == Some(&true)) {
            committed.insert(String::from_utf8(path).ok()?);
        }
    }
    crate::trace::step("scan: read what differs from HEAD");
    let mut worktree: Vec<String> = contents.keys().cloned().collect();
    worktree.sort();
    Some(Scan {
        worktree,
        committed: committed.into_iter().collect(),
        contents,
        held,
        store,
    })
}

/// The folder that git takes its hooks from, as `git rev-parse --git-path hooks` shows it.
/// `None` when a setting names it, or when lock is not sure.
pub fn hooks_folder(root: &Path, settings: &Settings) -> Option<String> {
    let git = git_dir(root);
    let common = common_dir(&git);
    if settings.last("core.hookspath").is_some() || !is_plain(root, &git, &common, settings)? {
        return None;
    }
    if root.join(".git").is_dir() {
        return Some(".git/hooks".into());
    }
    Some(format!("{}/hooks", plain(&fs::canonicalize(common).ok()?)))
}

/// Whether git would work here, in this folder, and in a way that this code knows.
fn is_plain(root: &Path, git: &Path, common: &Path, settings: &Settings) -> Option<bool> {
    let not_a_link = |path: &Path| fs::symlink_metadata(path).is_ok_and(|at| !at.is_symlink());
    let known = settings.iter().all(|setting| {
        let key = setting.key.as_str();
        (!key.starts_with("extensions.") || key == "extensions.worktreeconfig")
            && key != "core.worktree"
    });
    let version = settings.last("core.repositoryformatversion");
    Some(
        known
            && matches!(version, None | Some(Some("0" | "1")))
            && !settings.is_true("core.bare")?
            && not_a_link(&root.join(".git"))
            && is_whole(&root.join(".git"), git, common)
            && (not_a_link(&git.join("index")) || !git.join("index").exists())
            && [root, &root.join(".git"), git].into_iter().all(is_owned),
    )
}

/// Whether git can read the file with the packed refs. It ends at a line that it does not
/// know, and then the check after a command could not put anything back.
fn has_whole_refs(common: &Path) -> bool {
    let text = match read(&common.join("packed-refs"), LARGEST) {
        Ok(text) => text,
        Err(error) => return error.kind() == ErrorKind::NotFound,
    };
    let is_id = |id: &[u8]| std::str::from_utf8(id).is_ok_and(|id| from_hex(id).is_some());
    let Some(lines) = text.strip_suffix(b"\n") else {
        return text.is_empty();
    };
    lines
        .split(|byte| *byte == b'\n')
        .enumerate()
        .all(|(at, line)| match line {
            [b'#', ..] => at == 0 && line.starts_with(b"# pack-refs with:"),
            [b'^', id @ ..] => at > 0 && is_id(id),
            _ => line.len() > 41 && line[40] == b' ' && is_id(&line[..40]),
        })
}

/// Whether git takes `dot_git` for a repository, and reads the same folders for it as lock.
fn is_whole(dot_git: &Path, git: &Path, common: &Path) -> bool {
    // git wants this space, and `git_dir` does not.
    let named = !dot_git.is_file()
        || read(dot_git, LARGEST).is_ok_and(|text| text.starts_with(b"gitdir: "));
    // Only another worktree has this file. Elsewhere it makes git take its objects and its
    // hooks from another folder.
    let shared = match read_text(git.join("commondir")) {
        Ok(text) => dot_git.is_file() && !text.trim().is_empty(),
        Err(error) => error.kind() == ErrorKind::NotFound,
    };
    // git does not follow a link here.
    let head = fs::symlink_metadata(git.join("HEAD"))
        .and_then(|found| match found.is_file() {
            true => read_text(git.join("HEAD")),
            false => Err(ErrorKind::InvalidData.into()),
        })
        .unwrap_or_default();
    let head = head.trim_end();
    let is_head = head.starts_with("ref: refs/") || from_hex(head).is_some();
    named && shared && is_head && common.join("objects").is_dir() && common.join("refs").is_dir()
}

#[cfg(windows)]
fn is_owned(path: &Path) -> bool {
    super::windows::owned(path)
}

#[cfg(not(windows))]
fn is_owned(path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    unsafe extern "C" {
        safe fn geteuid() -> u32;
    }
    fs::metadata(path).is_ok_and(|found| found.uid() == geteuid())
}

#[cfg(windows)]
fn is_folder_link(kind: fs::FileType) -> bool {
    std::os::windows::fs::FileTypeExt::is_symlink_dir(&kind)
}

#[cfg(not(windows))]
fn is_folder_link(_kind: fs::FileType) -> bool {
    false
}

struct Tracked {
    path: Vec<u8>,
    mode: u32,
    id: Id,
}

impl Tracked {
    fn is_searched(&self) -> bool {
        self.mode & 0o170_000 == 0o100_000
    }
}

const FOLDER: u32 = 0o040_000;
const SUBMODULE: u32 = 0o160_000;

/// What a folder object lists, by name. `None` when git would not have written it like this:
/// with another mode, order or name, or a name that is there twice, the commands of git do
/// not agree about what is in it.
fn folder(store: &Store, id: &Id) -> Option<Vec<Tracked>> {
    let (kind, content) = store.read(id)?;
    if kind != "tree" {
        return None;
    }
    let mut found: Vec<Tracked> = Vec::new();
    let mut names = HashSet::new();
    let mut rest = content.as_slice();
    // git sorts a folder as if its name ended with a slash.
    let mut last = Vec::new();
    while !rest.is_empty() {
        let space = memchr::memchr(b' ', rest)?;
        let mode = match &rest[..space] {
            b"40000" => FOLDER,
            b"100644" => 0o100_644,
            b"100755" => 0o100_755,
            // Written by very old versions of git.
            b"100664" => 0o100_664,
            b"120000" => 0o120_000,
            b"160000" => SUBMODULE,
            _ => return None,
        };
        rest = &rest[space + 1..];
        let end = memchr::memchr(0, rest)?;
        let name = &rest[..end];
        let mut place = name.to_vec();
        if mode == FOLDER {
            place.push(b'/');
        }
        if name.is_empty() || name.contains(&b'/') || place <= last || !names.insert(name) {
            return None;
        }
        last = place;
        found.push(Tracked {
            path: name.to_vec(),
            mode,
            id: rest.get(end + 1..end + 21)?.try_into().ok()?,
        });
        rest = &rest[end + 21..];
    }
    Some(found)
}

fn tree_of(store: &Store, commit: &Id) -> Option<Id> {
    let (kind, content) = store.read(commit)?;
    let tree = content.strip_prefix(b"tree ")?.get(..40)?;
    (kind == "commit").then(|| from_hex(std::str::from_utf8(tree).ok()?))?
}

/// Every file in a commit. The index mostly lists the same files, so lock builds from it
/// what the folder objects would be. A folder whose hash is the one that the commit has
/// needs no reading: the hash proves that the index lists just what the commit holds.
/// `folders` gets the object of each folder in the commit, and of some that are only in the
/// index.
fn files_of(
    store: &Store,
    tree: Id,
    staged: &[index::Staged],
    folders: &mut HashMap<Vec<u8>, Id>,
) -> Option<Vec<Tracked>> {
    let mut built = HashMap::new();
    build(staged, 0, 0, &mut built)?;
    folders.extend(built.iter().map(|(path, (id, _))| (path.to_vec(), *id)));
    let mut files = Vec::with_capacity(staged.len());
    let mut open = vec![(Vec::new(), tree)];
    let mut bytes = 0;
    while let Some((path, id)) = open.pop() {
        folders.insert(path.clone(), id);
        if let Some((same, entries)) = built.get(path.as_slice())
            && *same == id
        {
            files.extend(entries.iter().map(|entry| Tracked {
                path: entry.path.clone(),
                mode: entry.mode,
                id: entry.id,
            }));
            continue;
        }
        for inside in folder(store, &id)? {
            if files.len() + open.len() > MOST_FILES || path.len() > LONGEST_COMMITTED {
                return None;
            }
            let mut full = path.clone();
            full.extend_from_slice(&inside.path);
            bytes += full.len();
            if bytes > MOST_BYTES {
                return None;
            }
            if inside.mode == FOLDER {
                full.push(b'/');
                open.push((full, inside.id));
            } else {
                files.push(Tracked {
                    path: full,
                    ..inside
                });
            }
        }
    }
    files.retain(|file| file.mode != SUBMODULE);
    Some(files)
}

/// The hash of the folder object for these entries, which all start with the same `base`
/// bytes, and with it the hash of each folder below, by its path with a slash at the end. The
/// hash is `None` with a file in conflict below: such a file is in the index more than once,
/// and a folder object that has it more than once is one that git does not read the same way.
fn build<'a>(
    entries: &'a [index::Staged],
    base: usize,
    level: usize,
    built: &mut HashMap<&'a [u8], (Id, &'a [index::Staged])>,
) -> Option<Option<Id>> {
    let mut content = Vec::new();
    let mut whole = true;
    let mut at = 0;
    while at < entries.len() {
        let entry = &entries[at];
        let name = &entry.path[base..];
        match memchr::memchr(b'/', name) {
            Some(slash) => {
                let folder = &entry.path[..base + slash + 1];
                let count = entries[at..].partition_point(|next| next.path.starts_with(folder));
                if level == MOST_LEVELS {
                    return None;
                }
                let file = &folder[..folder.len() - 1];
                if entries[..at]
                    .binary_search_by(|entry| entry.path.as_slice().cmp(file))
                    .is_ok()
                {
                    return None;
                }
                let id = build(&entries[at..at + count], base + slash + 1, level + 1, built)?;
                whole &= id.is_some();
                content.extend_from_slice(b"40000 ");
                content.extend_from_slice(&name[..slash]);
                content.push(0);
                content.extend_from_slice(&id.unwrap_or_default());
                at += count;
            }
            None => {
                whole &= entry.stage == 0;
                content.extend_from_slice(format!("{:o} ", entry.mode).as_bytes());
                content.extend_from_slice(name);
                content.push(0);
                content.extend_from_slice(&entry.id);
                at += 1;
            }
        }
    }
    if !whole {
        return Some(None);
    }
    let id = tree_id(&content)?;
    let folder = entries.first().map_or(&[][..], |entry| &entry.path[..base]);
    built.insert(folder, (id, entries));
    Some(Some(id))
}

enum Job {
    /// A folder, as its path with a slash at the end, and the patterns that hold above it.
    Folder(String, Arc<Rules>),
    Files(Vec<String>),
}

struct State {
    jobs: Vec<Job>,
    /// The jobs that wait and the ones that a thread works on.
    open: usize,
    unsure: bool,
}

struct Walk<'a> {
    root: &'a Path,
    store: &'a Store,
    longest: usize,
    content: AtomicU64,
    /// Whether git takes `A` and `a` for the same name here.
    fold: bool,
    /// Read while the threads already look through the folders. `None` in it when lock cannot
    /// read the index or HEAD.
    committed: OnceLock<Option<Committed>>,
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct Found {
    /// The files with a marker, and what they hold.
    files: Vec<(String, Vec<u8>)>,
    /// Whether the object with this content holds a marker.
    marked: HashMap<Id, bool>,
}

impl Walk<'_> {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn run(&self, committed: impl FnOnce() -> Option<Committed>) -> Option<Found> {
        let readers = std::thread::available_parallelism().map_or(4, |count| count.get());
        let found = std::thread::scope(|scope| {
            let threads: Vec<_> = (0..readers.min(READERS))
                .map(|_| scope.spawn(|| self.work()))
                .collect();
            // The threads wait for this, so it has to come whatever happens.
            let committed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(committed));
            let _ = self.committed.set(committed.ok().flatten());
            crate::trace::step("scan: read the index and HEAD");
            self.store.open_packs();
            let mut all = Found::default();
            for thread in threads {
                let found = thread.join().ok()?;
                all.files.extend(found.files);
                all.marked.extend(found.marked);
            }
            Some(all)
        })?;
        (!self.state().unsure).then_some(found)
    }

    fn work(&self) -> Found {
        let mut found = Found::default();
        let mut buffer = vec![0; AT_ONCE];
        let mut text = Vec::new();
        loop {
            let job = {
                let mut state = self.state();
                loop {
                    if state.unsure || state.open == 0 {
                        return found;
                    }
                    if let Some(job) = state.jobs.pop() {
                        break job;
                    }
                    state = self
                        .changed
                        .wait(state)
                        .unwrap_or_else(|poison| poison.into_inner());
                }
            };
            // Without this, a panic here would leave the other threads waiting.
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match job {
                Job::Folder(path, rules) => self.folder(&path, rules),
                Job::Files(paths) => paths
                    .into_iter()
                    .try_for_each(|path| self.file(path, &mut buffer, &mut text, &mut found))
                    .map(|()| Vec::new()),
            }));
            let mut state = self.state();
            match done {
                Ok(Some(jobs)) => {
                    state.open += jobs.len();
                    state.jobs.extend(jobs);
                }
                _ => state.unsure = true,
            }
            state.open -= 1;
            drop(state);
            self.changed.notify_all();
        }
    }

    /// The jobs in one folder: its files, and the folders in it that git would look into.
    fn folder(&self, path: &str, above: Arc<Rules>) -> Option<Vec<Job>> {
        let full = self.root.join(path);
        let entries = match fs::read_dir(&full) {
            Ok(entries) => entries,
            // It was there a moment ago, and git passes over such a folder too.
            Err(error) if error.kind() == ErrorKind::NotFound && !path.is_empty() => {
                return Some(Vec::new());
            }
            Err(_) => return None,
        };
        let entries = entries.collect::<Result<Vec<_>, _>>().ok()?;
        let mut names = Vec::with_capacity(entries.len());
        for entry in &entries {
            let name = entry.file_name().into_string().ok()?;
            if cfg!(target_os = "macos") && !has_one_unicode_form(&name) {
                return None;
            }
            names.push(name);
        }
        // git does not look into another repository below the root.
        if !path.is_empty()
            && names.iter().any(|name| may_be(name, ".git"))
            && is_repository(&full)?
        {
            return Some(Vec::new());
        }
        let rules = match names.iter().any(|name| may_be(name, ".gitignore")) {
            true => Rules::new(
                Patterns::read(&full.join(".gitignore"), path.len())?,
                Some(above),
            ),
            false => above,
        };
        let mut jobs = Vec::new();
        let mut files = Vec::new();
        for (entry, name) in entries.iter().zip(&names) {
            if name.eq_ignore_ascii_case(".git") {
                // Where git tells large letters from small ones, `.GIT` is a common name.
                if self.fold || name == ".git" {
                    continue;
                }
                return None;
            }
            let kind = entry.file_type().ok()?;
            let mut inside = format!("{path}{name}");
            let ignored = |is_folder| rules.ignores(inside.as_bytes(), is_folder, self.fold);
            if kind.is_dir() {
                if ignored(true) {
                    continue;
                }
                if !is_ordinary(name) {
                    return None;
                }
                inside.push('/');
                jobs.push(Job::Folder(inside, rules.clone()));
            } else if kind.is_file() {
                if !ignored(false) {
                    if !is_ordinary(name)
                        || self.root.as_os_str().len() + inside.len() > self.longest
                    {
                        return None;
                    }
                    // The listing has the size already. It decides only which thread reads.
                    let size = match cfg!(windows) {
                        true => entry.metadata().map_or(0, |found| found.len()),
                        false => 0,
                    };
                    files.push((inside, size));
                }
            } else if cfg!(not(windows)) && kind.is_symlink() {
                continue;
            } else if !(ignored(true) && (ignored(false) || is_folder_link(kind))) {
                // git follows some kinds of links to a folder and not others. When a pattern
                // for folders matches, that is all the same: git then either ignores the
                // link as a folder, or passes over it as a link.
                return None;
            }
        }
        let (mut part, mut bytes) = (Vec::new(), 0);
        for (file, size) in files {
            part.push(file);
            bytes += size;
            if part.len() == 16 || bytes > 1 << 18 {
                jobs.push(Job::Files(std::mem::take(&mut part)));
                bytes = 0;
            }
        }
        if !part.is_empty() {
            jobs.push(Job::Files(part));
        }
        Some(jobs)
    }

    fn file(
        &self,
        path: String,
        buffer: &mut [u8],
        text: &mut Vec<u8>,
        found: &mut Found,
    ) -> Option<()> {
        let opened = open(&self.root.join(&path)).and_then(|file| {
            let count = fill(&file, buffer, 0)?;
            Ok((file, count))
        });
        let (file, count) = match opened {
            Ok(opened) => opened,
            Err(error) if error.kind() == ErrorKind::NotFound => return Some(()),
            // git names the files that it cannot read.
            Err(_) => return None,
        };
        let counts = can_hold_locks(path.as_bytes());
        if count == buffer.len() && !counts {
            if !has_marker(&file, buffer).ok()? {
                return Some(());
            }
            // The search went on in the same buffer.
            fill(&file, buffer, 0)
                .ok()
                .filter(|again| *again == count)?;
        }
        let rest;
        let content = if count < buffer.len() {
            &buffer[..count]
        } else {
            rest = read_rest(&file, buffer, LARGEST).ok()?;
            &rest
        };
        if memchr::memmem::find(content, MARKER).is_some() {
            // `Scan::keeps` asks for these later. Looking now lets the other threads go on.
            let committed = self.committed.wait().as_ref()?;
            for id in committed.on_the_way(path.as_bytes()).unwrap_or_default() {
                self.store.keeps_once(&id);
            }
            let size = content.len() as u64;
            if self.content.fetch_add(size, Ordering::Relaxed) + size > MOST_CONTENT {
                return None;
            }
            found.files.push((path, content.to_vec()));
            return Some(());
        }
        if !counts {
            return Some(());
        }
        let committed = self.committed.wait().as_ref()?;
        if let Some(wanted) = committed.wanted.get(path.as_bytes()) {
            // git may have stored the file with other line ends, and those change nothing
            // about a marker, which is on one line.
            let stored = match without_returns(content, text) {
                true => blob_id(text),
                false => None,
            };
            let id = match stored {
                Some(id) if wanted.contains(&id) => Some(id),
                _ => blob_id(content),
            };
            found.marked.extend(id.map(|id| (id, false)));
        }
        Some(())
    }
}

/// Whether a file that starts with what is in `buffer` holds the marker. Looks at one part at a
/// time: an image can be large, and loading all of it takes longer than looking.
fn has_marker(file: &File, buffer: &mut [u8]) -> std::io::Result<bool> {
    // A marker can start in one part and end in the next.
    const KEPT: usize = MARKER.len() - 1;
    if file.metadata()?.len() > LARGEST {
        return Err(ErrorKind::FileTooLarge.into());
    }
    let (mut at, mut count) = (buffer.len() as u64, buffer.len());
    loop {
        if memchr::memmem::find(&buffer[..count], MARKER).is_some() {
            return Ok(true);
        }
        // Fewer bytes than fit mean that the file ended.
        if count < buffer.len() {
            return Ok(false);
        }
        // It can grow while lock reads it.
        if at > LARGEST {
            return Err(ErrorKind::FileTooLarge.into());
        }
        buffer.copy_within(count - KEPT.., 0);
        let more = fill(file, &mut buffer[KEPT..], at)?;
        at += more as u64;
        count = KEPT + more;
    }
}

/// Whether the file system may take this name in a listing for `known`, which is in lower
/// case. A yes only means that lock opens the file by its known name to find out.
fn may_be(name: &str, known: &str) -> bool {
    name.eq_ignore_ascii_case(known)
        || !name.is_ascii() && name.to_uppercase() == known.to_ascii_uppercase()
}

/// Puts the content with `\n` for each `\r\n` into `text`. `false` when it has none.
fn without_returns(content: &[u8], text: &mut Vec<u8>) -> bool {
    text.clear();
    let mut from = 0;
    for at in memchr::memchr_iter(b'\r', content) {
        if content.get(at + 1) == Some(&b'\n') {
            text.extend_from_slice(&content[from..at]);
            from = at + 1;
        }
    }
    if from == 0 {
        return false;
    }
    text.extend_from_slice(&content[from..]);
    true
}

/// Whether git takes a folder below the root for another repository, which it does not look
/// into. `None` when that is not plain to see.
fn is_repository(folder: &Path) -> Option<bool> {
    let git = folder.join(".git");
    let found = match fs::symlink_metadata(&git) {
        Ok(found) => found,
        Err(error) if error.kind() == ErrorKind::NotFound => return Some(false),
        Err(_) => return None,
    };
    if found.is_symlink() {
        return None;
    }
    let dir = if found.is_dir() {
        git.clone()
    } else {
        git_dir(folder)
    };
    is_whole(&git, &dir, &common_dir(&dir)).then_some(true)
}

fn has_one_unicode_form(name: &str) -> bool {
    name.chars().all(|letter| {
        matches!(letter,
            '\0'..='\u{7f}'
            | '\u{a0}'..='\u{2ff}'
            | '\u{400}'..='\u{482}'
            | '\u{3041}'..='\u{3096}'
            | '\u{30a1}'..='\u{30fa}'
            | '\u{4e00}'..='\u{9fff}'
            | '\u{ac00}'..='\u{d7a3}')
    })
}

/// Whether every program on Windows can open a file with this name.
fn is_ordinary(name: &str) -> bool {
    if !cfg!(windows) {
        return true;
    }
    const DEVICES: [&str; 6] = ["con", "prn", "aux", "nul", "conin$", "conout$"];
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let stem = stem.to_ascii_lowercase();
    let port = ["com", "lpt"].iter().any(|kind| {
        stem.strip_prefix(kind)
            .is_some_and(|number| number.chars().count() == 1)
    });
    !name.ends_with(['.', ' ']) && !port && !DEVICES.contains(&stem.as_str())
}
