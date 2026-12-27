//! Compares what lock reads itself with what git answers, in repositories that are made at
//! random, and tries the ways in which a command could use the difference.

use super::config::{Settings, knows_this_git};
use super::ignore::ignored;
use super::objects::{Store, blob_id, from_hex};
use super::scan::{Scan, scan};
use crate::head;
use crate::regions::supports_markers;
use crate::repo::{View, feed, git, git_text};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Numbers that are the same in every run, so a failure can be repeated.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % sides
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.roll(from.len())]
    }
}

/// Looks for markers as the check before a command does.
pub(super) fn look(root: &Path, head: Option<&str>) -> Option<Scan> {
    scan(root, Settings::from_files(root).as_ref(), head)
}

pub(super) fn hooks(root: &Path) -> Option<String> {
    super::hooks_folder(root, &Settings::from_files(root)?)
}

pub(super) struct Repo(pub PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Repo {
    pub fn new() -> Repo {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let count = COUNT.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("lock-direct-{}-{count}", std::process::id()));
        fs::create_dir_all(&dir).expect("a folder");
        let repo = Repo(fs::canonicalize(dir).expect("its real path"));
        repo.git(&["init", "-q", "-b", "main"]);
        repo.git(&["config", "maintenance.auto", "false"]);
        repo.git(&["config", "user.name", "test"]);
        repo.git(&["config", "user.email", "test@example.com"]);
        repo
    }

    pub fn git(&self, args: &[&str]) {
        git(&self.0, args).unwrap_or_else(|error| panic!("git {args:?}: {error}"));
    }

    /// Runs git where it may refuse, such as a commit of nothing.
    fn try_git(&self, args: &[&str]) {
        let _ = git(&self.0, args);
    }

    pub fn write(&self, path: &str, text: impl AsRef<[u8]>) {
        let full = self.0.join(path);
        if fs::create_dir_all(full.parent().expect("a folder")).is_ok() {
            let _ = fs::write(full, text);
        }
    }

    pub fn commit(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", "c", "--allow-empty"]);
    }

    pub fn listed(&self) -> Option<Vec<String>> {
        let head = head::head(&self.0).expect("HEAD");
        let found = look(&self.0, head.as_deref())?;
        let mut all = [found.worktree, found.committed].concat();
        all.sort();
        all.dedup();
        Some(all)
    }

    /// Fails when lock finds other files than git, or other content in HEAD.
    pub fn same_as_git(&self, when: &str) {
        let head = head::head(&self.0).expect("HEAD");
        let found = look(&self.0, head.as_deref())
            .unwrap_or_else(|| panic!("{when}: lock should read this itself"));
        let worktree = View::marked_on_disk(&self.0).expect("git grep");
        assert_eq!(found.worktree, worktree, "{when}: working tree");
        let mut all = [found.worktree.clone(), found.committed.clone()].concat();
        all.sort();
        all.dedup();
        for path in &found.worktree {
            let content = fs::read(self.0.join(path)).expect("a file with a marker");
            assert_eq!(found.contents.get(path), Some(&content), "{when}: {path}");
        }
        // In a file that holds no locks, a marker counts for nothing. git tells of one in the
        // index or HEAD all the same.
        let mut old = View::marked_anywhere(&self.0, &worktree, head.as_deref()).expect("git grep");
        old.retain(|path| supports_markers(path) || worktree.contains(path));
        assert_eq!(all, old, "{when}: working tree, index and HEAD");
        let Some(head) = head else { return };
        let tree = git(&self.0, &["ls-tree", "-r", "-z", &head]).expect("git ls-tree");
        for entry in String::from_utf8_lossy(&tree).split_terminator('\0') {
            let (about, path) = entry.split_once('\t').expect("a path");
            let about: Vec<&str> = about.split(' ').collect();
            let id = (about[1] != "commit").then(|| from_hex(about[2]).expect("an object"));
            assert_eq!(found.at_head(path), id.as_ref(), "{when}: {path} in HEAD");
        }
    }
}

const FOLDERS: [&str; 9] = [
    "",
    "src/",
    "src/deep/er/",
    "Build/",
    "build/",
    "node_modules/x/",
    "ünï/",
    "a b/",
    "src/build/",
];
const NAMES: [&str; 12] = [
    "a.ts",
    "A.ts",
    "b.log",
    "c.txt",
    "keep.log",
    "ä.md",
    "日本.py",
    "x y.sh",
    ".env",
    "file",
    "a-b.TS",
    "[x].md",
];
const PATTERNS: [&str; 43] = [
    "*.log",
    "!keep.log",
    "build/",
    "/build",
    "Build",
    "**/build/",
    "src/**",
    "!src/a.ts",
    "src/*",
    "node_modules",
    "*.t?",
    "[ab].ts",
    "[!ab].*",
    "[A-Z].ts",
    "[^a-c]*",
    "a b/",
    "ünï",
    "日本.*",
    "**/deep/**/a.ts",
    "src/**/b.log",
    "/*",
    "!/src",
    "!/src/",
    "*",
    "!*.ts",
    "file",
    "/src/deep/*/c.txt",
    "x y.sh   ",
    "#comment",
    "",
    "!",
    "/",
    "a**s",
    "**",
    "/**",
    "src/deep//",
    "*.TS",
    "deep/er",
    ".env*",
    "?",
    "[a-c-].ts",
    "s*/**/*.md",
    "***/er/",
];

fn text(dice: &mut Dice) -> String {
    let end = dice.pick(&["\n", "\r\n"]);
    let mut text = String::new();
    for _ in 0..dice.roll(40) {
        text.push_str(&format!("line {}{end}", dice.roll(9)));
    }
    if dice.roll(3) == 0 {
        text.push_str(dice.pick(&[
            "// LOCKED: a START",
            "\0LOCKED:\0",
            "XLOCKED:x",
            "locked:",
            "LOCKED :",
        ]));
        text.push_str(end);
    }
    text
}

fn path(dice: &mut Dice) -> String {
    format!("{}{}", dice.pick(&FOLDERS), dice.pick(&NAMES))
}

fn patterns(dice: &mut Dice) -> String {
    let end = dice.pick(&["\n", "\r\n"]);
    let mut text = String::from(dice.pick(&["", "", "\u{feff}"]));
    for _ in 0..dice.roll(6) {
        text.push_str(dice.pick(&PATTERNS));
        text.push_str(end);
    }
    text
}

