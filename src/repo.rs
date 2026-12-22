//! Locks and approvals as git sees them: in a commit, in the index, or in the
//! working tree.

use crate::head;
use crate::hook::common_dir;
use crate::paths::{eq, normalize};
use crate::regions::{self, hash, supports_markers};
use serde_json::{Value, json};
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{ChildStdout, Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

pub const APPROVALS: &str = ".locks/approvals";
pub const FILE_LOCKS: &str = ".locks/files.json";
/// The region id that stands for a whole-file lock.
pub const WHOLE_FILE: &str = "file";

pub(crate) fn epoch_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

pub(crate) fn utc_time() -> String {
    let seconds = epoch_seconds() as i64;
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

pub(crate) fn lock_state(path: &str, id: &str, bytes: &[u8]) -> Option<String> {
    if id == WHOLE_FILE {
        return Some(hash(bytes));
    }
    regions::regions(path, &regions::decode(bytes).0)
        .ok()?
        .into_iter()
        .find(|region| region.id == id)
        .map(|region| region.hash)
}

/// Every git process that lock judges by starts here. Replacement objects and grafts
/// make git show another history than the one that is committed, and any command can add
/// them, so git ignores them. Its messages stay in English, because `grep` reads them.
fn git_command(root: &Path) -> Command {
    let mut command = Command::new("git");
    command
        .args(["-c", "core.quotepath=off"])
        .args(["-c", "advice.graftFileDeprecated=false"])
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_GRAFT_FILE", "/dev/null")
        .env("LC_ALL", "C")
        .current_dir(root)
        .stdin(Stdio::null());
    command
}

fn run_git(root: &Path, args: &[&str]) -> Result<Output, String> {
    git_command(root)
        .args(args)
        .output()
        .map_err(|error| format!("could not run git: {error}"))
}

pub fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = run_git(root, args)?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let error = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(if error.is_empty() {
        format!("git {} failed ({})", args.join(" "), output.status)
    } else {
        error
    })
}

pub fn git_text(root: &Path, args: &[&str]) -> Result<String, String> {
    git(root, args).map(|bytes| String::from_utf8_lossy(&bytes).trim().to_string())
}

/// The names in a list that git ends with NUL, and apart from them those that are not
/// valid UTF-8. lock cannot open a file under such a name.
fn nul_names(bytes: &[u8]) -> (Vec<String>, Vec<String>) {
    let (mut names, mut odd) = (Vec::new(), Vec::new());
    for name in bytes
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
    {
        match std::str::from_utf8(name) {
            Ok(name) => names.push(name.to_string()),
            Err(_) => odd.push(String::from_utf8_lossy(name).into_owned()),
        }
    }
    (names, odd)
}

fn odd_name(name: &str) -> String {
    format!("the file name {name} is not valid UTF-8, so lock cannot check it. Rename the file")
}

fn nul_paths(bytes: &[u8]) -> Result<Vec<String>, String> {
    let (names, odd) = nul_names(bytes);
    match odd.first() {
        Some(name) => Err(odd_name(name)),
        None => Ok(names),
    }
}

/// A file in the working tree, or `None` when there is none at this path. A file that is
/// there and cannot be read is an error.
pub fn read_disk(path: &Path) -> Result<Option<Vec<u8>>, String> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::NotFound | ErrorKind::NotADirectory | ErrorKind::InvalidFilename
            ) || path.is_dir() =>
        {
            Ok(None)
        }
        Err(error) => Err(format!("could not read {}: {error}", path.display())),
    }
}

/// The commit that `rev` names. `None` only for a HEAD on a branch without commits; any
/// other name that leads to no commit is an error.
pub fn commit_of(root: &Path, rev: &str) -> Result<Option<String>, String> {
    let name = format!("{rev}^{{commit}}");
    match git_text(root, &["rev-parse", "--verify", "--quiet", &name]) {
        Ok(commit) => Ok(Some(commit)),
        Err(_) if rev == "HEAD" && head::head(root)?.is_none() => Ok(None),
        Err(_) => Err(format!(
            "git cannot read the commit {rev}, so lock has nothing to compare with. Run `git fsck` to see what is missing"
        )),
    }
}

/// Where the locks are read from.
#[derive(Clone, Debug)]
pub enum View {
    Worktree,
    Index,
    Commit(String),
}

impl View {
    /// Paths that mention `LOCKED:`, found with `git grep` so large repositories stay
    /// fast, and what git could not read while it looked.
    fn grep(&self, root: &Path) -> Result<(Vec<String>, String), String> {
        // A setting of the user must not color the names or change where git looks.
        let mut args = vec![
            "grep",
            "--no-color",
            "--no-recurse-submodules",
            "-l",
            "-z",
            "-F",
            "-e",
            "LOCKED:",
        ];
        match self {
            View::Worktree => args.push("--untracked"),
            View::Index => args.push("--cached"),
            View::Commit(rev) => {
                args.push(rev);
                args.push("--");
            }
        }
        let output = run_git(root, &args)?;
        let said = String::from_utf8_lossy(&output.stderr);
        // git ends with 1 when it found nothing, and also goes on after a file that it
        // could not read.
        if !matches!(output.status.code(), Some(0 | 1)) {
            return Err(format!("git could not look for locks: {}", said.trim()));
        }
        let unread: Vec<&str> = said
            .lines()
            .filter(|line| line.starts_with("error:") || line.starts_with("fatal:"))
            .collect();
        let prefix = match self {
            View::Commit(rev) => format!("{rev}:"),
            _ => String::new(),
        };
        let (names, odd) = nul_names(&output.stdout);
        if let Some(name) = odd.iter().find(|name| supports_markers(name)) {
            return Err(odd_name(name.strip_prefix(&prefix).unwrap_or(name)));
        }
        let mut found: Vec<String> = names
            .into_iter()
            .map(|name| name.strip_prefix(&prefix).unwrap_or(&name).to_string())
            .collect();
        found.sort();
        found.dedup();
        Ok((found, unread.join("\n")))
    }

