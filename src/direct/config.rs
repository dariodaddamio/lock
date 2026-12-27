//! The git configuration, read from the files that git reads it from.

use super::read;
use crate::hook::common_dir;
use crate::repo::{git, git_dir};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// No settings file of a person is as large as this.
const LARGEST: u64 = 1 << 24;

#[derive(Debug, PartialEq)]
pub struct Setting {
    /// As git names it: `system`, `global`, `local`, `worktree`, or `command`.
    pub scope: String,
    /// The section and the name in lower case, with the subsection as written between them.
    pub key: String,
    /// `None` for a name without a value, which git reads as true.
    pub value: Option<String>,
}

/// Every setting that holds in a repository, in the order in which git reads them.
#[derive(Debug, PartialEq)]
pub struct Settings(Vec<Setting>);

/// Variables that agents and terminals set and that change nothing lock asks git about.
const HARMLESS: [&str; 14] = [
    "GIT_ASKPASS",
    "GIT_AUTHOR_DATE",
    "GIT_AUTHOR_EMAIL",
    "GIT_AUTHOR_NAME",
    "GIT_COMMITTER_DATE",
    "GIT_COMMITTER_EMAIL",
    "GIT_COMMITTER_NAME",
    "GIT_EDITOR",
    "GIT_MERGE_AUTOEDIT",
    "GIT_OPTIONAL_LOCKS",
    "GIT_PAGER",
    "GIT_SEQUENCE_EDITOR",
    "GIT_SSH_COMMAND",
    "GIT_TERMINAL_PROMPT",
];

/// Whether no variable changes where git looks for the repository or its settings.
pub(super) fn plain_environment() -> bool {
    std::env::vars_os().all(|(name, _)| {
        let name = name.to_string_lossy().to_ascii_uppercase();
        !name.starts_with("GIT_") || HARMLESS.contains(&name.as_str())
    })
}

impl Settings {
    /// `None` when git lists none from the repository itself: git ends well and leaves them
    /// out for a repository in a form that it does not work in.
    pub(super) fn from_git(root: &Path) -> Option<Settings> {
        let listed = git(root, &["config", "--show-scope", "--null", "--list"]).ok()?;
        let listed = String::from_utf8_lossy(&listed);
        let fields: Vec<&str> = listed.split('\0').collect();
        let settings = Settings(
            fields
                .as_chunks::<2>()
                .0
                .iter()
                .map(|[scope, entry]| {
                    let (key, value) = match entry.split_once('\n') {
                        Some((key, value)) => (key, Some(value.to_string())),
                        None => (*entry, None),
                    };
                    Setting {
                        scope: scope.to_string(),
                        key: key.to_string(),
                        value,
                    }
                })
                .collect(),
        );
        let has_own = settings.iter().any(|setting| setting.scope == "local");
        has_own.then_some(settings)
    }