fn change(repo: &Repo, dice: &mut Dice) -> &'static str {
    let one = path(dice);
    match dice.roll(20) {
        0..=5 => {
            repo.write(&one, text(dice));
            "write"
        }
        6 => {
            let _ = fs::remove_file(repo.0.join(&one));
            "delete"
        }
        7 | 8 => {
            repo.write(".gitignore", patterns(dice));
            "ignore"
        }
        9 => {
            let folder = dice.pick(&FOLDERS);
            repo.write(&format!("{folder}.gitignore"), patterns(dice));
            "ignore below"
        }
        10 => {
            repo.write(".git/info/exclude", patterns(dice));
            "exclude"
        }
        11 => {
            repo.try_git(&["add", "-A"]);
            "add"
        }
        12 => {
            repo.try_git(&["add", "-f", "--", &one]);
            "add ignored"
        }
        13 => {
            repo.try_git(&["add", "-f", "-N", "--", &one]);
            "announce"
        }
        14 | 15 => {
            repo.try_git(&["commit", "-qm", "c"]);
            "commit"
        }
        16 => {
            repo.try_git(&["gc", "-q", "--prune=now"]);
            "pack"
        }
        17 => {
            let bit = dice.pick(&[
                "--skip-worktree",
                "--assume-unchanged",
                "--no-skip-worktree",
            ]);
            repo.try_git(&["update-index", bit, "--", &one]);
            "bits"
        }
        18 => {
            let blob =
                feed(&repo.0, &["hash-object", "-w", "--stdin"], text(dice)).expect("a blob");
            let blob = String::from_utf8_lossy(&blob).trim().to_string();
            let entries = format!(
                "0 {:040}\t{one}\n100644 {blob} 1\t{one}\n100644 {blob} 3\t{one}\n",
                0
            );
            let _ = feed(&repo.0, &["update-index", "--index-info"], entries);
            "conflict"
        }
        _ => {
            let version = dice.pick(&["2", "3", "4"]);
            repo.try_git(&["update-index", "--index-version", version]);
            "index version"
        }
    }
}

fn rounds() -> usize {
    let more = std::env::var("LOCK_TEST_ROUNDS").ok();
    more.and_then(|rounds| rounds.parse().ok()).unwrap_or(12)
}

fn random_repositories(seed: u64) {
    if !super::ON {
        return;
    }
    for round in 0..rounds() as u64 {
        let mut dice = Dice(seed * 1_000_003 + round * 7_919 + 1);
        let repo = Repo::new();
        repo.git(&[
            "config",
            "core.autocrlf",
            dice.pick(&["true", "false", "input"]),
        ]);
        for _ in 0..12 {
            repo.write(&path(&mut dice), text(&mut dice));
        }
        let mut done = Vec::new();
        for _ in 0..3 {
            for _ in 0..5 {
                done.push(change(&repo, &mut dice));
            }
            repo.same_as_git(&format!("seed {seed}, round {round}, after {done:?}"));
        }
    }
}

#[test]
fn finds_the_files_that_git_finds_1() {
    random_repositories(1);
}

#[test]
fn finds_the_files_that_git_finds_2() {
    random_repositories(2);
}

#[test]
fn finds_the_files_that_git_finds_3() {
    random_repositories(3);
}

/// Many patterns against one full tree of files that all hold a marker.
#[test]
fn ignores_the_files_that_git_ignores() {
    if !super::ON {
        return;
    }
    let repo = Repo::new();
    for folder in FOLDERS {
        for name in NAMES {
            repo.write(&format!("{folder}{name}"), "LOCKED:\n");
        }
    }
    let mut dice = Dice(77);
    for round in 0..rounds() * 6 {
        let fold = dice.pick(&["true", "false"]);
        repo.git(&["config", "core.ignorecase", fold]);
        let mut said = Vec::new();
        for file in [
            ".gitignore",
            "src/.gitignore",
            "src/deep/.gitignore",
            ".git/info/exclude",
        ] {
            let patterns = patterns(&mut dice);
            repo.write(file, &patterns);
            said.push(patterns);
        }
        let found = look(&repo.0, None).expect("lock reads this itself");
        let old = View::marked_on_disk(&repo.0).expect("git grep");
        assert_eq!(
            found.worktree, old,
            "round {round}, ignorecase {fold}, {said:?}"
        );
    }
}

#[test]
fn other_worktrees_submodules_and_sparse_checkouts() {
    if !super::ON {
        return;
    }
    let repo = Repo::new();
    repo.write("src/a.ts", "// LOCKED: a START\n");
    repo.write("docs/b.md", "LOCKED: b\n");
    repo.write("docs/.gitignore", "*.log\n");
    repo.commit();
    repo.git(&["worktree", "add", "-q", "inside", "-b", "other"]);
    repo.write("inside/new.ts", "LOCKED: in another worktree\n");
    repo.write("plain/f.txt", "LOCKED: f\n");
    repo.same_as_git("another worktree inside");

    let inside = Repo(repo.0.join("inside"));
    inside.same_as_git("in a linked worktree");
    let shown = git_text(&inside.0, &["rev-parse", "--git-path", "hooks"]).expect("hooks");
    if knows_this_git() {
        assert_eq!(hooks(&inside.0), Some(shown));
        assert_eq!(hooks(&repo.0).as_deref(), Some(".git/hooks"));
    }

    let head = git_text(&repo.0, &["rev-parse", "HEAD"]).expect("HEAD");
    let link = format!("160000,{head},module");
    repo.git(&["update-index", "--add", "--cacheinfo", &link]);
    repo.git(&["commit", "-qm", "a submodule"]);
    repo.same_as_git("a submodule that is not checked out");

    inside.git(&["add", "-A"]);
    inside.git(&["commit", "-qm", "more"]);
    inside.git(&["sparse-checkout", "set", "--no-sparse-index", "src"]);
    assert!(!inside.0.join("docs").exists());
    inside.same_as_git("a sparse checkout");
    inside.git(&["sparse-checkout", "set", "--sparse-index", "src"]);
    assert!(
        inside.listed().is_none(),
        "git reads an index with whole folders"
    );
}

#[test]
fn the_settings_are_those_of_git() {
    if !super::ON || !knows_this_git() {
        return;
    }
    let repo = Repo::new();
    for (key, value) in [
        ("alias.x", "!f() { echo \"a # b\"; }; f"),
        ("alias.y", "one\ttwo\\three"),
        ("branch.Some/Name.remote", "origin"),
        ("core.excludesFile", "C:\\none"),
        ("core.empty", ""),
        ("core.spaces", "  both  "),
    ] {
        repo.git(&["config", key, value]);
    }
    let file = repo.0.join(".git/config");
    let more = "[core] # a comment\r\n\tCommented = yes ; as here\n\tnothing\n[Section \"Sub Part\"]\n  KEY=  a  \"b # c\"  \n";
    fs::write(&file, fs::read_to_string(&file).expect("config") + more).expect("config");
    let read = Settings::from_files(&repo.0).expect("lock reads this itself");
    let asked = Settings::from_git(&repo.0).expect("git config");
    // Lock itself gives git two settings with `-c`.
    let asked: Vec<_> = asked.iter().filter(|one| one.scope != "command").collect();
    assert_eq!(read.iter().collect::<Vec<_>>(), asked);
    let text = fs::read_to_string(&file).expect("config");
    for unknown in [
        "[include]\n\tpath = x\n",
        "[INCLUDEIF \"gitdir:x\"]\n\tpath = x\n",
        "[a.b]\nc=d\n",
        "[a]\nb = \"c\\\nd\"\n",
        "[a]\nb = \"c\n",
        "[a] b = c\n",
    ] {
        fs::write(&file, format!("{text}{unknown}")).expect("config");
        assert!(Settings::from_files(&repo.0).is_none(), "{unknown}");
    }
}

