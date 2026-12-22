//! Locks and approvals as git sees them: in a commit, in the index, or in the
//! working tree.

use crate::paths::{eq, normalize};
use crate::regions::{self, hash, supports_markers};
use serde_json::{Value, json};
use std::cell::OnceCell;
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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

pub fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let output = Command::new("git")
        .arg("-c")
        .arg("core.quotepath=off")
        .args(args)
        .current_dir(root)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("could not run git: {error}"))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

pub fn git_text(root: &Path, args: &[&str]) -> Result<String, String> {
    git(root, args).map(|bytes| String::from_utf8_lossy(&bytes).trim().to_string())
}

fn nul_paths(bytes: &[u8]) -> Vec<String> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .map(|path| String::from_utf8_lossy(path).into_owned())
        .collect()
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

/// Where the locks are read from.
#[derive(Clone, Debug)]
pub enum View {
    Worktree,
    Index,
    Commit(String),
}

impl View {
    /// Paths that mention `LOCKED:`, found with `git grep` so large repositories stay fast.
    pub fn marked(&self, root: &Path) -> Result<Vec<String>, String> {
        let mut args = vec!["grep", "-l", "-z", "-F", "-e", "LOCKED:"];
        match self {
            View::Worktree => args.push("--untracked"),
            View::Index => args.push("--cached"),
            View::Commit(rev) => {
                args.push(rev);
                args.push("--");
            }
        }
        let found = match git(root, &args) {
            Ok(bytes) => nul_paths(&bytes),
            Err(error) if error.is_empty() => Vec::new(),
            Err(error) => return Err(error),
        };
        let mut found = match self {
            View::Commit(rev) => found
                .into_iter()
                .map(|line| {
                    line.strip_prefix(&format!("{rev}:"))
                        .unwrap_or(&line)
                        .to_string()
                })
                .collect::<Vec<_>>(),
            _ => found,
        };
        found.sort();
        found.dedup();
        Ok(found)
    }