    /// `None` when lock is not sure to read the same settings as git.
    pub fn from_files(root: &Path) -> Option<Settings> {
        if !super::ON || !plain_environment() {
            return None;
        }
        let git = git_dir(root);
        let mut found = Vec::new();
        let mut add = |file: PathBuf, scope: &str| -> Option<()> {
            match read(&file, LARGEST) {
                Ok(bytes) => found.extend(parse(&bytes, scope)?),
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(_) => return None,
            }
            Some(())
        };
        let (file, scope) = system_file()?;
        add(file, scope)?;
        let home = home()?;
        add(config_home(&home)?.join("git").join("config"), "global")?;
        add(home.join(".gitconfig"), "global")?;
        add(common_dir(&git).join("config"), "local")?;
        // git takes these from the repository only.
        let elsewhere = |one: &Setting| one.scope != "local" && one.key.starts_with("extensions.");
        if found.iter().any(elsewhere) {
            return None;
        }
        let settings = Settings(found);
        if !settings.is_true("extensions.worktreeconfig")? {
            return Some(settings);
        }
        let Settings(mut found) = settings;
        match read(&git.join("config.worktree"), LARGEST) {
            Ok(bytes) => found.extend(parse(&bytes, "worktree")?),
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => return None,
        }
        Some(Settings(found))
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Setting> {
        self.0.iter()
    }

    /// The value that wins. The outer `None` means that the setting is absent.
    pub(super) fn last(&self, key: &str) -> Option<Option<&str>> {
        self.iter()
            .rev()
            .find(|setting| setting.key == key)
            .map(|setting| setting.value.as_deref())
    }

    /// `None` for a value that lock does not know.
    pub(super) fn is_true(&self, key: &str) -> Option<bool> {
        match self.last(key) {
            None => Some(false),
            Some(None) => Some(true),
            Some(Some(value)) => truth(value),
        }
    }

    /// Whether git starts with these settings. It ends at a value that it does not know, and
    /// then the check after a command could not ask it anything. `false` means that lock is
    /// not sure, so it lets every name pass only in the sections that git does not read for
    /// what lock asks.
    pub(super) fn suit_git(&self) -> bool {
        const TEXTS: [&str; 9] = [
            "askpass",
            "attributesfile",
            "editor",
            "excludesfile",
            "fsmonitor",
            "gitproxy",
            "hookspath",
            "pager",
            "sshcommand",
        ];
        const UNREAD: [&str; 38] = [
            "alias",
            "author",
            "blame",
            "branch",
            "checkout",
            "clean",
            "clone",
            "commit",
            "committer",
            "credential",
            "delta",
            "difftool",
            "filter",
            "format",
            "gc",
            "ghq",
            "gpg",
            "gui",
            "help",
            "http",
            "hub",
            "i18n",
            "init",
            "interactive",
            "lfs",
            "log",
            "mailmap",
            "maintenance",
            "merge",
            "mergetool",
            "protocol",
            "pull",
            "rebase",
            "remote",
            "rerere",
            "tag",
            "url",
            "user",
        ];
        const SWITCHES: [&str; 17] = [
            "bare",
            "commitgraph",
            "filemode",
            "fscache",
            "ignorecase",
            "longpaths",
            "multipackindex",
            "precomposeunicode",
            "preloadindex",
            "protecthfs",
            "protectntfs",
            "quotepath",
            "sparsecheckout",
            "sparsecheckoutcone",
            "symlinks",
            "trustctime",
            "warnambiguousrefs",
        ];
        self.iter().all(|setting| {
            let Some(value) = &setting.value else {
                return false;
            };
            let value = value.to_ascii_lowercase();
            let one_of = |more: &[&str]| truth(&value).is_some() || more.contains(&value.as_str());
            let key = setting.key.as_str();
            let (section, name) = key.split_once('.').unwrap_or((key, ""));
            match (section, name) {
                ("core", name) if TEXTS.contains(&name) => true,
                ("core", name) if SWITCHES.contains(&name) => one_of(&[]),
                ("core", "repositoryformatversion") => true,
                ("core", "logallrefupdates") => one_of(&["always"]),
                ("core", "autocrlf") => one_of(&["input"]),
                ("core", "safecrlf") => one_of(&["warn"]),
                ("core", "eol") => ["lf", "crlf", "native"].contains(&value.as_str()),
                ("core", "checkstat") => ["default", "minimal"].contains(&value.as_str()),
                ("core", "hidedotfiles") => one_of(&["dotgitonly"]),
                ("core", "untrackedcache") => one_of(&["keep"]),
                ("index", "version") => ["2", "3", "4"].contains(&value.as_str()),
                ("push", "default") => {
                    ["nothing", "current", "upstream", "simple", "matching"].contains(&&*value)
                }
                ("branch", "autosetupmerge") => one_of(&["always", "inherit", "simple"]),
                ("branch", "autosetuprebase") => {
                    ["never", "local", "remote", "always"].contains(&&*value)
                }
                ("color", "ui") => one_of(&["always", "never", "auto"]),
                ("user", "useconfigonly")
                | ("submodule", "recurse")
                | ("index", "skiphash" | "sparse")
                | ("color", "pager")
                | ("pager", "color")
                | ("advice" | "feature" | "sparse", _) => one_of(&[]),
                ("submodule", name) => name.contains('.'),
                (
                    "color",
                    "advice" | "branch" | "diff" | "interactive" | "push" | "remote" | "showbranch"
                    | "status" | "transport",
                ) => one_of(&["always", "never", "auto"]),
                ("diff", "tool" | "guitool") => true,
                ("diff", "mnemonicprefix" | "noprefix") => one_of(&[]),
                ("diff", "renames") => one_of(&["copy", "copies"]),
                ("diff", "submodule") => ["short", "log", "diff"].contains(&value.as_str()),
                ("diff", "algorithm") => {
                    ["default", "myers", "minimal", "patience", "histogram"].contains(&&*value)
                }
                ("diff", "colormoved") => {
                    one_of(&["default", "plain", "blocks", "zebra", "dimmed-zebra"])
                }
                // How git tells the parts of a file apart. A search reads these too, and ends at
                // some of the other names.
                ("diff", name) => name.ends_with(".textconv") || name.ends_with(".command"),
                // Judged with the form of the repository.
                ("extensions", _) => true,
                ("safe", "directory") | ("pager", _) => true,
                ("filter", name) if name.ends_with(".required") => one_of(&[]),
                ("fetch", "negotiationalgorithm") => {
                    ["consecutive", "default", "noop", "skipping"].contains(&&*value)
                }
                ("fetch", "prune" | "prunetags" | "writecommitgraph") => one_of(&[]),
                ("push", "autosetupremote" | "followtags") => one_of(&[]),
                (section, _) => UNREAD.contains(&section),
            }
        })
    }

    /// `core.hooksPath` in this repository and for this user, as `guard::hooks_paths` tells it.
    pub fn hooks_paths(&self) -> Option<crate::guard::HooksPaths> {
        let (mut local, mut global) = (None, None);
        for setting in self.iter().filter(|one| one.key == "core.hookspath") {
            let value = known_blanks(setting.value.as_deref())?.to_string();
            match setting.scope.as_str() {
                _ if value.is_empty() => {}
                "local" | "worktree" => local = Some(value),
                "global" => global = Some(value),
                _ => {}
            }
        }
        Some((local, global))
    }

    /// The file with the ignore patterns of this user.
    pub(super) fn excludes_file(&self) -> Option<PathBuf> {
        let home = home()?;
        match self.last("core.excludesfile") {
            None => Some(config_home(&home)?.join("git").join("ignore")),
            Some(value) => {
                let value = known_blanks(value)?;
                match value.strip_prefix("~/") {
                    Some(rest) => Some(home.join(rest)),
                    None => Path::new(value).is_absolute().then(|| PathBuf::from(value)),
                }
            }
        }
    }
}

fn truth(value: &str) -> Option<bool> {
    match value.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" | "" => Some(false),
        _ => None,
    }
}