/// Why: each of these is a way to make a locked file look unlocked, or as if it had not
/// changed, to a check that trusts what git's files say about it.
#[test]
fn a_command_cannot_hide_a_locked_file() {
    if !super::ON {
        return;
    }
    let locked = "// LOCKED: a START\nx\n// LOCKED: a END\n";
    let plain = &format!("//{}\n", "-".repeat(locked.len() - 3));
    let start = || {
        let repo = Repo::new();
        repo.git(&["config", "core.autocrlf", "false"]);
        repo.write("src/a.ts", locked);
        repo.write("src/b.ts", "b\n");
        repo.commit();
        repo
    };
    let lists = |repo: &Repo, how: &str| {
        repo.same_as_git(how);
        let listed = repo.listed().expect("lock reads this itself");
        assert!(
            listed.contains(&"src/a.ts".to_string()),
            "{how}: {listed:?}"
        );
    };

    let repo = start();
    let file = repo.0.join("src/a.ts");
    let time = fs::metadata(&file)
        .and_then(|at| at.modified())
        .expect("a time");
    fs::write(&file, plain).expect("write");
    let open = fs::File::options().write(true).open(&file).expect("open");
    open.set_modified(time).expect("set the time");
    drop(open);
    lists(&repo, "same size and time, other content");
    let head = head::head(&repo.0).expect("HEAD");
    let found = look(&repo.0, head.as_deref()).expect("a scan");
    assert_ne!(
        blob_id(plain.as_bytes()).as_ref(),
        found.at_head("src/a.ts")
    );

    let repo = start();
    repo.write(".gitignore", "*\n");
    repo.write(".git/info/exclude", "src\n");
    fs::remove_file(repo.0.join("src/a.ts")).expect("delete");
    lists(&repo, "ignored and deleted");

    let repo = start();
    repo.git(&["rm", "-q", "--cached", "src/a.ts"]);
    repo.write("src/a.ts", plain);
    lists(&repo, "gone from the index");
    fs::remove_file(repo.0.join(".git/index")).expect("delete");
    lists(&repo, "no index");

    let repo = start();
    repo.git(&["update-index", "--assume-unchanged", "src/a.ts"]);
    repo.write("src/a.ts", plain);
    repo.git(&["update-index", "--skip-worktree", "src/b.ts"]);
    lists(&repo, "bits in the index");

    let repo = start();
    git(&repo.0, &["init", "-q", "src"]).expect("git init");
    lists(&repo, "a repository around the file");

    // Other history in the place of HEAD.
    let repo = start();
    let old = git_text(&repo.0, &["rev-parse", "HEAD"]).expect("HEAD");
    repo.write("src/a.ts", plain);
    repo.commit();
    let new = git_text(&repo.0, &["rev-parse", "HEAD"]).expect("HEAD");
    repo.git(&["reset", "-q", "--hard", &old]);
    repo.git(&["replace", &old, &new]);
    repo.git(&["rm", "-q", "--cached", "src/a.ts"]);
    repo.write("src/a.ts", plain);
    lists(&repo, "a replaced commit");
}

/// Why: an object that is not what its name says must not count, and neither a damaged nor
/// a made-up file may end the hook, because agents take that as a yes.
#[test]
fn a_changed_git_file_is_left_to_git() {
    if !super::ON {
        return;
    }
    let repo = Repo::new();
    repo.write("a.ts", "LOCKED: a\n");
    repo.write("b.ts", "b\n");
    repo.commit();
    let blob = |path: &str| {
        let id = git_text(&repo.0, &["rev-parse", &format!("HEAD:{path}")]).expect("a blob");
        repo.0.join(".git/objects").join(&id[..2]).join(&id[2..])
    };
    let store = Store::new(&repo.0.join(".git"));
    let name = blob_id(b"LOCKED: a\n").expect("a name");
    assert_eq!(store.read(&name), Some(("blob", b"LOCKED: a\n".to_vec())));
    let (locked, other) = (blob("a.ts"), blob("b.ts"));
    let kept = fs::read(&locked).expect("an object");
    let put = |bytes: &[u8]| {
        let _ = fs::remove_file(&locked);
        fs::write(&locked, bytes).expect("write");
    };
    put(&fs::read(&other).expect("an object"));
    fs::remove_file(repo.0.join("a.ts")).expect("delete");
    assert_eq!(store.read(&name), None);
    assert!(repo.listed().is_none(), "another object under this name");
    put(&kept);
    assert!(repo.listed().is_some());

    // Every single byte of the index and of a pack, changed or cut off.
    let index = repo.0.join(".git/index");
    let whole = fs::read(&index).expect("the index");
    for at in 0..whole.len() {
        let mut bytes = whole.clone();
        bytes[at] ^= 0xff;
        fs::write(&index, &bytes).expect("write");
        let _ = super::index::read(&index);
        fs::write(&index, &whole[..at]).expect("write");
        assert!(super::index::read(&index).is_none_or(|entries| entries.len() < 3));
    }
    fs::write(&index, &whole).expect("write");
    for n in 0..30 {
        repo.write(
            "a.ts",
            format!("LOCKED: a\n{}{n}\n", "same line\n".repeat(90)),
        );
        repo.commit();
    }
    repo.git(&["gc", "-q", "--prune=now", "--aggressive"]);
    let list = git_text(
        &repo.0,
        &["rev-list", "--objects", "--no-object-names", "HEAD"],
    );
    let list = list.expect("objects");
    let names: Vec<_> = list
        .lines()
        .map(|id| from_hex(id).expect("a name"))
        .collect();
    let store = Store::new(&repo.0.join(".git"));
    let objects: Vec<_> = names
        .iter()
        .map(|id| store.read(id).expect("an object"))
        .collect();
    drop(store);
    let folder = repo.0.join(".git/objects/pack");
    let files = fs::read_dir(&folder)
        .expect("packs")
        .flatten()
        .map(|entry| entry.path());
    let broken = repo.0.join("broken");
    fs::create_dir_all(broken.join("objects/pack")).expect("a folder");
    let copies: Vec<PathBuf> = files
        .filter(|file| {
            file.extension()
                .is_some_and(|kind| kind == "idx" || kind == "pack")
        })
        .map(|file| {
            let copy = broken
                .join("objects/pack")
                .join(file.file_name().expect("a name"));
            fs::write(&copy, fs::read(&file).expect("a pack")).expect("write");
            copy
        })
        .collect();
    let mut dice = Dice(5);
    for file in &copies {
        let whole = fs::read(file).expect("a pack");
        for _ in 0..rounds() * 8 {
            let mut bytes = whole.clone();
            let at = dice.roll(bytes.len());
            bytes[at] = dice.roll(256) as u8;
            if dice.roll(4) == 0 {
                bytes.truncate(at);
            }
            fs::write(file, &bytes).expect("write");
            let store = Store::new(&broken);
            for (id, object) in names.iter().zip(&objects) {
                assert!(store.read(id).is_none_or(|read| read == *object));
            }
        }
        fs::write(file, &whole).expect("write");
    }
}