    /// Paths that mention `LOCKED:`. A file that git cannot read is an error, because it
    /// could hold a lock.
    pub fn marked(&self, root: &Path) -> Result<Vec<String>, String> {
        match self.grep(root)? {
            (found, unread) if unread.is_empty() => Ok(found),
            (_, unread) => Err(format!("git could not look for locks: {unread}")),
        }
    }

    /// The files in the working tree that mention `LOCKED:`. An unreadable one only gives
    /// a warning: when git tracks a lock in it, `marked_anywhere` finds it, and the check
    /// stops because it cannot read the file. Any other one lock never saw.
    pub fn marked_on_disk(root: &Path) -> Result<Vec<String>, String> {
        let (found, unread) = View::Worktree.grep(root)?;
        if !unread.is_empty() {
            eprintln!("lock: warning: a lock in a file that cannot be read is not seen: {unread}");
        }
        Ok(found)
    }

    /// Paths that mention `LOCKED:` in the worktree, the index, or HEAD. Shell snapshots
    /// use this, because a command can change attributes or ignore rules, and those must
    /// not decide which files are protected. `worktree` is what `marked_on_disk` found,
    /// which the caller also needs for `unsupported_among`.
    pub fn marked_anywhere(
        root: &Path,
        worktree: &[String],
        head: Option<&str>,
    ) -> Result<Vec<String>, String> {
        let mut found = worktree.to_vec();
        // Both take git about as long, so they run at the same time.
        let (index, committed) = std::thread::scope(|scope| {
            let index = scope.spawn(|| View::Index.marked(root));
            let committed = match head {
                Some(head) => View::Commit(head.to_string()).marked(root),
                None => Ok(Vec::new()),
            };
            (index.join(), committed)
        });
        found.extend(index.map_err(|_| "could not look for locks in the index")??);
        found.extend(committed?);
        found.sort();
        found.dedup();
        Ok(found)
    }

    fn files(&self, root: &Path, dir: &str) -> Result<Vec<String>, String> {
        let output = match self {
            View::Worktree => git(
                root,
                &[
                    "ls-files",
                    "-z",
                    "--cached",
                    "--others",
                    "--exclude-standard",
                    "--",
                    dir,
                ],
            ),
            View::Index => git(root, &["ls-files", "-z", "--cached", "--", dir]),
            View::Commit(rev) => git(
                root,
                &["ls-tree", "-z", "-r", "--name-only", rev, "--", dir],
            ),
        };
        output.and_then(|bytes| nul_paths(&bytes))
    }

    /// One file, or `None` when the view does not have it.
    pub fn read(&self, root: &Path, path: &str) -> Result<Option<Vec<u8>>, String> {
        Ok(self.read_all(root, &[path.to_string()])?.pop().flatten())
    }

    /// Reads many files in one go. `None` stands for a file that the view does not have;
    /// a file that it has and git cannot read is an error. Outside the working tree, two
    /// git processes serve every file, because starting git once per file is slow on
    /// large repositories, and slowest on Windows.
    pub fn read_all(&self, root: &Path, paths: &[String]) -> Result<Vec<Option<Vec<u8>>>, String> {
        if let View::Worktree = self {
            return paths
                .iter()
                .map(|path| read_disk(&root.join(path)))
                .collect();
        }
        let ids = self.blobs(root, paths)?;
        let wanted: Vec<(&str, &str)> = ids
            .iter()
            .zip(paths)
            .filter_map(|(id, path)| Some((id.as_deref()?, path.as_str())))
            .collect();
        let mut contents = objects(root, &wanted)?.into_iter();
        ids.iter()
            .zip(paths)
            .map(|(id, path)| match id {
                None => Ok(None),
                Some(_) => match contents.next() {
                    Some((kind, bytes)) if kind == "blob" => Ok(Some(bytes)),
                    _ => Err(format!("git did not return the content of {path}")),
                },
            })
            .collect()
    }

    /// The object that holds each file, or `None` when the view does not have the file.
    /// git answers with NUL between the names, because a name can hold a line break.
    fn blobs(&self, root: &Path, paths: &[String]) -> Result<Vec<Option<String>>, String> {
        // No commit holds a path like these, and git refuses to look for some of them.
        let possible = |path: &String| {
            !path.starts_with('/')
                && !path
                    .split('/')
                    .any(|part| matches!(part, "" | "." | ".." | ".git"))
        };
        let mut args = vec!["--literal-pathspecs"];
        match self {
            View::Commit(rev) => args.extend(["ls-tree", "-r", "-z", rev, "--"]),
            _ => args.extend(["ls-files", "-s", "-z", "--"]),
        }
        let wanted: Vec<&str> = paths
            .iter()
            .filter(|path| possible(path))
            .map(String::as_str)
            .collect();
        if wanted.is_empty() {
            return Ok(vec![None; paths.len()]);
        }
        if fits(&wanted) {
            args.extend(&wanted);
        }
        let listed = git(root, &args)?;
        let mut found: HashMap<&[u8], String> = HashMap::new();
        for entry in listed.split(|byte| *byte == 0).filter(|e| !e.is_empty()) {
            let parsed = entry.iter().position(|byte| *byte == b'\t').and_then(|at| {
                let fields: Vec<&str> = std::str::from_utf8(&entry[..at])
                    .ok()?
                    .split_whitespace()
                    .collect();
                let [mode, second, third] = fields[..] else {
                    return None;
                };
                Some((mode, second, third, &entry[at + 1..]))
            });
            let Some((mode, second, third, path)) = parsed else {
                return Err("git listed files in a form that lock does not know".into());
            };
            let id = match self {
                View::Commit(_) => third,
                // While a file has a conflict, the index has no single version of it.
                _ if third != "0" => continue,
                _ => second,
            };
            // A submodule is a commit of another repository, not a file.
            if mode != "160000" {
                found.insert(path, id.to_string());
            }
        }
        Ok(paths
            .iter()
            .map(|path| found.get(path.as_bytes()).cloned())
            .collect())
    }
}