/// Versions of git before 2.45 read a tab in a value as a space.
fn known_blanks(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.contains('\t'))
}

/// The home folder as git on Windows finds it.
fn home() -> Option<PathBuf> {
    let folder = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let home = folder("HOME").or_else(|| {
        if !cfg!(windows) {
            return None;
        }
        let user = folder("USERPROFILE")?;
        // git prefers these two, so without HOME lock is only sure when all agree.
        match (folder("HOMEDRIVE"), folder("HOMEPATH")) {
            (None, _) | (_, None) => Some(user),
            (Some(drive), Some(path)) => {
                let mut joined = drive.into_os_string();
                joined.push(path);
                (Path::new(&joined) == user).then_some(user)
            }
        }
    })?;
    home.is_absolute().then_some(home)
}

/// `None` for a relative folder, which git looks for from the root of the repository.
fn config_home(home: &Path) -> Option<PathBuf> {
    match std::env::var_os("XDG_CONFIG_HOME").filter(|dir| !dir.is_empty()) {
        Some(dir) => Some(PathBuf::from(dir)).filter(|dir| dir.is_absolute()),
        None => Some(home.join(".config")),
    }
}

/// The settings file of Git for Windows, next to the git that a command would start. `None`
/// when git is installed in a way that lock does not know.
/// Whether lock knows where the git on this computer has its settings.
#[cfg(test)]
pub(super) fn knows_this_git() -> bool {
    system_file().is_some()
}

#[cfg(windows)]
fn system_file() -> Option<(PathBuf, &'static str)> {
    let program = std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join("git.exe"))
        .find(|file| file.is_file())?;
    // Windows looks next to the running program before it looks in PATH.
    if std::env::current_exe()
        .ok()?
        .with_file_name("git.exe")
        .exists()
    {
        return None;
    }
    let bin = program.parent()?;
    let parent = bin.parent()?;
    let named = |dir: &Path, names: &[&str]| {
        dir.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| names.iter().any(|known| name.eq_ignore_ascii_case(known)))
    };
    let install =
        if named(bin, &["bin"]) && named(parent, &["mingw64", "ucrt64", "clangarm64", "mingw32"]) {
            parent.parent()?
        } else if named(bin, &["cmd", "bin"]) {
            parent
        } else {
            return None;
        };
    let file = install.join("etc").join("gitconfig");
    // Older versions of git had one more file for the whole computer.
    let shared = std::env::var_os("ProgramData").map(|dir| Path::new(&dir).join("Git/config"));
    (file.is_file() && !shared.is_some_and(|shared| shared.exists())).then_some((file, "system"))
}