    /// Paths that mention `LOCKED:` in the worktree, the index, or HEAD. Shell snapshots
    /// use this, because a command can change attributes or ignore rules, and those must
    /// not decide which files are protected. `worktree` is what `View::Worktree.marked`
    /// found, which the caller also needs for `unsupported_among`.
    pub fn marked_anywhere(root: &Path, worktree: &[String]) -> Result<Vec<String>, String> {
        let mut found = worktree.to_vec();
        found.extend(View::Index.marked(root)?);
        if git(root, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok() {
            found.extend(View::Commit("HEAD".into()).marked(root)?);
        }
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
        output.map(|bytes| nul_paths(&bytes))
    }

    pub fn read(&self, root: &Path, path: &str) -> Option<Vec<u8>> {
        self.read_all(root, &[path.to_string()]).pop().flatten()
    }

    /// Reads many files in one go. Outside the working tree, one `git cat-file`
    /// process serves every file, because starting git once per file is slow on large
    /// repositories, and slowest on Windows.
    pub fn read_all(&self, root: &Path, paths: &[String]) -> Vec<Option<Vec<u8>>> {
        let prefix = match self {
            View::Worktree => {
                return paths
                    .iter()
                    .map(|path| fs::read(root.join(path)).ok())
                    .collect();
            }
            View::Index => String::new(),
            View::Commit(rev) => rev.clone(),
        };
        let names: Vec<String> = paths
            .iter()
            .map(|path| format!("{prefix}:{path}"))
            .collect();
        cat_files(root, &names)
    }
}

fn cat_files(root: &Path, names: &[String]) -> Vec<Option<Vec<u8>>> {
    if names.is_empty() {
        return Vec::new();
    }
    let input = names.join("\n") + "\n";
    let output = Command::new("git")
        .args(["cat-file", "--batch"])
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .and_then(|mut child| {
            if let Some(mut stdin) = child.stdin.take() {
                use std::io::Write;
                // A failed write shows up as missing objects below.
                let _ = stdin.write_all(input.as_bytes());
            }
            child.wait_with_output()
        });
    let Ok(output) = output else {
        return vec![None; names.len()];
    };
    // Each answer is `<oid> <type> <size>\n<content>\n`, or `<name> missing\n`.
    let bytes = output.stdout;
    let mut at = 0;
    let mut found = Vec::with_capacity(names.len());
    for _ in names {
        let Some(end) = bytes[at..].iter().position(|b| *b == b'\n') else {
            found.push(None);
            continue;
        };
        let header = String::from_utf8_lossy(&bytes[at..at + end]).into_owned();
        at += end + 1;
        let size = header
            .rsplit(' ')
            .next()
            .and_then(|size| size.parse::<usize>().ok())
            .filter(|_| header.split(' ').nth(1) == Some("blob"));
        match size {
            Some(size) if at + size <= bytes.len() => {
                found.push(Some(bytes[at..at + size].to_vec()));
                at += size + 1;
            }
            _ => {
                // A tree or commit has content too, which is skipped.
                if let Some(size) = header
                    .rsplit(' ')
                    .next()
                    .and_then(|s| s.parse::<usize>().ok())
                    && !header.ends_with(" missing")
                {
                    at = (at + size + 1).min(bytes.len());
                }
                found.push(None);
            }
        }
    }
    found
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

pub(crate) type Locks = BTreeMap<(String, String), Entry>;

/// Every lock in a view, keyed by path and id.
pub fn inventory(root: &Path, view: &View) -> Result<Locks, String> {
    let whole = parse_file_locks(view.read(root, FILE_LOCKS).as_deref())?;
    let mut paths = view.marked(root)?;
    paths.extend(whole.iter().cloned());
    paths.sort();
    paths.dedup();
    locks_in(root, view, &paths, &whole)
}

/// Paths that contain `LOCKED:` but cannot hold markers. Those markers lock nothing.
pub fn unsupported_markers(root: &Path) -> Result<Vec<String>, String> {
    Ok(unsupported_among(root, &View::Worktree.marked(root)?))
}

/// The paths in `marked`, found in the working tree, that cannot hold markers.
pub fn unsupported_among(root: &Path, marked: &[String]) -> Vec<String> {
    let whole =
        parse_file_locks(fs::read(root.join(FILE_LOCKS)).ok().as_deref()).unwrap_or_default();
    marked
        .iter()
        .filter(|path| !supports_markers(path) && !whole.iter().any(|locked| eq(locked, path)))
        .cloned()
        .collect()
}

/// The locks in some files of a view. `whole` lists the whole-file locks of the view.
fn locks_in(root: &Path, view: &View, paths: &[String], whole: &[String]) -> Result<Locks, String> {
    let mut map = BTreeMap::new();
    for (path, bytes) in paths.iter().zip(view.read_all(root, paths)) {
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
        let Some(bytes) = bytes.filter(|bytes| !bytes.contains(&0)) else {
            continue;
        };
        let (text, _) = regions::decode(&bytes);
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
        serde_json::from_slice(bytes).map_err(|_| format!("{name} is not valid JSON"))?;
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
    let lock = if version == 1 {
        &value
    } else {
        value.get("lock").unwrap_or(&Value::Null)
    };
    let text = |from: &Value, key: &str| from.get(key).and_then(Value::as_str).map(str::to_string);
    let path = text(lock, "path").ok_or_else(|| format!("{name} has no path"))?;
    let id = text(lock, "id").ok_or_else(|| format!("{name} has no id"))?;
    let (before, after) = (text(&value, "before"), text(&value, "after"));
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

/// The approvals of a view that may still count, and the commit they are judged
/// against.
///
/// An approval is used up once a commit holds it. So a record counts only when no
/// commit in the history of the base ever had it. The files that the base has now are
/// not enough: a revert deletes a used record, and a revert of that revert brings it
/// back. Reading the history costs a git process, so it happens only when a record
/// would let a change through.
pub struct Records<'a> {
    root: &'a Path,
    found: Vec<Approval>,
    base: Option<String>,
    spent: OnceCell<HashSet<String>>,
}

impl Records<'_> {
    fn spent(&self) -> Result<&HashSet<String>, String> {
        if let Some(spent) = self.spent.get() {
            return Ok(spent);
        }
        let spent = match &self.base {
            Some(base) => committed_keys(self.root, &[base])?,
            None => HashSet::new(),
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

fn committed_keys(root: &Path, revs: &[&str]) -> Result<HashSet<String>, String> {
    let records = committed_approvals(root, revs)?;
    Ok(records.into_iter().map(|record| record.key).collect())
}

/// Every approval that any commit in the history of `revs` ever had, also when a later
/// commit deleted its file. In a shallow clone git knows only the newest commits; CI
/// checks a full clone.
pub fn committed_approvals(root: &Path, revs: &[&str]) -> Result<Vec<Approval>, String> {
    if revs.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec![
        "--no-replace-objects",
        "rev-list",
        "--objects",
        "--full-history",
    ];
    args.extend(revs);
    args.extend(["--", APPROVALS]);
    let listed = git(root, &args)?;
    let blobs: Vec<String> = String::from_utf8_lossy(&listed)
        .lines()
        .filter_map(|line| line.split_once(' '))
        .filter(|(_, path)| path.ends_with(".json"))
        .map(|(blob, _)| blob.to_string())
        .collect();
    let mut records = Vec::new();
    for (blob, bytes) in blobs.iter().zip(cat_files(root, &blobs)) {
        let bytes = bytes.ok_or_else(|| {
            format!("git could not read {blob}, an approval in the history of this repository")
        })?;
        records.extend(parse_approval(blob, &bytes).ok());
    }
    Ok(records)
}

/// The files with approvals that differ between a commit and `to`, a commit or the
/// index, or `None` for a file that lock cannot read as an approval.
pub fn added_approvals(
    root: &Path,
    from: &str,
    to: &View,
) -> Result<Vec<(String, Option<Approval>)>, String> {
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
    let paths = nul_paths(&git(root, &args)?);
    let contents = to.read_all(root, &paths);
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
    git(
        root,
        &[
            "ls-tree",
            "-z",
            "-r",
            "--name-only",
            commit,
            "--",
            APPROVALS,
        ],
    )
    .map(|bytes| nul_paths(&bytes).into_iter().collect())
}

fn approvals_since<'a>(root: &'a Path, view: &View, base: &str) -> Result<Records<'a>, String> {
    // A record that the base already has was used by an earlier commit, so it cannot
    // approve anything again. An error here must not let old records count.
    let base_paths = approval_names(root, base)?;
    let paths: Vec<String> = view
        .files(root, APPROVALS)?
        .into_iter()
        .filter(|path| path.ends_with(".json") && !base_paths.contains(path))
        .collect();
    let found = paths
        .iter()
        .zip(view.read_all(root, &paths))
        .filter_map(|(path, bytes)| bytes.map(|bytes| (path, bytes)))
        .map(|(path, bytes)| parse_approval(path, &bytes))
        .collect::<Result<_, _>>()?;
    Ok(Records {
        root,
        found,
        base: Some(base.to_string()),
        spent: OnceCell::new(),
    })
}

/// Where a check against `reference` starts: the commit where HEAD split off from it.
pub fn split_from(root: &Path, reference: &str) -> Result<String, String> {
    git_text(root, &["merge-base", reference, "HEAD"])
}

/// Uncommitted approvals, optionally limited to records for one path. Record files are
/// read before consulting git so edits with no matching records do not start git.
pub fn disk_approvals<'a>(root: &'a Path, filter: Option<&str>) -> Result<Records<'a>, String> {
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
        let bytes = fs::read(item.path()).map_err(|error| format!("{name}: {error}"))?;
        let record = parse_approval(&name, &bytes)?;
        if filter.is_none_or(|path| eq(&record.path, path)) {
            found.push((format!("{APPROVALS}/{name}"), record));
        }
    }
    let base = (!found.is_empty()
        && git(root, &["rev-parse", "--verify", "--quiet", "HEAD"]).is_ok())
    .then(|| "HEAD".to_string());
    let tracked = match &base {
        Some(head) => approval_names(root, head)?,
        None => HashSet::new(),
    };
    Ok(Records {
        root,
        found: found
            .into_iter()
            .filter(|(name, _)| !tracked.contains(name))
            .map(|(_, record)| record)
            .collect(),
        base,
        spent: OnceCell::new(),
    })
}