/// Whether these names fit on a command line. Windows allows 32,767 characters for all
/// of it. Without them git lists every file, which is right too, only slower.
fn fits(names: &[&str]) -> bool {
    names.iter().map(|name| name.len() + 3).sum::<usize>() < 16_000
}

/// The kind and the content of git objects, each given as its id and a name for messages.
/// One thread writes the ids while this one reads, because git stops reading when nobody
/// takes its answers. Ids hold no line break, so a line per id is safe.
fn objects(root: &Path, wanted: &[(&str, &str)]) -> Result<Vec<(String, Vec<u8>)>, String> {
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let mut child = git_command(root)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("could not run git: {error}"))?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err("could not talk to git".into());
    };
    let input: String = wanted.iter().map(|(id, _)| format!("{id}\n")).collect();
    let (read, written) = std::thread::scope(|scope| {
        let writer = scope.spawn(move || stdin.write_all(input.as_bytes()));
        // This drops its end when it stops early, which ends the writer too.
        let read = answers(stdout, wanted);
        (read, writer.join())
    });
    let status = child
        .wait()
        .map_err(|error| format!("could not run git: {error}"))?;
    let read = read?;
    if !matches!(written, Ok(Ok(()))) || !status.success() {
        return Err(format!("git stopped while lock read files ({status})"));
    }
    Ok(read)
}

/// Each answer is `<id> <kind> <size>\n<content>\n`, or `<id> missing\n`.
fn answers(from: ChildStdout, wanted: &[(&str, &str)]) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut from = BufReader::new(from);
    let mut found = Vec::with_capacity(wanted.len());
    for (id, name) in wanted {
        let failed = |why: &str| {
            format!(
                "git could not read {name} (object {id}): {why}. Run `git fsck` to see what is missing"
            )
        };
        let mut header = String::new();
        from.read_line(&mut header)
            .map_err(|error| failed(&error.to_string()))?;
        let fields: Vec<&str> = header.split_whitespace().collect();
        let (kind, size) = match fields[..] {
            [answered, kind, size] if answered == *id => match size.parse::<u64>() {
                Ok(size) => (kind.to_string(), size),
                Err(_) => return Err(failed("it gave no size")),
            },
            [_, "missing"] => return Err(failed("it is missing")),
            _ => return Err(failed("it gave no answer")),
        };
        let mut content = Vec::new();
        let read = from.by_ref().take(size + 1).read_to_end(&mut content);
        if read.is_err() || content.len() as u64 != size + 1 || content.pop() != Some(b'\n') {
            return Err(failed("the answer is cut off"));
        }
        found.push((kind, content));
    }
    match from.read(&mut [0]) {
        Ok(0) => Ok(found),
        _ => Err("git answered more than lock asked for".into()),
    }
}

/// One locked thing: a region inside a file, or a whole file. A whole file that does
/// not exist has no hash.
#[derive(Clone, Debug)]
pub struct Entry {
    pub path: String,
    pub id: String,
    pub text: String,
    pub hash: Option<String>,
}

/// Whole-file locks listed in `.locks/files.json`.
pub fn parse_file_locks(bytes: Option<&[u8]>) -> Result<Vec<String>, String> {
    let Some(bytes) = bytes else {
        return Ok(Vec::new());
    };
    let parsed: Value = serde_json::from_slice(bytes)
        .map_err(|error| format!("{FILE_LOCKS} is not valid JSON: {error}"))?;
    let files = parsed
        .get("files")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{FILE_LOCKS} must look like {{\"files\": [\"path\", ...]}}"))?;
    files
        .iter()
        .map(|item| {
            item.as_str()
                .map(|path| {
                    let original = path.to_string();
                    let normalized = path.replace('\\', "/");
                    let mut depth = 0;
                    for part in normalized.split('/') {
                        match part {
                            "" | "." => {}
                            ".." if depth == 0 => {
                                return Err(format!(
                                    "{FILE_LOCKS} lists escaping path entry {original}"
                                ));
                            }
                            ".." => depth -= 1,
                            _ => depth += 1,
                        }
                    }
                    Ok(normalize(&normalized))
                })
                .ok_or_else(|| format!("{FILE_LOCKS} lists something that is not a path"))
                .and_then(|path| path)
        })
        .collect()
}

/// The whole-file locks as the working tree lists them.
pub fn disk_locks(root: &Path) -> Result<Vec<String>, String> {
    parse_file_locks(read_disk(&root.join(FILE_LOCKS))?.as_deref())
}

pub(crate) type Locks = BTreeMap<(String, String), Entry>;

/// Every lock in a view, keyed by path and id.
pub fn inventory(root: &Path, view: &View) -> Result<Locks, String> {
    let whole = parse_file_locks(view.read(root, FILE_LOCKS)?.as_deref())?;
    let mut paths = view.marked(root)?;
    paths.extend(whole.iter().cloned());
    paths.sort();
    paths.dedup();
    let contents = view.read_all(root, &paths)?;
    if let View::Commit(_) = view
        && let Some((path, _)) = paths
            .iter()
            .zip(&contents)
            .find(|(path, bytes)| bytes.is_none() && !whole.contains(path))
    {
        return Err(format!("git found a lock in {path} and then not the file"));
    }
    locks_in(paths.iter().zip(contents.iter()), &whole)
}

/// Paths that contain `LOCKED:` but cannot hold markers. Those markers lock nothing.
pub fn unsupported_markers(root: &Path) -> Result<Vec<String>, String> {
    Ok(unsupported_among(root, &View::marked_on_disk(root)?))
}

/// The paths in `marked`, found in the working tree, that cannot hold markers. It only
/// gives a warning, so a list that cannot be read is no error here.
pub fn unsupported_among(root: &Path, marked: &[String]) -> Vec<String> {
    let whole =
        parse_file_locks(fs::read(root.join(FILE_LOCKS)).ok().as_deref()).unwrap_or_default();
    marked
        .iter()
        .filter(|path| !supports_markers(path) && !whole.iter().any(|locked| eq(locked, path)))
        .cloned()
        .collect()
}