#[cfg(not(windows))]
fn system_file() -> Option<(PathBuf, &'static str)> {
    let folders = std::env::var_os("PATH")?;
    let mut programs = std::env::split_paths(&folders).map(|dir| dir.join("git"));
    let program = programs.find(|file| !file.is_absolute() || file.exists())?;
    let real = program.canonicalize().ok()?;
    if program == Path::new("/usr/bin/git") && cfg!(target_os = "macos") {
        return Some((file_of_apples_git()?, "unknown"));
    }
    if cfg!(target_os = "macos") {
        return ["/opt/homebrew", "/usr/local"]
            .into_iter()
            .find_map(|brew| {
                let brew = Path::new(brew);
                let is_from_brew = program == brew.join("bin/git")
                    && real.starts_with(brew.join("Cellar/git"))
                    && real.ends_with("bin/git");
                is_from_brew.then(|| (brew.join("etc/gitconfig"), "system"))
            });
    }
    let is_from_the_system =
        cfg!(target_os = "linux") && program.is_absolute() && real == Path::new("/usr/bin/git");
    is_from_the_system.then(|| ("/etc/gitconfig".into(), "system"))
}

#[cfg(not(windows))]
fn file_of_apples_git() -> Option<PathBuf> {
    const OTHER_TOOLS: [&str; 3] = ["DEVELOPER_DIR", "TOOLCHAINS", "SDKROOT"];
    let has_other_tools = OTHER_TOOLS
        .iter()
        .any(|name| std::env::var_os(name).is_some());
    if has_other_tools || Path::new("/etc/gitconfig").exists() {
        return None;
    }
    let tools = std::fs::read_link("/var/db/xcode_select_link").ok()?;
    let file = tools.join("usr/share/git-core/gitconfig");
    (tools.is_absolute() && tools.join("usr/bin/git").is_file() && file.is_file()).then_some(file)
}

/// The settings in one file, or `None` when it holds something that lock does not read, such
/// as an include.
fn parse(bytes: &[u8], scope: &str) -> Option<Vec<Setting>> {
    let text = std::str::from_utf8(bytes).ok()?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut section = String::new();
    let mut found = Vec::new();
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.contains(['\r', '\0']) {
            return None;
        }
        let line = line.trim_matches([' ', '\t']);
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if let Some(header) = line.strip_prefix('[') {
            section = parse_header(header)?;
            continue;
        }
        let end = line
            .find(|letter: char| !letter.is_ascii_alphanumeric() && letter != '-')
            .unwrap_or(line.len());
        let (name, rest) = line.split_at(end);
        if section.is_empty() || !name.starts_with(|first: char| first.is_ascii_alphabetic()) {
            return None;
        }
        let rest = rest.trim_start_matches([' ', '\t']);
        let value = match rest.strip_prefix('=') {
            Some(value) => Some(parse_value(value.trim_start_matches([' ', '\t']))?),
            None if rest.is_empty() => None,
            None => return None,
        };
        found.push(Setting {
            scope: scope.to_string(),
            key: format!("{section}.{}", name.to_ascii_lowercase()),
            value,
        });
    }
    Some(found)
}

fn parse_header(header: &str) -> Option<String> {
    let (inside, after) = match header.split_once('"') {
        None => {
            let (name, after) = header.split_once(']')?;
            (name.to_ascii_lowercase(), after)
        }
        Some((name, rest)) => {
            let (subsection, after) = rest.split_once('"')?;
            if subsection.contains('\\') || !name.ends_with([' ', '\t']) {
                return None;
            }
            let name = name.trim_end_matches([' ', '\t']).to_ascii_lowercase();
            (format!("{name}.{subsection}"), after.strip_prefix(']')?)
        }
    };
    let name = inside.split('.').next()?;
    let known = !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        // `[a.b]` is an old way to write a subsection.
        && (header.contains('"') || !inside.contains('.'))
        && !matches!(name, "include" | "includeif");
    let after = after.trim_matches([' ', '\t']);
    (known && (after.is_empty() || after.starts_with(['#', ';']))).then_some(inside)
}

fn parse_value(text: &str) -> Option<String> {
    let mut value = String::new();
    // The length without the blanks at the end that no quotes protect.
    let mut kept = 0;
    let mut quoted = false;
    let mut letters = text.chars();
    while let Some(letter) = letters.next() {
        match letter {
            '"' => {
                quoted = !quoted;
                continue;
            }
            '#' | ';' if !quoted => break,
            '\\' => value.push(match letters.next()? {
                'n' => '\n',
                't' => '\t',
                'b' => '\u{8}',
                same @ ('\\' | '"') => same,
                _ => return None,
            }),
            ' ' | '\t' if !quoted => {
                value.push(letter);
                continue;
            }
            _ => value.push(letter),
        }
        kept = value.len();
    }
    if quoted {
        return None;
    }
    value.truncate(kept);
    Some(value)
}
