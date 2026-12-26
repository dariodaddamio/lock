//! Locks and approvals as git sees them: in a commit, in the index, or in the
//! working tree.

use crate::head;
use crate::history::Branch;
use crate::hook::common_dir;
use crate::paths::{eq, normalize, plain};
use crate::regions::{self, hash, supports_markers};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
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

/// Text without the line break at its end. Spaces stay, because a path can end with one.
pub fn one_line(text: &str) -> &str {
    let text = text.strip_suffix('\n').unwrap_or(text);
    text.strip_suffix('\r').unwrap_or(text)
}

pub fn git_text(root: &Path, args: &[&str]) -> Result<String, String> {
    git(root, args).map(|bytes| one_line(&String::from_utf8_lossy(&bytes)).to_string())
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

pub(crate) fn odd_name(name: &str) -> String {
    format!("the file name {name} is not valid UTF-8, so lock cannot check it. Rename the file")
}

fn nul_paths(bytes: &[u8]) -> Result<Vec<String>, String> {
    let (names, odd) = nul_names(bytes);
    match odd.first() {
        Some(name) => Err(odd_name(name)),
        None => Ok(names),
    }
}

/// The index entries of these files, each as `<mode> <object> <stage>` and its path. `index`
/// is another index file than the one that git uses.
pub fn index_entries(
    root: &Path,
    index: Option<&Path>,
    paths: &[String],
) -> Result<Vec<(String, String)>, String> {
    let mut command = git_command(root);
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", plain(index));
    }
    let output = command
        .args(["--literal-pathspecs", "ls-files", "-s", "-z", "--"])
        .args(paths)
        .output()
        .map_err(|error| format!("could not run git: {error}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    let listed = String::from_utf8_lossy(&output.stdout);
    Ok(listed
        .split('\0')
        .filter_map(|entry| entry.split_once('\t'))
        .map(|(entry, path)| (entry.to_string(), path.to_string()))
        .collect())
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

    pub(crate) fn files(&self, root: &Path, dir: &str) -> Result<Vec<String>, String> {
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
    pub(crate) fn blobs(
        &self,
        root: &Path,
        paths: &[String],
    ) -> Result<Vec<Option<String>>, String> {
        // No commit holds a path like these, and git refuses to look for some of them.
        let possible = |path: &String| {
            !path.starts_with('/')
                && !path
                    .split('/')
                    .any(|part| matches!(part, "" | "." | ".." | ".git"))
        };
        let wanted: Vec<&str> = paths
            .iter()
            .filter(|path| possible(path))
            .map(String::as_str)
            .collect();
        if wanted.is_empty() {
            return Ok(vec![None; paths.len()]);
        }
        if let View::Commit(rev) = self {
            let found = committed(root, rev, &wanted)?;
            return Ok(paths.iter().map(|path| found.get(path).cloned()).collect());
        }
        let mut args = vec!["--literal-pathspecs", "ls-files", "-s", "-z", "--"];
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
            // While a file has a conflict, the index has no single version of it.
            if third != "0" {
                continue;
            }
            let id = second;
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

/// The object that holds each of these files in a commit. lock reads the commit and every
/// folder on the way to a file itself, through `objects`, which checks each hash. git lists a
/// folder without a look at its hash, and any command can write another folder in its place,
/// one that leads to another file.
fn committed(root: &Path, rev: &str, paths: &[&str]) -> Result<HashMap<String, String>, String> {
    let is_id = |id: &str| matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit());
    let commit = match is_id(rev) {
        true => rev.to_string(),
        false => git_text(
            root,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{rev}^{{commit}}"),
            ],
        )?,
    };
    let odd = || format!("git gave the commit {rev} in a form that lock does not know");
    let first_line = |content: &[u8], start: &str| {
        let line = content.strip_prefix(start.as_bytes())?;
        let id = std::str::from_utf8(line.split(|byte| *byte == b'\n').next()?).ok()?;
        is_id(id).then(|| id.to_string())
    };
    let (mut kind, mut content) = objects(root, &[(&commit, rev)])?.pop().ok_or_else(odd)?;
    // HEAD can name a tag, which names the commit, or one more tag.
    for _ in 0..5 {
        if kind != "tag" {
            break;
        }
        let named = first_line(&content, "object ").ok_or_else(odd)?;
        (kind, content) = objects(root, &[(&named, rev)])?.pop().ok_or_else(odd)?;
    }
    let top = first_line(&content, "tree ").filter(|_| kind == "commit");
    let top = top.ok_or_else(odd)?;
    let top = top.as_str();
    let mut found = HashMap::new();
    // Each folder with the files that are looked for in it, as the path from there on.
    let mut open: BTreeMap<String, Vec<(&str, &str)>> = BTreeMap::new();
    open.insert(
        top.to_string(),
        paths.iter().map(|path| (*path, *path)).collect(),
    );
    while !open.is_empty() {
        let folders: Vec<(&str, &str)> = open.keys().map(|id| (id.as_str(), rev)).collect();
        let contents = objects(root, &folders)?;
        let mut next: BTreeMap<String, Vec<(&str, &str)>> = BTreeMap::new();
        for ((_, wanted), (kind, content)) in open.iter().zip(contents) {
            let inside = (kind == "tree")
                .then(|| folder_entries(&content, top.len() / 2))
                .flatten()
                .ok_or_else(odd)?;
            for (rest, path) in wanted {
                let (name, below) = match rest.split_once('/') {
                    Some((name, below)) => (name, Some(below)),
                    None => (*rest, None),
                };
                match (inside.get(name.as_bytes()), below) {
                    (Some((true, id)), Some(below)) => {
                        next.entry(id.clone()).or_default().push((below, *path));
                    }
                    (Some((false, id)), None) => {
                        found.insert(path.to_string(), id.clone());
                    }
                    _ => {}
                }
            }
        }
        open = next;
    }
    Ok(found)
}

/// What a folder object lists: for each name whether it is a folder, and its object. A
/// submodule is a commit of another repository, not a file, so it is left out. `None` for a
/// folder that names something twice: then git's commands do not agree about what is in it.
fn folder_entries(content: &[u8], id_bytes: usize) -> Option<HashMap<&[u8], (bool, String)>> {
    let mut found = HashMap::new();
    let mut names = HashSet::new();
    let mut rest = content;
    while !rest.is_empty() {
        let space = rest.iter().position(|byte| *byte == b' ')?;
        let end = space + 1 + rest[space + 1..].iter().position(|byte| *byte == 0)?;
        let id = rest.get(end + 1..end + 1 + id_bytes)?;
        let id: String = id.iter().map(|byte| format!("{byte:02x}")).collect();
        let mode = u32::from_str_radix(std::str::from_utf8(&rest[..space]).ok()?, 8).ok()?;
        let name = &rest[space + 1..end];
        if !names.insert(name) {
            return None;
        }
        if mode & 0o170_000 != 0o160_000 {
            found.insert(name, (mode & 0o170_000 == 0o040_000, id));
        }
        rest = &rest[end + 1 + id_bytes..];
    }
    Some(found)
}

/// Whether these names fit on a command line. Windows allows 32,767 characters for all
/// of it. Without them git lists every file, which is right too, only slower.
fn fits(names: &[&str]) -> bool {
    names.iter().map(|name| name.len() + 3).sum::<usize>() < 16_000
}

fn talk<T>(
    root: &Path,
    args: &[&str],
    input: String,
    read: impl FnOnce(ChildStdout) -> Result<T, String>,
) -> Result<T, String> {
    let mut child = git_command(root)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("could not run git: {error}"))?;
    let (Some(mut stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        return Err("could not talk to git".into());
    };
    let (read, written) = std::thread::scope(|scope| {
        let writer = scope.spawn(move || stdin.write_all(input.as_bytes()));
        // This drops its end when it stops early, which ends the writer too.
        let read = read(stdout);
        (read, writer.join())
    });
    let status = child
        .wait()
        .map_err(|error| format!("could not run git: {error}"))?;
    let read = read?;
    if !matches!(written, Ok(Ok(()))) || !status.success() {
        return Err(format!(
            "git {} stopped before it was done ({status}). Run `git fsck` to see what is missing",
            args.join(" ")
        ));
    }
    Ok(read)
}

/// What a git command answers to a list of lines.
pub(crate) fn feed(root: &Path, args: &[&str], input: String) -> Result<Vec<u8>, String> {
    talk(root, args, input, |mut from| {
        let mut found = Vec::new();
        from.read_to_end(&mut found)
            .map_err(|error| format!("could not read from git: {error}"))?;
        Ok(found)
    })
}

/// Passes on the kind and the content of git objects, each given as its id and a name for
/// messages. Ids hold no line break, so a line per id is safe.
pub(crate) fn each_object(
    root: &Path,
    wanted: &[(&str, &str)],
    take: impl FnMut(&str, String, Vec<u8>),
) -> Result<(), String> {
    if wanted.is_empty() {
        return Ok(());
    }
    let input = wanted.iter().map(|(id, _)| format!("{id}\n")).collect();
    talk(root, &["cat-file", "--batch"], input, |from| {
        answers(from, wanted, take)
    })
}

pub(crate) fn objects(
    root: &Path,
    wanted: &[(&str, &str)],
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut found = Vec::with_capacity(wanted.len());
    each_object(root, wanted, |_, kind, bytes| found.push((kind, bytes)))?;
    Ok(found)
}

/// Whether an object has the content that its name stands for. git does not look at this when
/// it reads one, and any command can write another file in its place. Content that was built
/// to share its name with another one does not count either: then the name does not say
/// which of the two it is.
fn is_named(name: &str, kind: &str, content: &[u8]) -> bool {
    let head = format!("{kind} {}\0", content.len());
    let hex = |hash: &[u8]| -> String { hash.iter().map(|byte| format!("{byte:02x}")).collect() };
    if name.len() == 64 {
        let hash = Sha256::new().chain_update(head).chain_update(content);
        return hex(&hash.finalize()) == name;
    }
    let mut hasher = sha1_checked::Sha1::new();
    hasher.update(head);
    hasher.update(content);
    let hash = hasher.try_finalize();
    !hash.has_collision() && hex(hash.hash()) == name
}

/// Each answer is `<id> <kind> <size>\n<content>\n`, or `<id> missing\n`.
fn answers(
    from: ChildStdout,
    wanted: &[(&str, &str)],
    mut take: impl FnMut(&str, String, Vec<u8>),
) -> Result<(), String> {
    let mut from = BufReader::new(from);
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
        if !is_named(id, &kind, &content) {
            return Err(failed(
                "its content is not the one that its name stands for",
            ));
        }
        take(id, kind, content);
    }
    match from.read(&mut [0]) {
        Ok(0) => Ok(()),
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

/// Whole-file locks listed in `.locks/files.json`. A person on Windows may write a path with
/// backslashes, and on other systems a name may hold one, so there both readings are locked.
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
    let inside = |path: &str| {
        let mut depth = 0;
        for part in path.split('/') {
            match part {
                "" | "." => {}
                ".." if depth == 0 => {
                    return Err(format!("{FILE_LOCKS} lists escaping path entry {path}"));
                }
                ".." => depth -= 1,
                _ => depth += 1,
            }
        }
        Ok(normalize(path))
    };
    let mut found = Vec::new();
    for item in files {
        let path = item
            .as_str()
            .ok_or_else(|| format!("{FILE_LOCKS} lists something that is not a path"))?;
        found.push(inside(&path.replace('\\', "/"))?);
        if !cfg!(windows) && path.contains('\\') {
            found.push(inside(path)?);
        }
    }
    Ok(found)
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
pub(crate) const FETCH_ALL: &str = "Run `git fetch --unshallow`, then try again. In GitHub Actions, set `fetch-depth: 0` for actions/checkout";

/// The commits at which a shallow clone stops.
pub(crate) fn cut_off(root: &Path) -> Result<HashSet<String>, String> {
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

/// The keys of the approvals that any commit in the history of `base` had.
pub fn used_approvals(root: &Path, base: &str) -> Result<HashSet<String>, String> {
    History::new(root).keys(&[base])
}

pub(crate) fn is_record(path: &str) -> bool {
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
        let name = match item.file_name().into_string() {
            Ok(name) if name.ends_with(".json") => name,
            Err(name) if !lenient => return Err(odd_name(&name.to_string_lossy())),
            _ => continue,
        };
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

/// Whether records lead from one state of a lock to another.
pub(crate) fn leads<'a>(
    records: impl Iterator<Item = &'a Approval>,
    path: &str,
    id: &str,
    from: Option<&str>,
    to: Option<&str>,
) -> bool {
    chain(records, path, id, from, to).is_some()
}

/// The records that lead from one state of a lock to another. Several approved steps in a
/// row count, so a region approved twice since the last commit passes.
pub(crate) fn chain<'a>(
    records: impl Iterator<Item = &'a Approval>,
    path: &str,
    id: &str,
    from: Option<&str>,
    to: Option<&str>,
) -> Option<Vec<&'a Approval>> {
    let records: Vec<&Approval> = records.filter(|r| r.path == path && r.id == id).collect();
    let mut seen: HashSet<Option<&str>> = HashSet::new();
    let mut queue = VecDeque::from([(from, Vec::new())]);
    while let Some((state, steps)) = queue.pop_front() {
        if !seen.insert(state) {
            continue;
        }
        for record in records.iter().filter(|r| r.before.as_deref() == state) {
            let steps = [steps.as_slice(), &[*record]].concat();
            if record.after.as_deref() == to {
                return Some(steps);
            }
            if record.after.is_some() {
                queue.push_back((record.after.as_deref(), steps));
            }
        }
    }
    None
}

/// The state of a lock whose markers or list are broken: it differs from every text, and
/// from a lock that is not there.
const UNREADABLE: &str = "unreadable";

/// The state of one lock in one version of the repository. `list` is `.locks/files.json`.
pub(crate) fn state_in(
    path: &str,
    id: &str,
    bytes: Option<&[u8]>,
    list: Option<&[u8]>,
) -> Option<String> {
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

#[derive(Debug)]
pub struct Violation {
    pub before: Entry,
    pub after: Option<Entry>,
    /// What the file still holds when only the lock is gone; see `card::Change`.
    pub stays: Option<String>,
    /// The commit that made the change, when it was found by checking each commit.
    pub commit: Option<String>,
    /// Whether later commits took the change back.
    pub taken_back: bool,
}

/// Locks that existed in one commit and changed or disappeared in another without approval.
/// A new lock needs no approval, because adding one only adds protection. The commits
/// between the two are not looked at.
pub fn violations_between(root: &Path, base: &str, rev: &str) -> Result<Vec<Violation>, String> {
    compare(root, &View::Commit(rev.to_string()), base, None, false)
}

/// Like `violations_between` for the working tree and HEAD, and a broken marker in a file that
/// has no lock in `base` does not stop it. It is for putting locked text back, which an
/// agent must not be able to prevent with a broken file. A change whose approval cannot
/// be judged is not approved.
pub fn violations_to_repair(root: &Path, base: &str) -> Result<Vec<Violation>, String> {
    compare(root, &View::Worktree, base, None, true)
}

/// Like `violations_between`, for a branch that will be merged into `reference`. `base` is where
/// the two split. An approval that `reference` already used does not count, unless
/// `reference` still has the approved text: after a squash merge, the old branch would
/// otherwise bring back a change that was undone since.
///
/// When the target is a commit, each commit that `base` and `reference` do not have is
/// checked too, see `history`. Its findings stand in for the one about both ends.
pub fn violations_against(
    root: &Path,
    target: &View,
    base: &str,
    reference: Option<&str>,
) -> Result<Vec<Violation>, String> {
    let mut problems = compare(root, target, base, reference, false)?;
    let View::Commit(rev) = target else {
        return Ok(problems);
    };
    let known = match reference {
        Some(reference) => commit_of(root, reference)?,
        None => None,
    };
    let known: Vec<String> = known.into_iter().collect();
    let mut steps =
        Branch::read(root, Some(base), rev, &known)?.unapproved(|| used_approvals(root, base))?;
    let key = |problem: &Violation| (problem.before.path.clone(), problem.before.id.clone());
    for step in &mut steps {
        step.taken_back = !problems.iter().any(|problem| key(problem) == key(step));
    }
    problems.retain(|problem| !steps.iter().any(|step| key(problem) == key(step)));
    problems.extend(steps);
    Ok(problems)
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
                commit: None,
                taken_back: false,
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
        && let Some(dir) = one_line(&text).strip_prefix("gitdir:")
    {
        let dir = PathBuf::from(dir.strip_prefix(' ').unwrap_or(dir));
        return if dir.is_absolute() {
            dir
        } else {
            root.join(dir)
        };
    }
    dot_git
}