/// The locks in some files of a view, given with their content. `whole` lists the
/// whole-file locks of the view.
fn locks_in<'a>(
    files: impl Iterator<Item = (&'a String, &'a Option<Vec<u8>>)>,
    whole: &[String],
) -> Result<Locks, String> {
    let mut map = BTreeMap::new();
    for (path, bytes) in files {
        if whole.iter().any(|locked| eq(locked, path)) {
            map.insert(
                (path.clone(), WHOLE_FILE.to_string()),
                Entry {
                    path: path.clone(),
                    id: WHOLE_FILE.to_string(),
                    text: bytes
                        .as_deref()
                        .map(|b| String::from_utf8_lossy(b).into_owned())
                        .unwrap_or_default(),
                    hash: bytes.as_deref().map(hash),
                },
            );
        }
        // Binary files hold no text markers. Whole-file locks still work above.
        let Some(bytes) = bytes.as_ref().filter(|bytes| !bytes.contains(&0)) else {
            continue;
        };
        let (text, _) = regions::decode(bytes);
        for region in regions::regions(path, &text)? {
            map.insert(
                (path.clone(), region.id.clone()),
                Entry {
                    path: path.clone(),
                    id: region.id,
                    text: region.text,
                    hash: Some(region.hash),
                },
            );
        }
    }
    Ok(map)
}

/// One approved change: the lock moved from `before` to `after`. `None` means the
/// file did not exist, or the lock was removed.
#[derive(Clone, Debug)]
pub struct Approval {
    pub path: String,
    pub id: String,
    pub before: Option<String>,
    pub after: Option<String>,
    /// Which approval this is, whatever its file is called. Two records with the same
    /// key are one approval, so a copy under another name adds nothing.
    pub key: String,
}

impl Approval {
    /// The approval together with the change that it allows. A record whose text was
    /// edited keeps its key, and this tells it from the one a person gave.
    pub fn print(&self) -> String {
        let all = json!([self.key, self.path, self.id, self.before, self.after]);
        hash(all.to_string().as_bytes())
    }
}

/// The record version that `lock approve` writes. Version 1 had no `approval` id, and
/// its file name followed from the change, so the same change could not be approved
/// twice. Records of version 1 stay valid, and their time tells two of them apart.
///
/// Lock 0.3.6 and older ignore the version, look for `path` at the top level, and stop
/// with "<file> has no path" when it is missing. The file name is the only part of that
/// message that a newer lock can choose, so it says to update.
pub const RECORD_VERSION: u64 = 2;

pub fn parse_approval(name: &str, bytes: &[u8]) -> Result<Approval, String> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|_| format!("{name} is not valid JSON, so it approves nothing. Restore the file from git, or delete it and approve the change again"))?;
    let version = match value.get("version") {
        None => 1,
        Some(version) => version
            .as_u64()
            .ok_or_else(|| format!("{name} has a version that is not a number"))?,
    };
    if version > RECORD_VERSION {
        return Err(format!(
            "{name} was written by a newer lock, which this lock cannot read. Run `lock update`, then try again"
        ));
    }
    if version == 0 {
        return Err(format!("{name} has a version that no lock writes"));
    }
    let lock = if version == 1 {
        &value
    } else {
        value.get("lock").unwrap_or(&Value::Null)
    };
    let text = |from: &Value, key: &str| from.get(key).and_then(Value::as_str).map(str::to_string);
    let path = text(lock, "path").ok_or_else(|| format!("{name} has no path"))?;
    let id = text(lock, "id").ok_or_else(|| format!("{name} has no id"))?;
    // A state that is neither text nor empty must not read as "the lock is gone".
    let state = |key: &str| match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(state)) => Ok(Some(state.clone())),
        Some(_) => Err(format!("{name} has no valid `{key}`")),
    };
    let (before, after) = (state("before")?, state("after")?);
    let key = if version == 1 {
        let at = text(&value, "approvedAt");
        hash(json!([path, id, before, after, at]).to_string().as_bytes())
    } else {
        text(&value, "approval")
            .filter(|approval| !approval.is_empty())
            .ok_or_else(|| format!("{name} has no approval id"))?
    };
    Ok(Approval {
        path,
        id,
        before,
        after,
        key,
    })
}

/// The approvals in the history of this repository. One check asks for them several
/// times, so each record is read and parsed once.
struct History<'a> {
    root: &'a Path,
    records: RefCell<HashMap<String, Option<Approval>>>,
}