/// Why: with an entry for a whole folder, the hash of the top folder is the one in HEAD, and
/// the locked file below is not in the list. With an ignored folder, nothing else shows it.
#[test]
fn an_index_with_a_folder_for_its_files_is_left_to_git() {
    if !super::ON {
        return;
    }
    let repo = Repo::new();
    repo.write("src/a.ts", "LOCKED: a\n");
    repo.commit();
    let folder = git_text(&repo.0, &["rev-parse", "HEAD:src"]).expect("a folder");
    repo.write(".git/info/exclude", "src\n");
    for (mode, name) in [
        (0o040_000u32, "src"),
        (0o040_000, "src/"),
        (0o100_644, "src/"),
    ] {
        let mut index = b"DIRC\0\0\0\x02\0\0\0\x01".to_vec();
        index.extend([0; 24]);
        index.extend(mode.to_be_bytes());
        index.extend([0; 12]);
        index.extend(from_hex(&folder).expect("a name"));
        index.extend([0, name.len() as u8]);
        index.extend(name.as_bytes());
        index.extend(vec![0; 8 - (62 + name.len()) % 8]);
        index.extend([0; 20]);
        repo.write(".git/index", index);
        let listed = repo.listed();
        assert!(listed.is_none(), "{mode:o} {name}: {listed:?}");
    }
}

#[test]
fn long_paths_and_odd_names() {
    if !super::ON {
        return;
    }
    let repo = Repo::new();
    let deep = format!("{}a.ts", "a folder with a long name/".repeat(9));
    repo.write("b.ts", "LOCKED: b\n");
    repo.write(&deep, "LOCKED: a\n");
    if cfg!(windows) {
        assert!(repo.listed().is_none(), "a path that git may not open");
        repo.git(&["config", "core.longpaths", "true"]);
    }
    repo.same_as_git("long paths");
    // The real path of the repository lets lock make names that other programs cannot open.
    for odd in ["end./f.ts", "end /f.ts", "nul.txt", "COM1", "dot."] {
        repo.write(odd, "LOCKED: c\n");
        match cfg!(windows) {
            true => assert!(repo.listed().is_none(), "{odd}"),
            false => repo.same_as_git(odd),
        }
        let first = odd.split('/').next().expect("a name");
        let path = repo.0.join(first);
        let _ = fs::remove_dir_all(&path).or_else(|_| fs::remove_file(&path));
        assert!(repo.listed().is_some(), "{odd} is gone");
    }
    let other = Repo::new();
    let to = crate::paths::plain(&other.0.join(".git"));
    repo.write("inner/f.ts", "LOCKED: d\n");
    repo.write("inner/.git", format!("gitdir: {to}\n"));
    repo.same_as_git("a file that leads to another repository");
    repo.write("inner/.git", format!("gitdir:{to}\n"));
    assert!(
        repo.listed().is_none(),
        "git does not take this for a repository"
    );
}

#[test]
fn what_lock_does_not_know_is_left_to_git() {
    if !super::ON {
        return;
    }
    let repo = Repo::new();
    repo.write("a.ts", "LOCKED: a\n");
    repo.commit();
    assert!(repo.listed().is_some());
    for (key, value) in [
        ("core.worktree", ".."),
        ("core.excludesFile", "~someone/ignore"),
        ("core.ignorecase", "perhaps"),
        ("extensions.objectformat", "sha256"),
    ] {
        let file = repo.0.join(".git/config");
        let before = fs::read(&file).expect("config");
        let (section, name) = key.split_once('.').expect("a section");
        let more = format!("[{section}]\n\t{name} = {value}\n");
        fs::write(&file, [before.as_slice(), more.as_bytes()].concat()).expect("config");
        assert!(look(&repo.0, None).is_none(), "{key}");
        fs::write(&file, before).expect("config");
    }
    for pattern in ["a\\ b", "[[:digit:]]", "[]a]", "[a", "[a-a]", "a/[b/c]"] {
        repo.write(".gitignore", pattern);
        assert!(repo.listed().is_none(), "{pattern}");
    }
    repo.write(".gitignore", "*a".repeat(40));
    assert!(repo.listed().is_none(), "many stars");
    let _ = fs::remove_file(repo.0.join(".gitignore"));
    repo.write("empty/.git/note", "");
    assert!(
        repo.listed().is_none(),
        "a .git folder without a repository"
    );
    fs::remove_dir_all(repo.0.join("empty")).expect("delete");
    assert!(repo.listed().is_some());

    if !cfg!(windows) {
        return;
    }
    let away = Repo::new();
    away.write("f.ts", "LOCKED: f\n");
    let link = repo.0.join("link");
    let made = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(crate::paths::plain(&link).replace('/', "\\"))
        .arg(crate::paths::plain(&away.0).replace('/', "\\"))
        .output()
        .expect("mklink");
    assert!(made.status.success(), "{made:?}");
    assert!(repo.listed().is_none(), "a folder that is a junction");
    for pattern in ["link/\n", "link\n"] {
        repo.write(".gitignore", pattern);
        repo.same_as_git("an ignored junction");
    }
    fs::remove_dir(link).expect("remove the junction");
}

#[test]
fn patterns_match_like_gitignore_says() {
    for (pattern, path, is_folder, answer) in [
        ("a/**/b", "a/b", false, true),
        ("a/**/b", "a/x/y/b", false, true),
        ("a/**/b", "a/xb", false, false),
        ("a/**", "a/x/y", false, true),
        ("a/**", "a", true, false),
        ("a/*", "a/x/y", false, false),
        ("*.log", "x/y.log", false, true),
        ("/x", "a/x", false, false),
        ("x/", "x", false, false),
        ("a/b", "c/a/b", false, false),
    ] {
        assert_eq!(
            ignored(pattern, path, is_folder, false),
            Some(answer),
            "{pattern} {path}"
        );
    }
    let stars = format!("{}b", "*a".repeat(30));
    assert_eq!(ignored(&stars, &"a".repeat(200), false, true), Some(false));
}

/// A repository that `git` finds in a folder above is not the one that lock guards.
#[test]
fn a_folder_that_is_no_repository_is_left_to_git() {
    let dir: &Path = &std::env::temp_dir();
    assert!(look(dir, None).is_none());
}

/// An index with one file, as git writes it, with these flags and what follows the entries.
fn index_with(name: &str, flags: [u8; 2], more: Option<[u8; 2]>, after: &[u8]) -> Vec<u8> {
    let mut index = b"DIRC\0\0\0\x03\0\0\0\x01".to_vec();
    index.extend([0; 24]);
    index.extend(0o100_644u32.to_be_bytes());
    index.extend([0; 12]);
    index.extend([7; 20]);
    index.extend(flags);
    index.extend(more.unwrap_or_default().iter().take(2 * more.iter().len()));
    index.extend(name.as_bytes());
    index.extend(vec![0; 8 - (index.len() - 12) % 8]);
    index.extend(after);
    index.extend([0; 20]);
    index
}