/// Whether records lead from one state of a lock to another. Several approved
/// steps in a row count, so a region approved twice since the last commit passes.
fn leads<'a>(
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

fn state_at(root: &Path, commit: &str, path: &str, id: &str) -> Option<String> {
    let view = View::Commit(commit.to_string());
    if id == WHOLE_FILE {
        let listed = parse_file_locks(view.read(root, FILE_LOCKS).as_deref()).ok()?;
        if !listed.iter().any(|locked| eq(locked, path)) {
            return None;
        }
    }
    lock_state(path, id, &view.read(root, path)?)
}

fn stays(root: &Path, base: &View, target: &View, lock: &Entry) -> Option<String> {
    let text = |view: &View| Some(regions::decode(&view.read(root, &lock.path)?).0);
    let now = text(target)?;
    if lock.id == WHOLE_FILE {
        return Some(now);
    }
    regions::text_left(&lock.text, &text(base)?, &now)
}

fn returned_without_approval(
    root: &Path,
    records: &Records,
    (base, rev): (&str, &str),
    (path, id): (&str, &str),
    (from, to): (Option<&str>, Option<&str>),
) -> Result<bool, String> {
    let range = format!("{base}..{rev}");
    let mut args = vec![
        "--literal-pathspecs",
        "log",
        "--full-history",
        "--format=%H %P",
        &range,
        "--",
        path,
    ];
    if id == WHOLE_FILE {
        args.push(FILE_LOCKS);
    }
    let mut given = None;
    for line in git_text(root, &args)?.lines() {
        let mut commits = line.split_whitespace();
        let Some(commit) = commits.next() else {
            continue;
        };
        let state = state_at(root, commit, path, id);
        if state.as_deref() == to
            || !commits.any(|parent| state_at(root, parent, path, id).as_deref() == to)
        {
            continue;
        }
        let given = match &given {
            Some(given) => given,
            None => given.insert(committed_approvals(root, &[rev])?),
        };
        let spent = records.spent()?;
        let new = given.iter().filter(|record| !spent.contains(&record.key));
        if to.is_none() || leads(new, path, id, to, state.as_deref()) {
            let used = committed_keys(root, &[commit])?;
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
/// has no lock in HEAD does not stop it. It is for putting locked text back, which an
/// agent must not be able to prevent with a broken file.
pub fn violations_to_repair(root: &Path) -> Result<Vec<Violation>, String> {
    compare(root, &View::Worktree, "HEAD", None, true)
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

fn compare(
    root: &Path,
    target: &View,
    base: &str,
    reference: Option<&str>,
    only_locked: bool,
) -> Result<Vec<Violation>, String> {
    if git(
        root,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{base}^{{commit}}"),
        ],
    )
    .is_err()
    {
        return Ok(Vec::new());
    }
    // Only a file that differs from the base can hold a changed lock, so the check
    // reads those files and stays fast in a large repository.
    let mut args = vec!["diff", "--name-only", "--no-renames"];
    if let View::Index = target {
        args.push("--cached");
    }
    args.push(base);
    if let View::Commit(rev) = target {
        args.push(rev);
    }
    args.push("-z");
    let mut changed: Vec<String> = nul_paths(&git(root, &args)?);
    let base_view = View::Commit(base.to_string());
    let base_whole = parse_file_locks(base_view.read(root, FILE_LOCKS).as_deref())?;
    if changed.iter().any(|path| path == FILE_LOCKS) {
        // A whole-file lock can disappear from the list while its file stays the same.
        changed.extend(base_whole.iter().cloned());
    }
    changed.sort();
    changed.dedup();
    let baseline = locks_in(root, &base_view, &changed, &base_whole)?;
    if only_locked {
        changed.retain(|path| baseline.keys().any(|(locked, _)| locked == path));
    }
    let target_whole = parse_file_locks(target.read(root, FILE_LOCKS).as_deref())?;
    let current = locks_in(root, target, &changed, &target_whole)?;
    let mut problems = Vec::new();
    let mut records = None;
    let mut merged_keys = None;
    for (key, before) in baseline {
        let after = current.get(&key).cloned();
        let after_hash = after.as_ref().and_then(|entry| entry.hash.clone());
        if after.is_some() && after_hash == before.hash {
            continue;
        }
        let records = match &records {
            Some(records) => records,
            None => records.insert(approvals_since(root, target, base)?),
        };
        let (path, id) = (before.path.as_str(), before.id.as_str());
        let (from, to) = (before.hash.as_deref(), after_hash.as_deref());
        let mut approved = records.allow(path, id, from, to)?;
        if approved
            && let Some(reference) = reference
            && state_at(root, reference, path, id).as_deref() != to
        {
            let used = match &merged_keys {
                Some(used) => used,
                None => merged_keys.insert(committed_keys(root, &[reference])?),
            };
            approved = records.allow_without(used, path, id, from, to)?;
        }
        if approved && let View::Commit(rev) = target {
            approved =
                !returned_without_approval(root, records, (base, rev), (path, id), (from, to))?;
        }
        if !approved {
            let stays = match &after {
                Some(_) => None,
                None => stays(root, &base_view, target, &before),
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