impl<'a> History<'a> {
    fn new(root: &'a Path) -> History<'a> {
        History {
            root,
            records: RefCell::new(HashMap::new()),
        }
    }

    /// Every approval that any commit in `revs` ever had, also when a later commit
    /// deleted its file. `revs` is what `git rev-list` takes.
    fn seen(&self, revs: &[&str]) -> Result<Vec<Approval>, String> {
        if revs.is_empty() {
            return Ok(Vec::new());
        }
        let mut args = vec!["rev-list", "--objects", "--full-history"];
        args.extend(revs);
        args.extend(["--", APPROVALS]);
        let listed = git(self.root, &args)?;
        // git cuts a name off at a line break, so only the folder counts here. What is
        // not a record, such as a folder, is skipped when its content is there.
        let folder = format!("{APPROVALS}/");
        let listed = String::from_utf8_lossy(&listed);
        let ids: HashSet<&str> = listed
            .lines()
            .filter_map(|line| line.split_once(' '))
            .filter(|(_, path)| path.starts_with(&folder))
            .map(|(id, _)| id)
            .collect();
        let mut records = self.records.borrow_mut();
        let new: Vec<(&str, &str)> = ids
            .iter()
            .filter(|id| !records.contains_key(**id))
            .map(|id| (*id, "an approval in the history"))
            .collect();
        for ((id, _), (kind, bytes)) in new.iter().zip(objects(self.root, &new)?) {
            let record = (kind == "blob")
                .then(|| parse_approval(id, &bytes).ok())
                .flatten();
            records.insert(id.to_string(), record);
        }
        Ok(ids
            .iter()
            .filter_map(|id| records.get(*id).cloned().flatten())
            .collect())
    }

    /// Like `seen`, for a decision that depends on the whole history.
    fn all(&self, revs: &[&str]) -> Result<Vec<Approval>, String> {
        complete(self.root, revs)?;
        self.seen(revs)
    }

    fn keys(&self, revs: &[&str]) -> Result<HashSet<String>, String> {
        let records = self.all(revs)?;
        Ok(records.into_iter().map(|record| record.key).collect())
    }
}

/// How to get the commits that a shallow clone left out.
const FETCH_ALL: &str = "Run `git fetch --unshallow`, then try again. In GitHub Actions, set `fetch-depth: 0` for actions/checkout";

/// The commits at which a shallow clone stops.
fn cut_off(root: &Path) -> Result<HashSet<String>, String> {
    let file = common_dir(&git_dir(root)).join("shallow");
    let text = read_disk(&file)?.unwrap_or_default();
    Ok(String::from_utf8_lossy(&text)
        .lines()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect())
}

/// Refuses when a part of the history of `revs` is not in this clone. An approval that
/// was used there would look new.
fn complete(root: &Path, revs: &[&str]) -> Result<(), String> {
    let cut = cut_off(root)?;
    if cut.is_empty() {
        return Ok(());
    }
    let mut args = vec!["rev-list"];
    args.extend(revs);
    args.push("--");
    if git_text(root, &args)?.lines().any(|id| cut.contains(id)) {
        return Err(format!(
            "this clone does not have the whole history, so lock cannot tell whether an approval was used before. {FETCH_ALL}"
        ));
    }
    Ok(())
}

/// The approvals of a view that may still count, and the commit they are judged
/// against.
///
/// An approval is used up once a commit holds it. So a record counts only when no
/// commit in the history of the base ever had it. The files that the base has now are
/// not enough: a revert deletes a used record, and a revert of that revert brings it
/// back. Reading the history costs a git process, so it happens only when a record
/// would let a change through.
pub struct Records<'a> {
    found: Vec<Approval>,
    /// `None` on a branch without commits. Then every other branch counts.
    base: Option<String>,
    history: History<'a>,
    spent: OnceCell<HashSet<String>>,
}

impl Records<'_> {
    fn spent(&self) -> Result<&HashSet<String>, String> {
        if let Some(spent) = self.spent.get() {
            return Ok(spent);
        }
        let spent = match &self.base {
            Some(base) => self.history.keys(&[base])?,
            None => self.history.keys(&["--branches", "--remotes", "--tags"])?,
        };
        Ok(self.spent.get_or_init(|| spent))
    }

    /// Whether approvals that are not used up lead from one state of a lock to another.
    pub fn allow(
        &self,
        path: &str,
        id: &str,
        from: Option<&str>,
        to: Option<&str>,
    ) -> Result<bool, String> {
        self.allow_without(&HashSet::new(), path, id, from, to)
    }

    fn allow_without(
        &self,
        also_spent: &HashSet<String>,
        path: &str,
        id: &str,
        from: Option<&str>,
        to: Option<&str>,
    ) -> Result<bool, String> {
        if from == to {
            return Ok(true);
        }
        if !leads(self.found.iter(), path, id, from, to) {
            return Ok(false);
        }
        let spent = self.spent()?;
        let left = self
            .found
            .iter()
            .filter(|record| !spent.contains(&record.key) && !also_spent.contains(&record.key));
        Ok(leads(left, path, id, from, to))
    }
}

/// Every approval that any commit in the history of `revs` ever had, as far as this
/// clone goes back.
pub fn committed_approvals(root: &Path, revs: &[&str]) -> Result<Vec<Approval>, String> {
    History::new(root).seen(revs)
}

fn is_record(path: &str) -> bool {
    path.starts_with(&format!("{APPROVALS}/")) && path.ends_with(".json")
}

/// The files with approvals that differ between a commit and `to`, a commit or the
/// index, or `None` for a file that lock cannot read as an approval. `from` is `None`
/// before the first commit, and then every file is new.
pub fn added_approvals(
    root: &Path,
    from: Option<&str>,
    to: &View,
) -> Result<Vec<(String, Option<Approval>)>, String> {
    let paths = match from {
        None => to.files(root, APPROVALS)?,
        Some(from) => {
            let mut args = vec![
                "diff",
                "--name-only",
                "-z",
                "--no-renames",
                "--diff-filter=d",
            ];
            match to {
                View::Index => args.extend(["--cached", from]),
                View::Commit(rev) => args.extend([from, rev]),
                View::Worktree => args.push(from),
            }
            args.extend(["--", APPROVALS]);
            nul_paths(&git(root, &args)?)?
        }
    };
    let contents = to.read_all(root, &paths)?;
    Ok(paths
        .into_iter()
        .zip(contents)
        .map(|(path, bytes)| {
            let record = bytes.and_then(|bytes| parse_approval(&path, &bytes).ok());
            (path, record)
        })
        .collect())
}

fn approval_names(root: &Path, commit: &str) -> Result<HashSet<String>, String> {
    let names = View::Commit(commit.to_string()).files(root, APPROVALS)?;
    Ok(names.into_iter().collect())
}

/// `lenient` skips a record that cannot be read, which then approves nothing.
fn approvals_since<'a>(
    root: &'a Path,
    view: &View,
    base: Option<&str>,
    lenient: bool,
) -> Result<Records<'a>, String> {
    // A record that the base already has was used by an earlier commit, so it cannot
    // approve anything again. An error here must not let old records count.
    let base_paths = match base {
        Some(base) => approval_names(root, base)?,
        None => HashSet::new(),
    };
    let paths: Vec<String> = view
        .files(root, APPROVALS)?
        .into_iter()
        .filter(|path| path.ends_with(".json") && !base_paths.contains(path))
        .collect();
    let mut found = Vec::new();
    for (path, bytes) in paths.iter().zip(view.read_all(root, &paths)?) {
        let Some(bytes) = bytes else { continue };
        match parse_approval(path, &bytes) {
            Ok(record) => found.push(record),
            Err(_) if lenient => {}
            Err(error) => return Err(error),
        }
    }
    Ok(Records {
        found,
        base: base.map(str::to_string),
        history: History::new(root),
        spent: OnceCell::new(),
    })
}