/// Why: with each of these, git reads other entries than the ones that stand there.
#[test]
fn an_index_that_git_reads_in_another_way_is_left_to_git() {
    let repo = Repo::new();
    let file = repo.0.join("index");
    let read = |index: Vec<u8>| {
        fs::write(&file, index).expect("write");
        super::index::read(&file).map(|entries| entries.len())
    };
    assert_eq!(read(index_with("a.ts", [0, 4], None, b"")), Some(1));
    assert_eq!(
        read(index_with("a.ts", [0, 4], None, b"TREE\0\0\0\x06\0-1 0\n")),
        Some(1)
    );
    assert_eq!(
        read(index_with("a.ts", [0x40, 4], Some([0x60, 0]), b"")),
        Some(1)
    );
    for (why, index) in [
        ("a shorter name", index_with("a.ts", [0, 3], None, b"")),
        ("a longer name", index_with("a.ts", [0, 5], None, b"")),
        (
            "an unknown bit",
            index_with("a.ts", [0x40, 4], Some([0x80, 0]), b""),
        ),
        (
            "a low bit",
            index_with("a.ts", [0x40, 4], Some([0, 1]), b""),
        ),
        (
            "folders in an unknown form",
            index_with("a.ts", [0, 4], None, b"TREE\0\0\0\x01x"),
        ),
        (
            "where the entries end",
            index_with("a.ts", [0, 4], None, b"EOIE\0\0\0\0"),
        ),
        (
            "where each part starts",
            index_with("a.ts", [0, 4], None, b"IEOT\0\0\0\0"),
        ),
    ] {
        assert_eq!(read(index), None, "{why}");
    }
}

/// Writes a folder object with any content, also one that git does not write.
fn write_folder(repo: &Repo, content: &[u8]) -> String {
    let id = super::objects::tree_id(content).expect("a name");
    let name: String = id.iter().map(|byte| format!("{byte:02x}")).collect();
    let data = [format!("tree {}\0", content.len()).as_bytes(), content].concat();
    let path = format!(".git/objects/{}/{}", &name[..2], &name[2..]);
    repo.write(&path, miniz_oxide::deflate::compress_to_vec_zlib(&data, 6));
    name
}

/// Why: a command can write each of these. The commands of git read them in different ways, and
/// a folder with another mode once hid the locked file in it.
#[test]
fn a_folder_that_git_would_not_write_is_left_to_git() {
    if !super::ON {
        return;
    }
    let repo = Repo::new();
    repo.write("a.ts", "LOCKED: a\n");
    repo.write("src/a.ts", "LOCKED: a\n");
    repo.commit();
    let id = |name: &str| git_text(&repo.0, &["rev-parse", name]).expect("an object");
    let (file, folder) = (id("HEAD:a.ts"), id("HEAD:src"));
    // So that only the commit has them.
    fs::remove_file(repo.0.join("a.ts")).expect("delete");
    fs::remove_file(repo.0.join("src/a.ts")).expect("delete");
    let listed = |entries: &[(&str, &str, &str)]| {
        let mut content = Vec::new();
        for (mode, name, id) in entries {
            content.extend_from_slice(format!("{mode} {name}\0").as_bytes());
            content.extend(from_hex(id).expect("a name"));
        }
        let tree = write_folder(&repo, &content);
        let commit = git_text(&repo.0, &["commit-tree", &tree, "-m", "c"]).expect("a commit");
        look(&repo.0, Some(&commit)).map(|found| found.committed)
    };
    let both = Some(vec!["a.ts".to_string(), "src/a.ts".to_string()]);
    let plain = [("100644", "a.ts", &*file), ("40000", "src", &*folder)];
    assert_eq!(listed(&plain), both);
    for (why, entries) in [
        (
            "a mode",
            [("100644", "a.ts", &*file), ("40755", "src", &*folder)],
        ),
        (
            "a sign",
            [("+100644", "a.ts", &*file), ("40000", "src", &*folder)],
        ),
        (
            "the order",
            [("40000", "src", &*folder), ("100644", "a.ts", &*file)],
        ),
        (
            "a name twice",
            [("100644", "a.ts", &*file), ("100644", "a.ts", &*folder)],
        ),
        (
            "a file like a folder",
            [("100644", "src", &*file), ("40000", "src", &*folder)],
        ),
        (
            "a slash",
            [("100644", "a.ts", &*file), ("100644", "src/a.ts", &*file)],
        ),
        (
            "no name",
            [("100644", "", &*file), ("40000", "src", &*folder)],
        ),
    ] {
        assert_eq!(listed(&entries), None, "{why}");
    }
}

/// Why: a file in conflict is in the index twice, and a folder object can be made that has
/// both. git takes the first one as the committed file, and lock took the last.
#[test]
fn a_conflict_in_the_index_is_not_what_a_commit_holds() {
    if !super::ON {
        return;
    }
    let repo = Repo::new();
    repo.write("a.ts", "LOCKED: a\n");
    repo.commit();
    let blob = |text: &str| {
        let id =
            feed(&repo.0, &["hash-object", "-w", "--stdin"], text.to_string()).expect("a blob");
        String::from_utf8_lossy(&id).trim().to_string()
    };
    let (first, last) = (blob("x\n"), blob("LOCKED: a\n"));
    let mut content = Vec::new();
    for id in [&first, &last] {
        content.extend_from_slice(b"100644 a.ts\0");
        content.extend(from_hex(id).expect("a name"));
    }
    let tree = write_folder(&repo, &content);
    let commit = git_text(&repo.0, &["commit-tree", &tree, "-m", "c"]).expect("a commit");
    let entries = format!(
        "0 {:040}\ta.ts\n100644 {first} 1\ta.ts\n100644 {last} 3\ta.ts\n",
        0
    );
    feed(&repo.0, &["update-index", "--index-info"], entries).expect("a conflict");
    assert!(look(&repo.0, Some(&commit)).is_none());
    repo.same_as_git("a conflict");
}

/// Why: git reads an object without a look at its hash. With another file in the place of
/// the committed one, a changed lock looked like the committed text.
#[test]
fn a_forged_object_is_noticed_wherever_it_is() {
    if !super::ON {
        return;
    }
    let repo = Repo::new();
    repo.write("src/a.ts", "LOCKED: a\n");
    repo.commit();
    let commit = git_text(&repo.0, &["rev-parse", "HEAD"]).expect("a commit");
    let keeps = || {
        let found = look(&repo.0, Some(&commit)).expect("lock reads this itself");
        found.keeps(&["src/a.ts".to_string()])
    };
    assert!(keeps());
    let forged = miniz_oxide::deflate::compress_to_vec_zlib(b"blob 2\0c\n", 6);
    for name in ["HEAD:src/a.ts", "HEAD:src"] {
        let id = git_text(&repo.0, &["rev-parse", name]).expect("an object");
        let file = repo.0.join(".git/objects").join(&id[..2]).join(&id[2..]);
        let right = fs::read(&file).expect("an object");
        fs::remove_file(&file).expect("delete");
        assert!(!keeps(), "{name} is gone");
        fs::write(&file, &forged).expect("write");
        assert!(!keeps(), "{name} is another object");
        let read = View::Commit(commit.clone()).read(&repo.0, "src/a.ts");
        assert!(read.is_err(), "{name}: {read:?}");
        fs::remove_file(&file).expect("delete");
        fs::write(&file, right).expect("write");
        assert!(keeps());
    }
    repo.git(&["gc", "-q", "--prune=now"]);
    assert!(keeps());
    let id = git_text(&repo.0, &["rev-parse", "HEAD:src/a.ts"]).expect("an object");
    repo.write(&format!(".git/objects/{}/{}", &id[..2], &id[2..]), &forged);
    assert!(!keeps(), "a second copy that is another object");
    fs::remove_dir_all(repo.0.join(".git/objects").join(&id[..2])).expect("delete");
    assert!(keeps(), "one copy again");
    // Two names in the list of a pack that changed their places.
    let other = repo.0.join(".git/objects/pack/pack-1.idx");
    let mut list = [0xff, b't', b'O', b'c', 0, 0, 0, 2].to_vec();
    list.extend([0, 0, 0, 2].repeat(256));
    list.extend([[0; 19].as_slice(), &[2], &[0; 19], &[1]].concat());
    fs::write(&other, &list).expect("write");
    fs::write(other.with_extension("pack"), "").expect("write");
    assert!(keeps(), "the list is damaged where no object of HEAD is");
    list[8 + 1024..8 + 1024 + 40].copy_from_slice(&[[9; 20], [8; 20]].concat());
    let first = usize::from(from_hex(&id).expect("a name")[0]);
    for at in 0..256 {
        let count = if at < first { 0 } else { 2 };
        list[8 + at * 4 + 3] = count;
    }
    fs::write(&other, &list).expect("write");
    assert!(!keeps(), "a damaged list of the objects in a pack");
    fs::remove_file(&other).expect("delete");
    repo.write(".git/objects/info/alternates", "/another/place\n");
    assert!(!keeps(), "objects in another place");
}

