//! The commits that a branch adds, checked one by one. Comparing only the two ends would
//! miss locked text that one commit changes and a later one puts back, and then the text
//! that no person approved stays in the history, where a checkout brings it up again.
//!
//! Every commit has to pass the rule of the commit check: a lock that differs from the
//! parent needs an approval. An approval counts for the commit that brings it, or for one
//! other change on the branch when that commit did not need it, so a change that is already
//! committed can still be approved in a later commit.
//!
//! git answers for all commits at once, so a long branch takes a few processes, not a few
//! for each commit.

use crate::paths::eq;
use crate::regions::{self, Region, hash, supports_markers, text_left};
use crate::repo::{
    APPROVALS, Approval, Entry, FETCH_ALL, FILE_LOCKS, View, Violation, WHOLE_FILE, chain, cut_off,
    feed, git, git_text, is_record, objects, odd_name, parse_approval, parse_file_locks, state_in,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

/// One file that differs between a parent and its commit, by the objects that hold it.
struct Changed {
    path: String,
    /// The name is not valid UTF-8, so `path` only shows it.
    odd: bool,
    old: Option<String>,
    new: Option<String>,
}

struct Commit {
    id: String,
    tree: String,
    parents: Vec<String>,
}

type Key = (String, String);
type Regions = Result<Vec<Region>, String>;
/// The whole-file locks in each commit, or why its list cannot be read.
type Lists = HashMap<String, Result<Vec<String>, String>>;

/// A lock that differs between a commit and one of its parents.
struct Moved {
    from: Option<String>,
    to: Option<String>,
    old: Option<String>,
    new: Option<String>,
}

/// The commits of `rev` that `base` and the commits in `known` do not have.
pub struct Branch<'a> {
    root: &'a Path,
    commits: Vec<Commit>,
    /// What each pair of trees differs in.
    changes: HashMap<(String, String), Vec<Changed>>,
    trees: HashMap<String, String>,
    /// The approvals that each commit brings, `None` for one that lock cannot read.
    records: Vec<Vec<Option<Approval>>>,
    /// The content of every blob that may hold a lock.
    contents: HashMap<String, Vec<u8>>,
    /// The regions of a blob, by the blob and the path that decides on the syntax.
    regions: RefCell<HashMap<(String, String), Regions>>,
}

fn short(commit: &str) -> &str {
    &commit[..commit.len().min(10)]
}