/// Where a check against `reference` starts: the commit where HEAD split off from it.
pub fn split_from(root: &Path, reference: &str) -> Result<String, String> {
    let output = run_git(root, &["merge-base", reference, "HEAD"])?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).trim().to_string());
    }
    let shallow = !cut_off(root)?.is_empty();
    let error = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(match (error.is_empty(), shallow) {
        (true, true) => format!(
            "the commit where HEAD and {reference} split is not in this clone, which does not have the whole history. {FETCH_ALL}"
        ),
        (true, false) => format!(
            "HEAD and {reference} have no commit in common, so lock has nothing to compare with"
        ),
        (false, true) => {
            format!("{error}. This clone does not have the whole history. {FETCH_ALL}")
        }
        (false, false) => error,
    })
}

/// Uncommitted approvals, optionally limited to records for one path. Record files are
/// read before consulting git so edits with no matching records do not start git.
/// `lenient` skips a record that cannot be read, which then approves nothing.
pub fn disk_approvals<'a>(
    root: &'a Path,
    filter: Option<&str>,
    lenient: bool,
) -> Result<Records<'a>, String> {
    let mut found = Vec::new();
    for item in fs::read_dir(root.join(APPROVALS))
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = item.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".json") {
            continue;
        }
        let record = match fs::read(item.path())
            .map_err(|error| format!("{name}: {error}"))
            .and_then(|bytes| parse_approval(&name, &bytes))
        {
            Ok(record) => record,
            Err(_) if lenient => continue,
            Err(error) => return Err(error),
        };
        if filter.is_none_or(|path| eq(&record.path, path)) {
            found.push((format!("{APPROVALS}/{name}"), record));
        }
    }
    let base = if found.is_empty() {
        None
    } else {
        commit_of(root, "HEAD")?
    };
    let tracked = match &base {
        Some(head) => approval_names(root, head)?,
        None => HashSet::new(),
    };
    Ok(Records {
        found: found
            .into_iter()
            .filter(|(name, _)| !tracked.contains(name))
            .map(|(_, record)| record)
            .collect(),
        base,
        history: History::new(root),
        spent: OnceCell::new(),
    })
}

/// Whether records lead from one state of a lock to another. Several approved
/// steps in a row count, so a region approved twice since the last commit passes.
pub(crate) fn leads<'a>(
    records: impl Iterator<Item = &'a Approval>,
    path: &str,
    id: &str,
    from: Option<&str>,
    to: Option<&str>,
) -> bool {
    let records: Vec<&Approval> = records.filter(|r| r.path == path && r.id == id).collect();
    let mut seen: HashSet<Option<&str>> = HashSet::new();
    let mut queue = VecDeque::from([from]);
    while let Some(state) = queue.pop_front() {
        if !seen.insert(state) {
            continue;
        }
        for record in records.iter().filter(|r| r.before.as_deref() == state) {
            if record.after.as_deref() == to {
                return true;
            }
            if record.after.is_some() {
                queue.push_back(record.after.as_deref());
            }
        }
    }
    false
}

/// The state of a lock whose markers or list are broken: it differs from every text, and
/// from a lock that is not there.
const UNREADABLE: &str = "unreadable";

/// The state of one lock in one version of the repository. `list` is `.locks/files.json`.
fn state_in(path: &str, id: &str, bytes: Option<&[u8]>, list: Option<&[u8]>) -> Option<String> {
    if id == WHOLE_FILE {
        return match parse_file_locks(list) {
            Err(_) => Some(UNREADABLE.into()),
            Ok(listed) if listed.iter().any(|locked| eq(locked, path)) => bytes.map(hash),
            Ok(_) => None,
        };
    }
    match regions::regions(path, &regions::decode(bytes?).0) {
        Err(_) => Some(UNREADABLE.into()),
        Ok(found) => found
            .into_iter()
            .find(|region| region.id == id)
            .map(|region| region.hash),
    }
}

/// The commits of a branch that touched locked files, and those files in each of them.
/// Every approved change in one check asks for them, so they are read once.
struct Steps {
    /// Each commit with its parents.
    commits: Vec<(String, Vec<String>)>,
    /// The object of each file in each commit, and the content of each object.
    trees: HashMap<String, HashMap<String, String>>,
    contents: HashMap<String, Vec<u8>>,
}

impl Steps {
    fn read(root: &Path, base: &str, rev: &str, paths: &[String]) -> Result<Steps, String> {
        let range = format!("{base}..{rev}");
        let mut args = vec![
            "--literal-pathspecs",
            "-c",
            "log.showSignature=false",
            "-c",
            "log.follow=false",
            "log",
            "--full-history",
            "--format=%H %P",
            &range,
            "--",
        ];
        let names: Vec<&str> = paths.iter().map(String::as_str).collect();
        if fits(&names) {
            args.extend(&names);
        }
        let commits: Vec<(String, Vec<String>)> = git_text(root, &args)?
            .lines()
            .filter_map(|line| {
                let mut ids = line.split_whitespace().map(str::to_string);
                Some((ids.next()?, ids.collect()))
            })
            .collect();
        let mut trees: HashMap<String, HashMap<String, String>> = HashMap::new();
        for commit in commits
            .iter()
            .flat_map(|(commit, parents)| parents.iter().chain([commit]))
        {
            if !trees.contains_key(commit) {
                let ids = View::Commit(commit.clone()).blobs(root, paths)?;
                let files = paths.iter().cloned().zip(ids);
                let files = files.filter_map(|(path, id)| Some((path, id?))).collect();
                trees.insert(commit.clone(), files);
            }
        }
        let wanted: BTreeMap<&str, &str> = trees
            .values()
            .flatten()
            .map(|(path, id)| (id.as_str(), path.as_str()))
            .collect();
        let wanted: Vec<(&str, &str)> = wanted.into_iter().collect();
        let contents = wanted
            .iter()
            .map(|(id, _)| id.to_string())
            .zip(objects(root, &wanted)?.into_iter().map(|(_, bytes)| bytes))
            .collect();
        Ok(Steps {
            commits,
            trees,
            contents,
        })
    }