/// Why: with a `commondir` file, git took its hooks from another folder than the one that
/// lock watched, and with a link for HEAD lock passed over a folder that git looks into.
#[test]
fn a_repository_that_git_reads_in_another_way_is_left_to_git() {
    if !super::ON {
        return;
    }
    let repo = Repo::new();
    repo.write("a.ts", "LOCKED: a\n");
    repo.commit();
    let other = Repo::new();
    let elsewhere = crate::paths::plain(&other.0.join(".git"));
    if knows_this_git() {
        assert_eq!(hooks(&repo.0).as_deref(), Some(".git/hooks"));
    }
    for text in [elsewhere.as_str(), ".", ""] {
        repo.write(".git/commondir", format!("{text}\n"));
        assert_eq!(hooks(&repo.0), None, "{text:?}");
        assert!(look(&repo.0, None).is_none(), "{text:?}");
    }
    fs::remove_file(repo.0.join(".git/commondir")).expect("delete");
    for head in [
        " ref: refs/heads/main\n",
        "\nref: refs/heads/main\n",
        "x\n",
        "",
    ] {
        repo.write(".git/HEAD", head);
        assert!(look(&repo.0, None).is_none(), "{head:?}");
    }
    repo.write(".git/HEAD", "ref: refs/heads/main\n");
    repo.git(&["init", "-q", "in"]);
    repo.write("in/new.ts", "LOCKED: b\n");
    repo.same_as_git("a repository inside");
    repo.write("in/.git/commondir", "\n");
    assert!(repo.listed().is_none(), "an empty commondir");
    fs::remove_file(repo.0.join("in/.git/commondir")).expect("delete");
    #[cfg(unix)]
    {
        repo.write("in/.git/named", "ref: refs/heads/main\n");
        fs::remove_file(repo.0.join("in/.git/HEAD")).expect("delete");
        std::os::unix::fs::symlink("named", repo.0.join("in/.git/HEAD")).expect("a link");
        assert!(repo.listed().is_none(), "a link for HEAD");
    }
}

/// Why: a command can set `core.ignorecase`, and then git looks into a folder `.GIT`.
#[test]
fn a_folder_that_only_looks_like_git_is_searched() {
    if !super::ON {
        return;
    }
    let repo = Repo::new();
    repo.write("in/.GIT/new.ts", "LOCKED: a\n");
    repo.git(&["config", "core.ignorecase", "false"]);
    assert!(repo.listed().is_none());
    repo.git(&["config", "core.ignorecase", "true"]);
    match repo.0.join("in/.git").exists() {
        true => assert!(repo.listed().is_none(), "the disk takes both for one name"),
        false => repo.same_as_git("without a difference between large and small letters"),
    }
}

/// Why: git reads `!src/a**/x.ts` as if there were a slash before the stars, so it keeps
/// files that lock took for ignored ones.
#[test]
fn stars_after_letters_are_left_to_git() {
    for pattern in ["src/a**", "!src/a**/x.ts", "/a**/b", "a/b***/c"] {
        assert_eq!(ignored(pattern, "src/ab/c/x.ts", false, false), None);
    }
    for pattern in ["a**", "src/**/x", "src/?a**/x", "/**", "/**/a", "**/a"] {
        assert!(ignored(pattern, "src/ab/c/x.ts", false, false).is_some());
    }
}

/// Why: git before 2.45 looks for another file than the one that the setting names.
#[test]
fn a_tab_in_a_path_is_left_to_git() {
    if !super::ON || !knows_this_git() {
        return;
    }
    let repo = Repo::new();
    for key in ["core.excludesFile", "core.hooksPath"] {
        repo.git(&["config", key, "~/a\tb"]);
        let settings = Settings::from_files(&repo.0).expect("lock reads this itself");
        match key {
            "core.hooksPath" => assert_eq!(settings.hooks_paths(), None),
            _ => assert_eq!(settings.excludes_file(), None),
        }
        repo.git(&["config", "--unset", key]);
    }
}

/// Why: a process that runs out of memory cannot refuse anything. In version 4, an entry of
/// 64 bytes can stand for a path of any length.
#[test]
fn a_small_index_cannot_stand_for_long_paths() {
    let repo = Repo::new();
    let file = repo.0.join("index");
    let entry = |less: u8, name: &str, length: usize| {
        let mut entry = vec![0; 24];
        entry.extend(0o100_644u32.to_be_bytes());
        entry.extend([0; 12]);
        entry.extend([7; 20]);
        entry.extend((length.min(0xfff) as u16).to_be_bytes());
        entry.push(less);
        entry.extend(name.as_bytes());
        entry.push(0);
        entry
    };
    let read = |entries: &[Vec<u8>]| {
        let mut index = b"DIRC\0\0\0\x04".to_vec();
        index.extend((entries.len() as u32).to_be_bytes());
        index.extend(entries.concat());
        index.extend([0; 20]);
        fs::write(&file, index).expect("write");
        super::index::read(&file).map(|entries| entries.len())
    };
    let long = "a".repeat(4_000);
    assert_eq!(
        read(&[entry(0, &long, 4_000), entry(1, "b", 4_000)]),
        Some(2)
    );
    assert_eq!(read(&[entry(0, &"a".repeat(5_000), 5_000)]), None);
    // 80,000 paths of 4 KB in a file of 6 MB.
    let numbered = |count: usize| -> Vec<Vec<u8>> {
        let first = entry(0, &format!("{}000000", "a".repeat(3_994)), 4_000);
        let others = (1..count).map(|n| entry(6, &format!("{n:06}"), 4_000));
        [first].into_iter().chain(others).collect()
    };
    assert_eq!(read(&numbered(100)), Some(100));
    assert_eq!(read(&numbered(80_000)), None);
}