impl<'a> Branch<'a> {
    pub fn read(
        root: &'a Path,
        base: Option<&str>,
        rev: &str,
        known: &[String],
    ) -> Result<Branch<'a>, String> {
        let left_out: Vec<String> = base
            .into_iter()
            .chain(known.iter().map(String::as_str))
            .map(|commit| format!("^{commit}"))
            .collect();
        let mut args = vec![
            "-c",
            "log.showSignature=false",
            "log",
            "--topo-order",
            "--reverse",
            "--boundary",
            "--format=%m %H %T %P",
            rev,
        ];
        args.extend(left_out.iter().map(String::as_str));
        args.push("--");
        let mut branch = Branch {
            root,
            commits: Vec::new(),
            changes: HashMap::new(),
            trees: HashMap::new(),
            records: Vec::new(),
            contents: HashMap::new(),
            regions: RefCell::new(HashMap::new()),
        };
        for line in git_text(root, &args)?.lines() {
            let mut fields = line.split_whitespace().map(str::to_string);
            let (Some(mark), Some(id), Some(tree)) = (fields.next(), fields.next(), fields.next())
            else {
                return Err("git listed commits in a form that lock does not know".into());
            };
            branch.trees.insert(id.clone(), tree.clone());
            if mark != "-" {
                branch.commits.push(Commit {
                    id,
                    tree,
                    parents: fields.collect(),
                });
            }
        }
        if branch.commits.is_empty() {
            return Ok(branch);
        }
        let cut = cut_off(root)?;
        if branch.commits.iter().any(|commit| cut.contains(&commit.id)) {
            return Err(format!(
                "this clone does not have the whole history, so lock cannot check every commit of this branch. {FETCH_ALL}"
            ));
        }
        branch.read_changes()?;
        branch.read_records()?;
        Ok(branch)
    }

    fn read_changes(&mut self) -> Result<(), String> {
        let mut pairs: Vec<(String, String)> = Vec::new();
        let mut seen = HashSet::new();
        for commit in &self.commits {
            for parent in &commit.parents {
                let old = self
                    .trees
                    .get(parent)
                    .ok_or_else(|| format!("git did not list the commit {parent}"))?;
                let pair = (old.clone(), commit.tree.clone());
                if pair.0 != pair.1 && seen.insert(pair.clone()) {
                    pairs.push(pair);
                }
            }
        }
        if pairs.is_empty() {
            return Ok(());
        }
        let input: String = pairs
            .iter()
            .map(|(old, new)| format!("{old} {new}\n"))
            .collect();
        let args = [
            "diff-tree",
            "--stdin",
            "-r",
            "-z",
            "--raw",
            "--no-abbrev",
            "--no-renames",
        ];
        let listed = feed(self.root, &args, input)?;
        let unknown = || "git compared commits in a form that lock does not know".to_string();
        let mut rest = listed.as_slice();
        let until = |rest: &mut &[u8], end: u8| -> Result<Vec<u8>, String> {
            let at = rest.iter().position(|byte| *byte == end);
            let at = at.ok_or_else(unknown)?;
            let found = rest[..at].to_vec();
            *rest = &rest[at + 1..];
            Ok(found)
        };
        for (old, new) in pairs {
            if until(&mut rest, b'\n')? != format!("{old} {new}").as_bytes() {
                return Err(unknown());
            }
            let mut files = Vec::new();
            while rest.first() == Some(&b':') {
                let fields = String::from_utf8(until(&mut rest, 0)?).map_err(|_| unknown())?;
                let fields: Vec<&str> = fields[1..].split(' ').collect();
                let [old_mode, new_mode, old, new, _] = fields[..] else {
                    return Err(unknown());
                };
                // A submodule is a commit of another repository, not a file.
                let blob = |mode: &str, id: &str| {
                    (!matches!(mode, "000000" | "160000")).then(|| id.to_string())
                };
                let name = until(&mut rest, 0)?;
                files.push(Changed {
                    odd: std::str::from_utf8(&name).is_err(),
                    path: String::from_utf8_lossy(&name).into_owned(),
                    old: blob(old_mode, old),
                    new: blob(new_mode, new),
                });
            }
            self.changes.insert((old, new), files);
        }
        Ok(())
    }

    /// What differs between a parent and its commit.
    fn between(&self, parent: &str, commit: &Commit) -> &[Changed] {
        self.trees
            .get(parent)
            .and_then(|old| self.changes.get(&(old.clone(), commit.tree.clone())))
            .map_or(&[], Vec::as_slice)
    }

    fn read_records(&mut self) -> Result<(), String> {
        let mut brought: Vec<Vec<String>> = Vec::new();
        for commit in &self.commits {
            let mut parents = commit.parents.iter().map(|parent| {
                self.between(parent, commit)
                    .iter()
                    .filter(|file| is_record(&file.path))
                    .filter_map(|file| Some((file.path.clone(), file.new.clone()?)))
                    .collect::<BTreeSet<_>>()
            });
            brought.push(match parents.next() {
                // A merge brings only what none of its parents has.
                Some(first) => parents
                    .fold(first, |left, more| &left & &more)
                    .into_iter()
                    .map(|(_, id)| id)
                    .collect(),
                None => {
                    let view = View::Commit(commit.id.clone());
                    let files = view.files(self.root, APPROVALS)?;
                    view.blobs(self.root, &files)?
                        .into_iter()
                        .flatten()
                        .collect()
                }
            });
        }
        let ids: BTreeSet<&str> = brought.iter().flatten().map(String::as_str).collect();
        let wanted: Vec<(&str, &str)> = ids.iter().map(|id| (*id, "an approval")).collect();
        let parsed: HashMap<&str, Option<Approval>> = ids
            .iter()
            .copied()
            .zip(objects(self.root, &wanted)?)
            .map(|(id, (_, bytes))| (id, parse_approval(id, &bytes).ok()))
            .collect();
        self.records = brought
            .iter()
            .map(|ids| ids.iter().map(|id| parsed[id.as_str()].clone()).collect())
            .collect();
        Ok(())
    }

    /// Every approval that a commit of the branch brings, `None` for one that lock cannot
    /// read.
    pub fn brought(&self) -> impl Iterator<Item = &Option<Approval>> {
        self.records.iter().flatten()
    }

    /// The whole-file locks in each commit and in its parents.
    fn lists(&mut self) -> Result<Lists, String> {
        let list = [FILE_LOCKS.to_string()];
        let mut at: HashMap<&str, Option<String>> = HashMap::new();
        for commit in &self.commits {
            let change = |parent: &str| {
                let files = self.between(parent, commit);
                files.iter().find(|file| file.path == FILE_LOCKS)
            };
            let look = |commit: &str| -> Result<Option<String>, String> {
                let found = View::Commit(commit.to_string()).blobs(self.root, &list)?;
                Ok(found.into_iter().next().flatten())
            };
            let here = match commit.parents.first() {
                None => look(&commit.id)?,
                Some(first) => {
                    if !at.contains_key(first.as_str()) {
                        at.insert(first, look(first)?);
                    }
                    match change(first) {
                        Some(file) => file.new.clone(),
                        None => at[first.as_str()].clone(),
                    }
                }
            };
            for parent in commit.parents.iter().skip(1) {
                let there = change(parent).map_or_else(|| here.clone(), |file| file.old.clone());
                at.insert(parent, there);
            }
            at.insert(&commit.id, here);
        }
        let ids: BTreeSet<&str> = at.values().flatten().map(String::as_str).collect();
        let wanted: Vec<(&str, &str)> = ids.iter().map(|id| (*id, FILE_LOCKS)).collect();
        let parsed: HashMap<&str, Result<Vec<String>, String>> = ids
            .iter()
            .copied()
            .zip(objects(self.root, &wanted)?)
            .map(|(id, (_, bytes))| (id, parse_file_locks(Some(&bytes))))
            .collect();
        Ok(at
            .iter()
            .map(|(commit, id)| {
                let listed = id
                    .as_deref()
                    .map_or(Ok(Vec::new()), |id| parsed[id].clone());
                (commit.to_string(), listed)
            })
            .collect())
    }

    /// Reads the blobs of the changed files that may hold a lock, and keeps those that do.
    fn read_contents(&mut self, whole: &BTreeSet<&String>) -> Result<(), String> {
        let mut wanted: BTreeMap<&str, (&str, bool, bool)> = BTreeMap::new();
        for file in self.changes.values().flatten() {
            let listed = whole.iter().any(|path| eq(path, &file.path));
            if !listed && !supports_markers(&file.path) {
                continue;
            }
            for id in [&file.old, &file.new].into_iter().flatten() {
                let (_, all, odd) = wanted.entry(id).or_insert((&file.path, false, false));
                *all |= listed;
                *odd |= file.odd;
            }
        }
        let ids: Vec<(&str, &str)> = wanted.iter().map(|(id, (path, ..))| (*id, *path)).collect();
        let mut contents = HashMap::new();
        let mut refused = None;
        let marker = b"LOCKED:";
        crate::repo::each_object(self.root, &ids, |id, _, bytes| {
            let marked = bytes.windows(marker.len()).any(|part| part == marker);
            let (path, all, odd) = wanted[id];
            if marked && odd {
                refused = Some(odd_name(path));
            }
            if marked || all {
                contents.insert(id.to_string(), bytes);
            }
        })?;
        self.contents = contents;
        refused.map_or(Ok(()), Err)
    }

    fn regions(&self, blob: Option<&String>, path: &str) -> Result<Vec<Region>, String> {
        let Some((blob, bytes)) = blob.and_then(|blob| self.contents.get_key_value(blob)) else {
            return Ok(Vec::new());
        };
        // Binary files hold no text markers.
        if bytes.contains(&0) {
            return Ok(Vec::new());
        }
        let key = (blob.clone(), path.to_string());
        if let Some(known) = self.regions.borrow().get(&key) {
            return known.clone();
        }
        let found = regions::regions(path, &regions::decode(bytes).0);
        self.regions.borrow_mut().insert(key, found.clone());
        found
    }

    /// The locks that differ between one parent and its commit.
    fn moved(
        &self,
        commit: &Commit,
        parent: &str,
        lists: &Lists,
    ) -> Result<BTreeMap<Key, Moved>, String> {
        let broken = |path: &str, at: &str, error: &str| {
            format!(
                "the locks of {path} cannot be read in commit {} ({error}), so lock cannot check that commit. Combine it with the commit that repairs them, for example with `git rebase -i`",
                short(at)
            )
        };
        let mine = |id: &str| self.commits.iter().any(|commit| commit.id == id);
        let mut found = BTreeMap::new();
        let files = self.between(parent, commit);
        let old_list = match &lists[parent] {
            Ok(list) => list.as_slice(),
            // The commit that broke the list is refused itself.
            Err(_) if mine(parent) => &[],
            Err(error) => return Err(broken(FILE_LOCKS, parent, error)),
        };
        let new_list = match &lists[&commit.id] {
            Ok(list) => list.as_slice(),
            Err(_) if old_list.is_empty() => &[],
            Err(error) => return Err(broken(FILE_LOCKS, &commit.id, error)),
        };
        let sum = |blob: Option<&String>| Some(hash(self.contents.get(blob?)?));
        for file in files {
            let old = match self.regions(file.old.as_ref(), &file.path) {
                Ok(old) => old,
                Err(_) if mine(parent) => Vec::new(),
                Err(error) => return Err(broken(&file.path, parent, &error)),
            };
            if !old.is_empty() {
                let new = self
                    .regions(file.new.as_ref(), &file.path)
                    .map_err(|error| broken(&file.path, &commit.id, &error))?;
                for region in old {
                    let to = new.iter().find(|now| now.id == region.id);
                    let to = to.map(|now| now.hash.clone());
                    if to.as_ref() != Some(&region.hash) {
                        let moved = Moved {
                            from: Some(region.hash),
                            to,
                            old: file.old.clone(),
                            new: file.new.clone(),
                        };
                        found.insert((file.path.clone(), region.id), moved);
                    }
                }
            }
        }
        for path in old_list {
            let file = files.iter().find(|file| eq(&file.path, path));
            let stays = new_list.iter().any(|now| eq(now, path));
            let (old, new) = match file {
                Some(file) => (file.old.clone(), file.new.clone()),
                None if stays => continue,
                None => {
                    let view = View::Commit(parent.to_string());
                    let blob = view.blobs(self.root, std::slice::from_ref(path))?.remove(0);
                    (blob.clone(), blob)
                }
            };
            let from = match (&old, file) {
                (Some(_), None) => View::Commit(parent.to_string())
                    .read(self.root, path)?
                    .map(|bytes| hash(&bytes)),
                _ => sum(old.as_ref()),
            };
            let to = if stays { sum(new.as_ref()) } else { None };
            if from != to {
                let name = file.map_or(path, |file| &file.path).clone();
                let moved = Moved { from, to, old, new };
                found.insert((name, WHOLE_FILE.to_string()), moved);
            }
        }
        Ok(found)
    }

    /// The locks that a commit changed itself. A merge did not change a lock when it took
    /// the version of the parent that changed it since the two split.
    fn own(&self, commit: &Commit, lists: &Lists) -> Result<Vec<(Key, Vec<Moved>)>, String> {
        let mut parents = Vec::new();
        for parent in &commit.parents {
            parents.push(self.moved(commit, parent, lists)?);
        }
        if let [_] = parents[..] {
            let only = parents.remove(0);
            return Ok(only
                .into_iter()
                .map(|(key, moved)| (key, vec![moved]))
                .collect());
        }
        let keys: BTreeSet<Key> = parents
            .iter()
            .flat_map(|moved| moved.keys().cloned())
            .collect();
        let mut own = Vec::new();
        for key in keys {
            let (path, id) = &key;
            let to = parents.iter().find_map(|moved| moved.get(&key));
            let to = to.and_then(|moved| moved.to.clone());
            let mut taken = Vec::new();
            for (at, parent) in commit.parents.iter().enumerate() {
                if !parents[at].contains_key(&key) && self.state(parent, path, id)? == to {
                    taken.push(parent);
                }
            }
            let mut changed = Vec::new();
            for (at, parent) in commit.parents.iter().enumerate() {
                let Some(moved) = parents[at].remove(&key) else {
                    continue;
                };
                let mut brought = false;
                for other in &taken {
                    let split = git_text(self.root, &["merge-base", parent, other]).ok();
                    let before = match split {
                        Some(split) => self.state(&split, path, id)?,
                        None => None,
                    };
                    // The other side has a new text, or both sides do.
                    brought |= before.is_some() && before != to;
                }
                if !brought {
                    changed.push(moved);
                }
            }
            // A text that neither side had needs one approval, from either of them.
            if taken.is_empty() && !changed.is_empty() {
                own.push((key, changed));
            } else {
                own.extend(changed.into_iter().map(|moved| (key.clone(), vec![moved])));
            }
        }
        Ok(own)
    }

    fn state(&self, commit: &str, path: &str, id: &str) -> Result<Option<String>, String> {
        let wanted = [path.to_string(), FILE_LOCKS.to_string()];
        let files = View::Commit(commit.to_string()).read_all(self.root, &wanted)?;
        Ok(state_in(path, id, files[0].as_deref(), files[1].as_deref()))
    }

    fn text(&self, blob: Option<&String>, path: &str, id: &str) -> Result<Option<String>, String> {
        let Some(blob) = blob else {
            return Ok(None);
        };
        if id == WHOLE_FILE {
            let bytes = match self.contents.get(blob) {
                Some(bytes) => bytes.clone(),
                None => git(self.root, &["cat-file", "blob", blob])?,
            };
            return Ok(Some(regions::decode(&bytes).0));
        }
        let found = self.regions(Some(blob), path).unwrap_or_default();
        Ok(found
            .into_iter()
            .find(|region| region.id == id)
            .map(|region| region.text))
    }

    /// The changes to locks that no approval on the branch covers. `spent` tells which
    /// approvals the base has used; it is asked only when an approval would count.
    pub fn unapproved(
        &mut self,
        spent: impl FnOnce() -> Result<HashSet<String>, String>,
    ) -> Result<Vec<Violation>, String> {
        if self.commits.is_empty() {
            return Ok(Vec::new());
        }
        let lists = self.lists()?;
        let whole: BTreeSet<&String> = lists.values().flatten().flatten().collect();
        self.read_contents(&whole)?;
        let mut open = Vec::new();
        for (at, commit) in self.commits.iter().enumerate() {
            for (key, moved) in self.own(commit, &lists)? {
                open.push((at, key, moved));
            }
        }
        if !open.is_empty() && self.brought().flatten().next().is_some() {
            open = self.match_records(open, &spent()?);
        }
        let mut found: Vec<Violation> = Vec::new();
        for (at, (path, id), mut moved) in open {
            let Moved { from, to, old, new } = moved.remove(0);
            let known = found.iter().any(|seen| {
                (&seen.before.path, &seen.before.id, &seen.before.hash) == (&path, &id, &from)
                    && seen.after.as_ref().and_then(|after| after.hash.clone()) == to
            });
            if known {
                continue;
            }
            let entry = |text: Option<String>, hash: Option<String>| Entry {
                path: path.clone(),
                id: id.clone(),
                text: text.unwrap_or_default(),
                hash,
            };
            let before = entry(self.text(old.as_ref(), &path, &id)?, from);
            let whole = |blob| self.text(blob, &path, WHOLE_FILE);
            let stays = match (&to, whole(old.as_ref())?, whole(new.as_ref())?) {
                (None, Some(_), Some(now)) if id == WHOLE_FILE => Some(now),
                (None, Some(old), Some(now)) => text_left(&before.text, &old, &now),
                _ => None,
            };
            let after = match to {
                Some(to) => Some(entry(self.text(new.as_ref(), &path, &id)?, Some(to))),
                None => None,
            };
            found.push(Violation {
                before,
                after,
                stays,
                commit: Some(short(&self.commits[at].id).to_string()),
                taken_back: false,
            });
        }
        Ok(found)
    }

    /// Takes one approval for each change, and returns the changes that are left. The
    /// approvals that a commit brings are for its own changes first.
    fn match_records(
        &self,
        open: Vec<(usize, Key, Vec<Moved>)>,
        spent: &HashSet<String>,
    ) -> Vec<(usize, Key, Vec<Moved>)> {
        let place: HashMap<&str, usize> = (self.commits.iter().enumerate())
            .map(|(at, commit)| (commit.id.as_str(), at))
            .collect();
        let mut numbers: HashMap<&str, usize> = HashMap::new();
        for record in self.brought().flatten() {
            let next = numbers.len();
            numbers.entry(&record.key).or_insert(next);
        }
        let words = numbers.len().div_ceil(64);
        // The approvals that a commit or one before it on the branch brought, as bits.
        let mut seen: Vec<Vec<u64>> = Vec::with_capacity(self.commits.len());
        let mut fresh: Vec<Vec<&Approval>> = Vec::with_capacity(self.commits.len());
        for (at, commit) in self.commits.iter().enumerate() {
            let mut bits = vec![0u64; words];
            for parent in &commit.parents {
                if let Some(parent) = place.get(parent.as_str()) {
                    for (word, more) in bits.iter_mut().zip(&seen[*parent]) {
                        *word |= more;
                    }
                }
            }
            let new = self.records[at].iter().flatten().filter(|record| {
                let number = numbers[record.key.as_str()];
                bits[number / 64] & (1 << (number % 64)) == 0 && !spent.contains(&record.key)
            });
            fresh.push(new.collect());
            for record in self.records[at].iter().flatten() {
                let number = numbers[record.key.as_str()];
                bits[number / 64] |= 1 << (number % 64);
            }
            seen.push(bits);
        }
        let mut used: HashSet<&str> = HashSet::new();
        let mut left = Vec::new();
        for (at, key, moved) in open {
            match cover(&fresh[at], &key, &moved) {
                Some(keys) => used.extend(keys),
                None => left.push((at, key, moved)),
            }
        }
        left.retain(|(_, key, moved)| {
            let pool: Vec<&Approval> = self
                .brought()
                .flatten()
                .filter(|record| {
                    !spent.contains(&record.key) && !used.contains(record.key.as_str())
                })
                .collect();
            let keys = cover(&pool, key, moved);
            used.extend(keys.iter().flatten());
            keys.is_none()
        });
        left
    }
}

/// The keys of the approvals that cover one change, given as the ways to see it.
fn cover<'a>(records: &[&'a Approval], (path, id): &Key, moved: &[Moved]) -> Option<Vec<&'a str>> {
    moved.iter().find_map(|moved| {
        let (from, to) = (moved.from.as_deref(), moved.to.as_deref());
        let steps = chain(records.iter().copied(), path, id, from, to)?;
        Some(steps.iter().map(|record| record.key.as_str()).collect())
    })
}