    fn object(&self, commit: &str, path: &str) -> Option<&String> {
        self.trees.get(commit)?.get(path)
    }

    fn state(&self, commit: &str, path: &str, id: &str) -> Option<String> {
        let content = |path: &str| {
            self.contents
                .get(self.object(commit, path)?)
                .map(Vec::as_slice)
        };
        state_in(path, id, content(path), content(FILE_LOCKS))
    }

    /// Whether this commit changed the lock's file, or for a whole-file lock the list.
    /// A merge changed it only when it took neither side's version.
    fn touched(&self, commit: &str, parents: &[String], path: &str, id: &str) -> bool {
        let differs =
            |parent: &String, path: &str| self.object(parent, path) != self.object(commit, path);
        parents.iter().all(|parent| {
            differs(parent, path) || (id == WHOLE_FILE && differs(parent, FILE_LOCKS))
        })
    }
}

fn returned_without_approval(
    records: &Records,
    steps: &Steps,
    given: &[Approval],
    base: &str,
    (path, id): (&str, &str),
    (from, to): (Option<&str>, Option<&str>),
) -> Result<bool, String> {
    for (commit, parents) in &steps.commits {
        if !steps.touched(commit, parents, path, id) {
            continue;
        }
        // Where the lock is gone at the end, a broken version of it in between is not a
        // lock that came back.
        let state = steps
            .state(commit, path, id)
            .filter(|state| to.is_some() || state != UNREADABLE);
        if state.as_deref() == to
            || !parents
                .iter()
                .any(|parent| steps.state(parent, path, id).as_deref() == to)
        {
            continue;
        }
        let spent = records.spent()?;
        let new = given.iter().filter(|record| !spent.contains(&record.key));
        if to.is_none() || leads(new, path, id, to, state.as_deref()) {
            // What the base had is spent anyway, so the commits after it are enough.
            let used = records.history.keys(&[commit, &format!("^{base}")])?;
            if !records.allow_without(&used, path, id, state.as_deref(), to)?
                && !records.allow_without(&used, path, id, from, to)?
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

#[derive(Debug)]
pub struct Violation {
    pub before: Entry,
    pub after: Option<Entry>,
    /// What the file still holds when only the lock is gone; see `card::Change`.
    pub stays: Option<String>,
}

/// Locks that existed at the baseline and changed or disappeared without approval.
/// A new lock needs no approval, because adding one only adds protection.
pub fn violations(root: &Path, target: &View, base: &str) -> Result<Vec<Violation>, String> {
    violations_against(root, target, base, None)
}

/// Like `violations` for the working tree and HEAD, and a broken marker in a file that
/// has no lock in `base` does not stop it. It is for putting locked text back, which an
/// agent must not be able to prevent with a broken file. A change whose approval cannot
/// be judged is not approved.
pub fn violations_to_repair(root: &Path, base: &str) -> Result<Vec<Violation>, String> {
    compare(root, &View::Worktree, base, None, true)
}

/// Like `violations`, for a branch that will be merged into `reference`. `base` is where
/// the two split. An approval that `reference` already used does not count, unless
/// `reference` still has the approved text: after a squash merge, the old branch would
/// otherwise bring back a change that was undone since.
///
/// A branch can also leave a text again that it had approved. When a person approved
/// leaving it, the first approval is used up although the base never had it, and coming
/// back needs an approval that is newer than the commit that left. A commit that left
/// without an approval uses nothing up, so putting the approved text back repairs it.
/// Adding a removed lock again is the exception: it needs no approval, and it always
/// uses up the approval that removed the lock.
pub fn violations_against(
    root: &Path,
    target: &View,
    base: &str,
    reference: Option<&str>,
) -> Result<Vec<Violation>, String> {
    compare(root, target, base, reference, false)
}

/// The files that git leaves out of a comparison with the working tree, because its index
/// says to skip them, although they are there.
fn skipped_by_git(root: &Path) -> Result<Vec<String>, String> {
    let listed = git(root, &["ls-files", "-v", "-z"])?;
    let flagged: Vec<u8> = listed
        .split(|byte| *byte == 0)
        .filter(|entry| {
            entry
                .first()
                .is_some_and(|tag| tag.is_ascii_lowercase() || *tag == b'S')
        })
        .filter_map(|entry| entry.get(2..))
        .flat_map(|name| name.iter().copied().chain([0]))
        .collect();
    let mut names = nul_names(&flagged).0;
    names.retain(|name| root.join(name).exists());
    Ok(names)
}

fn compare(
    root: &Path,
    target: &View,
    base: &str,
    reference: Option<&str>,
    repair: bool,
) -> Result<Vec<Violation>, String> {
    if commit_of(root, base)?.is_none() {
        // Without a commit there is no locked text to compare with, only new files.
        if !repair {
            approvals_since(root, target, None, false)?;
        }
        return Ok(Vec::new());
    }
    // Only a file that differs from the base can hold a changed lock, so the check
    // reads those files and stays fast in a large repository.
    let mut args = vec![
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.trustctime=true",
        "-c",
        "core.checkStat=default",
        "diff",
        "--name-only",
        "--no-renames",
        "-z",
    ];
    if let View::Index = target {
        args.push("--cached");
    }
    args.push(base);
    if let View::Commit(rev) = target {
        args.push(rev);
    }
    let (mut changed, odd) = nul_names(&git(root, &args)?);
    let base_view = View::Commit(base.to_string());
    if !odd.is_empty() {
        // Refuses when one of these names belongs to a file with a lock.
        base_view.marked(root)?;
    }
    if let View::Worktree = target {
        changed.extend(skipped_by_git(root)?);
        if repair {
            // A filter can make a changed file look the same to git.
            let marked = base_view.marked(root)?;
            changed.extend(
                marked
                    .into_iter()
                    .filter(|path| supports_markers(path) && root.join(path).exists()),
            );
        }
    }
    changed.sort();
    changed.dedup();
    let mut records = match target {
        // git lists a new file in the working tree only when asked.
        View::Worktree if !repair => Some(approvals_since(root, target, Some(base), false)?),
        _ => None,
    };
    if changed.is_empty() {
        return Ok(Vec::new());
    }
    // The list of whole-file locks is read together with the files.
    let with_list = |paths: &[String]| [paths, &[FILE_LOCKS.to_string()]].concat();
    let mut base_files = base_view.read_all(root, &with_list(&changed))?;
    let base_whole = parse_file_locks(base_files.pop().flatten().as_deref())?;
    if changed.iter().any(|path| path == FILE_LOCKS) {
        // A whole-file lock can disappear from the list while its file stays the same.
        let more: Vec<String> = base_whole
            .iter()
            .filter(|path| !changed.contains(path))
            .cloned()
            .collect();
        base_files.extend(base_view.read_all(root, &more)?);
        changed.extend(more);
    }
    let baseline = locks_in(changed.iter().zip(&base_files), &base_whole)?;
    let targets: Vec<String> = changed
        .iter()
        .filter(|path| !repair || baseline.keys().any(|(locked, _)| locked == *path))
        .cloned()
        .collect();
    let mut target_files = target.read_all(root, &with_list(&targets))?;
    let list = target_files.pop().flatten();
    let target_whole = match parse_file_locks(list.as_deref()) {
        // Without a list that can be read, no file counts as still locked.
        Err(_) if repair => Vec::new(),
        parsed => parsed?,
    };
    if !repair {
        // An approval has to have a form that lock knows, whether it is needed or not.
        for (path, bytes) in targets.iter().zip(&target_files) {
            if let Some(bytes) = bytes.as_ref().filter(|_| is_record(path)) {
                parse_approval(path, bytes)?;
            }
        }
    }
    let current = locks_in(targets.iter().zip(&target_files), &target_whole)?;
    let text_of = |paths: &[String], files: &[Option<Vec<u8>>], path: &str| {
        let at = paths.iter().position(|found| found == path)?;
        Some(regions::decode(files.get(at)?.as_deref()?).0)
    };
    let mut moved: Vec<String> = baseline
        .iter()
        .filter(|(key, before)| {
            current
                .get(*key)
                .is_none_or(|after| after.hash != before.hash)
        })
        .map(|((path, _), _)| path.clone())
        .collect();
    moved.dedup();
    let moved = with_list(&moved);
    let mut problems = Vec::new();
    let mut merged = None;
    let mut branch = None;
    for (key, before) in baseline {
        let after = current.get(&key).cloned();
        let after_hash = after.as_ref().and_then(|entry| entry.hash.clone());
        if after.is_some() && after_hash == before.hash {
            continue;
        }
        let records = match &records {
            Some(records) => records,
            None => records.insert(approvals_since(root, target, Some(base), repair)?),
        };
        let (path, id) = (before.path.as_str(), before.id.as_str());
        let (from, to) = (before.hash.as_deref(), after_hash.as_deref());
        let mut approved = match records.allow(path, id, from, to) {
            Err(_) if repair => false,
            judged => judged?,
        };
        if approved && let Some(reference) = reference {
            let (files, used) = match &merged {
                Some(merged) => merged,
                None => merged.insert((
                    View::Commit(reference.to_string()).read_all(root, &moved)?,
                    records.history.keys(&[reference])?,
                )),
            };
            let at = |path: &str| {
                let at = moved.iter().position(|found| found == path)?;
                files.get(at)?.as_deref()
            };
            if state_in(path, id, at(path), at(FILE_LOCKS)).as_deref() != to {
                approved = records.allow_without(used, path, id, from, to)?;
            }
        }
        if approved && let View::Commit(rev) = target {
            let (steps, given) = match &branch {
                Some(branch) => branch,
                None => branch.insert((
                    Steps::read(root, base, rev, &moved)?,
                    records.history.all(&[rev, &format!("^{base}")])?,
                )),
            };
            approved =
                !returned_without_approval(records, steps, given, base, (path, id), (from, to))?;
        }
        if !approved {
            let stays = match &after {
                Some(_) => None,
                None => text_of(&targets, &target_files, path).and_then(|now| {
                    if id == WHOLE_FILE {
                        return Some(now);
                    }
                    let old = text_of(&changed, &base_files, path)?;
                    regions::text_left(&before.text, &old, &now)
                }),
            };
            problems.push(Violation {
                before,
                after,
                stays,
            });
        }
    }
    Ok(problems)
}

/// The repository root above `start`, found without running git so the agent hook
/// stays fast.
pub fn find_root(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .find(|dir| dir.join(".git").exists())
        .map(Path::to_path_buf)
}

/// Every enclosing repository root, nearest first. Nested repositories and
/// submodules each get a chance to enforce a target that lies within them.
pub fn enclosing_roots(start: &Path) -> Vec<PathBuf> {
    let start = fs::canonicalize(start).unwrap_or_else(|_| start.to_path_buf());
    start
        .ancestors()
        .filter(|dir| dir.join(".git").exists())
        .map(Path::to_path_buf)
        .collect()
}

/// The git directory for a root, following the `gitdir:` file that worktrees use.
pub fn git_dir(root: &Path) -> PathBuf {
    let dot_git = root.join(".git");
    if dot_git.is_file()
        && let Ok(text) = fs::read_to_string(&dot_git)
        && let Some(dir) = text.trim().strip_prefix("gitdir:")
    {
        let dir = PathBuf::from(dir.trim());
        return if dir.is_absolute() {
            dir
        } else {
            root.join(dir)
        };
    }
    dot_git
}