#[test]
fn a_file_with_a_size_that_no_memory_holds_is_left_to_git() {
    if !super::ON || cfg!(windows) {
        return;
    }
    let repo = Repo::new();
    repo.write("a.ts", "LOCKED: a\n");
    repo.commit();
    for name in [".git/index", ".git/config"] {
        let path = repo.0.join(name);
        let before = fs::read(&path).expect("a file");
        let file = fs::File::options().write(true).open(&path).expect("open");
        file.set_len(1 << 40).expect("a size");
        assert!(look(&repo.0, None).is_none(), "{name}");
        drop(file);
        fs::write(&path, before).expect("write");
    }
    assert!(repo.listed().is_some());
}

/// Why: a file is read in parts, and a marker can start in one part and end in the next.
#[test]
fn a_marker_is_found_wherever_it_is_in_a_large_file() {
    if !super::ON {
        return;
    }
    let repo = Repo::new();
    repo.write("a.ts", "a\n");
    repo.commit();
    let marker = b"LOCKED: a\n";
    for size in [1 << 14, 1 << 16, 1 << 17, (1 << 20) + 17] {
        for at in (size - 12)..=size {
            let mut text = vec![b'x'; at];
            text.extend_from_slice(marker);
            repo.write("a.ts", &text);
            repo.write("b.png", &text);
            let found = look(&repo.0, None).expect("lock reads this itself");
            assert_eq!(found.worktree, ["a.ts", "b.png"], "{size} {at}");
            assert!(found.contents["a.ts"] == text, "{size} {at}");
            assert!(found.contents["b.png"] == text, "{size} {at}");
            text.truncate(at + 6);
            repo.write("a.ts", &text);
            repo.write("b.png", &text);
            let found = look(&repo.0, None).expect("lock reads this itself");
            assert!(found.worktree.is_empty(), "{size} {at}: a part of a marker");
        }
    }
    assert!(
        super::read(&repo.0.join("a.ts"), 1 << 20).is_err(),
        "too large"
    );
    for size in [
        0,
        1,
        (1 << 14) - 1,
        1 << 14,
        (1 << 14) + 1,
        1 << 16,
        1 << 20,
    ] {
        repo.write("a.ts", vec![b'y'; size]);
        let read = super::read(&repo.0.join("a.ts"), 1 << 20).expect("a file");
        assert!(
            read.len() == size && read.iter().all(|byte| *byte == b'y'),
            "{size}"
        );
    }
}

/// Why: lock does not hash a file that can hold no lock. A locked file must not pass for one
/// of those, whatever happens to its copy on disk or to the file next to it.
#[test]
fn a_lock_that_only_a_commit_has_is_found() {
    if !super::ON {
        return;
    }
    let locked = "// LOCKED: a START\nx\n// LOCKED: a END\n";
    let names = ["a.ts", "B.TS", "c.svg", "d.tar.md", ".e.yml", "f/.sh.py"];
    let repo = Repo::new();
    for name in names.iter().chain(&["g.png", "h"]) {
        repo.write(name, locked);
    }
    repo.commit();
    let head = head::head(&repo.0).expect("HEAD");
    for name in names {
        fs::remove_file(repo.0.join(name)).expect("delete");
    }
    let committed = || look(&repo.0, head.as_deref()).map(|found| found.committed);
    let mut all = names.map(String::from).to_vec();
    all.sort();
    assert_eq!(committed().as_ref(), Some(&all), "gone");
    // The same object is on disk under another name, where it is not watched twice.
    fs::copy(repo.0.join("g.png"), repo.0.join("copy.ts")).expect("copy");
    assert_eq!(committed().as_ref(), Some(&all), "elsewhere");
    for name in names {
        repo.write(name, "// nothing\n");
    }
    assert_eq!(committed(), Some(all), "another text");
}

/// Why: with several packs, git asks one list for all of them. It must lead to the object
/// that lock looked at, or lock is not sure what git reads.
#[test]
fn a_list_for_several_packs_is_read_as_git_reads_it() {
    if !super::ON {
        return;
    }
    let repo = Repo::new();
    for text in ["one", "two", "three"] {
        repo.write("src/a.ts", format!("LOCKED: {text}\n"));
        repo.write(&format!("{text}.ts"), text);
        repo.commit();
        repo.git(&["repack", "-q", "-d"]);
    }
    let head = head::head(&repo.0).expect("HEAD");
    let keeps = || {
        let found = look(&repo.0, head.as_deref()).expect("lock reads this itself");
        found.keeps(&[
            "src/a.ts".to_string(),
            "one.ts".to_string(),
            "C:/none".to_string(),
        ])
    };
    assert!(keeps(), "three packs");
    repo.git(&["multi-pack-index", "write"]);
    assert!(keeps(), "a list for all of them");
    let list = repo.0.join(".git/objects/pack/multi-pack-index");
    let whole = fs::read(&list).expect("the list");
    let writable = || {
        let _ = fs::remove_file(&list);
    };
    // Every place in it leads to another object.
    let number = |at: usize| u32::from_be_bytes(whole[at..at + 4].try_into().expect("four"));
    let parts = usize::from(whole[6]);
    let start = |name: &[u8]| {
        let part = (0..parts).map(|part| 12 + part * 12);
        let part = part.clone().find(|at| whole[*at..at + 4] == *name);
        number(part.expect("a part") + 8) as usize
    };
    let (places, fanout) = (start(b"OOFF"), start(b"OIDF"));
    let count = number(fanout + 255 * 4) as usize;
    let mut other = whole.clone();
    for at in 0..count {
        other[places + at * 8 + 7] ^= 1;
    }
    writable();
    fs::write(&list, &other).expect("write");
    assert!(!keeps(), "other places");
    let mut other = whole.clone();
    for at in 0..count {
        other[places + at * 8 + 3] = 9;
    }
    fs::write(&list, &other).expect("write");
    assert!(!keeps(), "a pack that is not in the list");
    // No single byte in it leads to a panic or to other content.
    let mut dice = Dice(11);
    for _ in 0..rounds() * 8 {
        let mut other = whole.clone();
        let at = dice.roll(other.len());
        other[at] ^= 1 + dice.roll(255) as u8;
        if dice.roll(4) == 0 {
            other.truncate(at);
        }
        fs::write(&list, &other).expect("write");
        let _ = keeps();
    }
    fs::write(&list, &whole).expect("write");
    assert!(keeps());
    let gone = fs::read_dir(repo.0.join(".git/objects/pack")).expect("packs");
    let gone = gone.flatten().map(|entry| entry.path());
    let gone = gone.filter(|path| path.extension().is_some_and(|kind| kind == "idx"));
    let mut left = 0;
    for index in gone.collect::<Vec<_>>() {
        let away = index.with_extension("away");
        fs::rename(&index, &away).expect("move");
        left += usize::from(
            look(&repo.0, head.as_deref())
                .is_some_and(|found| found.keeps(&["src/a.ts".to_string()])),
        );
        fs::rename(&away, &index).expect("move");
    }
    assert_eq!(left, 0, "a pack in the list is gone");
}

/// Why: git ends at a loose object with another size in it. Lock has to know that before a
/// command and not after it.
#[test]
fn an_object_that_git_reads_in_another_way_is_not_kept() {
    if !super::ON {
        return;
    }
    let repo = Repo::new();
    repo.write("a.ts", "LOCKED: a\n");
    repo.commit();
    let head = head::head(&repo.0).expect("HEAD");
    let keeps = || {
        let found = look(&repo.0, head.as_deref()).expect("lock reads this itself");
        found.keeps(&["a.ts".to_string()])
    };
    assert!(keeps());
    let id = git_text(&repo.0, &["rev-parse", "HEAD:a.ts"]).expect("an object");
    let file = repo.0.join(".git/objects").join(&id[..2]).join(&id[2..]);
    let whole = fs::read(&file).expect("an object");
    fs::remove_file(&file).expect("delete");
    let pack = |text: &str| miniz_oxide::deflate::compress_to_vec_zlib(text.as_bytes(), 6);
    for (why, bytes) in [
        ("a larger size", pack("blob 999\0LOCKED: a\n")),
        ("a size with a zero", pack("blob 010\0LOCKED: a\n")),
        ("a size with a sign", pack("blob +10\0LOCKED: a\n")),
        ("more behind it", [whole.as_slice(), b"more"].concat()),
        ("cut off", whole[..whole.len() - 1].to_vec()),
    ] {
        fs::write(&file, bytes).expect("write");
        assert!(!keeps(), "{why}");
        let git = View::Commit(head.clone().expect("a commit")).read(&repo.0, "a.ts");
        assert!(
            git.is_err() || why == "more behind it",
            "git reads one with {why}"
        );
    }
    fs::write(&file, &whole).expect("write");
    assert!(keeps());
}

/// Why: git ends at such a value. Lock must hear that before a command and not after it,
/// when it can no longer put a changed lock back.
#[test]
fn settings_that_git_refuses_are_left_to_git() {
    if !super::ON {
        return;
    }
    let repo = Repo::new();
    repo.write("a.ts", "LOCKED: a\n");
    let file = repo.0.join(".git/config");
    let before = fs::read_to_string(&file).expect("config");
    for (setting, known) in [
        (
            "[core]\n\tautocrlf = input\n\teditor = code --wait\n\teol = lf\n",
            true,
        ),
        (
            "[push]\n\tdefault = current\n[pull]\n\trebase = true\n[url \"b\"]\n\tinsteadOf = d\n",
            true,
        ),
        ("[a \"b\"]\n\tc = d\n", false),
        (
            "[pager]\n\tcolor = true\n\tlog = less\n[color]\n\tpager = no\n",
            true,
        ),
        ("[pager]\n\tcolor = maybe\n", false),
        ("[color]\n\tpager = maybe\n", false),
        ("[color]\n\tstatus = maybe\n", false),
        ("[sparse]\n\texpectFilesOutsideOfPatterns = maybe\n", false),
        ("[diff]\n\trenames = maybe\n", false),
        (
            "[diff]\n\talgorithm = patience\n[filter \"x\"]\n\trequired = true\n",
            true,
        ),
        ("[filter \"x\"]\n\trequired = maybe\n", false),
        ("[color]\n\tui = auto\n[index]\n\tversion = 4\n", true),
        ("[core]\n\tautocrlf = maybe\n", false),
        ("[core]\n\thooksPath\n", false),
        ("[core]\n\tlogallrefupdates = tr}e\n", false),
        ("[core]\n\tabbrev = 1\n", false),
        ("[submodule]\n\trecurse = maybe\n", false),
        ("[core]\n\tnobody-knows = this\n", false),
        ("[push]\n\tdefault = all\n", false),
        ("[diff \"x\"]\n\tbinary = maybe\n", false),
        ("[grep]\n\tlineNumber = maybe\n", false),
    ] {
        fs::write(&file, format!("{before}{setting}")).expect("write");
        assert_eq!(repo.listed().is_some(), known, "{setting}");
    }
}

/// Why: git ends at such a line, and then lock could not put a changed lock back.
#[test]
fn damaged_packed_refs_are_left_to_git() {
    if !super::ON {
        return;
    }
    let repo = Repo::new();
    repo.write("a.ts", "LOCKED: a\n");
    repo.commit();
    repo.git(&["tag", "-a", "-m", "t", "v1"]);
    repo.git(&["pack-refs", "--all"]);
    repo.same_as_git("packed refs");
    let file = repo.0.join(".git/packed-refs");
    let text = fs::read_to_string(&file).expect("refs");
    for damaged in [
        text.replacen("# pack", "# 7ack", 1),
        text.replacen("\n^", "\n^x", 1),
        format!("{text}rubbish\n"),
        text.trim_end().to_string(),
    ] {
        assert_ne!(damaged, text);
        fs::write(&file, &damaged).expect("write");
        let head = head::head(&repo.0).expect("HEAD");
        assert!(look(&repo.0, head.as_deref()).is_none(), "{damaged}");
    }
}

#[test]
fn an_index_with_a_damaged_part_is_left_to_git() {
    let repo = Repo::new();
    for name in ["a.ts", "src/b.ts", "src/deep/c.ts", "z/d.ts"] {
        repo.write(name, "x\n");
    }
    repo.commit();
    let file = repo.0.join(".git/index");
    let whole = fs::read(&file).expect("the index");
    let read = |bytes: &[u8]| {
        fs::write(&file, bytes).expect("write");
        super::index::read(&file).map(|entries| entries.len())
    };
    assert_eq!(read(&whole), Some(4));
    let at = memchr::memmem::find(&whole, b"TREE").expect("the part about folders");
    let change = |from: &[u8], to: &[u8]| {
        let place = at + memchr::memmem::find(&whole[at..], from).expect("this in it");
        let mut other = whole.clone();
        other[place..place + to.len()].copy_from_slice(to);
        other
    };
    assert_eq!(read(&change(b"z\0", b"z\n")), None, "a name without an end");
    assert_eq!(
        read(&change(b"4 2\n", b"4 3\n")),
        None,
        "more folders than there are"
    );
    assert_eq!(read(&change(b"4 2\n", b"4 1\n")), None, "fewer folders");
    assert_eq!(
        read(&change(b"4 2\n", b"x 2\n")),
        None,
        "a count that is no number"
    );
    let two_of_a_name = change(b"src\0", b"z\0\0\0");
    assert_eq!(read(&two_of_a_name), None);
    let monitor = |bits: u32, size: u32| {
        let mut part = [2u32.to_be_bytes().as_slice(), b"token\0"].concat();
        for number in [size, bits, 0, 0] {
            part.extend(number.to_be_bytes());
        }
        let end = whole.len() - 20;
        let mut other = whole[..end].to_vec();
        other.extend(b"FSMN");
        other.extend((part.len() as u32).to_be_bytes());
        other.extend(part);
        other.extend([0; 20]);
        other
    };
    assert_eq!(read(&monitor(4, 12)), Some(4));
    assert_eq!(read(&monitor(5, 12)), None, "more files than the index has");
    assert_eq!(read(&monitor(4, 13)), None, "another size");
}

#[test]
fn says_where_the_settings_are() {
    println!("lock knows this git: {}", knows_this_git());
}
