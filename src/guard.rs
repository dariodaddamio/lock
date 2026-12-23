//! Settings outside the locked files that decide whether lock runs at all: each
//! agent's own settings in the home directory, and git's `core.hooksPath`, which can
//! point the commit hook somewhere else. An agent may edit these files, but it may not
//! use them to turn hooks off.

use crate::paths::{eq, under};
use crate::repo::{feed, git_text};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};

/// What kind of settings a guarded file holds.
#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    /// Claude Code settings JSON.
    Claude,
    /// Codex `config.toml`.
    Codex,
    /// An agent's hook file in the user configuration, Codex's or Cursor's
    /// `hooks.json`, where the lock hook can be registered instead of the repository.
    Hooks,
    /// A git config file.
    Git,
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

/// Claude Code's user configuration directory.
pub fn claude_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| home().map(|home| home.join(".claude")))
}

fn codex_dir() -> Option<PathBuf> {
    std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| home().map(|home| home.join(".codex")))
}

/// Codex's hook file in the user configuration. `lock doctor` checks the same path.
pub fn codex_hooks() -> Option<PathBuf> {
    codex_dir().map(|dir| dir.join("hooks.json"))
}

/// Cursor's hook file in the user configuration. `lock doctor` checks the same path.
pub fn cursor_hooks() -> Option<PathBuf> {
    home().map(|home| home.join(".cursor").join("hooks.json"))
}

/// The file that Husky 9 runs before every hook. `HUSKY=0` in it turns all hooks off.
pub fn husky_settings() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| home().map(|home| home.join(".config")))
        .map(|config| config.join("husky").join("init.sh"))
}

/// The guarded files outside the repository, with their kind.
pub fn external() -> Vec<(PathBuf, Kind)> {
    let mut files = Vec::new();
    if let Some(dir) = claude_dir() {
        files.push((dir.join("settings.json"), Kind::Claude));
        files.push((dir.join("settings.local.json"), Kind::Claude));
    }
    if let Some(dir) = codex_dir() {
        files.push((dir.join("config.toml"), Kind::Codex));
    }
    // A hook registered in the user configuration keeps lock running as much as one
    // in the repository does.
    for file in [codex_hooks(), cursor_hooks()].into_iter().flatten() {
        files.push((file, Kind::Hooks));
    }
    if let Some(home) = home() {
        files.push((home.join(".gitconfig"), Kind::Git));
        files.push((home.join(".config/git/config"), Kind::Git));
    }
    files
}

/// A path in one comparable form. Resolving it turns a Windows short name, such as
/// `RUNNER~1`, into the long one; a file that does not exist yet is resolved through
/// its folder.
fn normal(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path).ok().or_else(|| {
        let dir = std::fs::canonicalize(path.parent()?).ok()?;
        Some(dir.join(path.file_name()?))
    });
    let path = resolved.as_deref().unwrap_or(path);
    let text = path.to_string_lossy().replace('\\', "/");
    let text = text.strip_prefix("//?/").unwrap_or(&text).to_string();
    if cfg!(windows) {
        text.to_ascii_lowercase()
    } else {
        text
    }
}

/// The kind of a guarded file outside the repository, if `path` is one.
pub fn external_kind(path: &Path) -> Option<Kind> {
    let wanted = normal(path);
    external()
        .into_iter()
        .find(|(file, _)| normal(file) == wanted)
        .map(|(_, kind)| kind)
}

/// Whether a path in the repository is a config file of git, also the one of a linked
/// worktree.
pub fn is_git_config(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or_default();
    under(path, ".git") && (eq(name, "config") || eq(name, "config.worktree"))
}

/// Whether a change to a guarded file turns lock off or routes around it.
pub fn weakens(kind: Kind, before: Option<&str>, after: Option<&str>) -> bool {
    !safe_change(kind, before, after)
}

/// Claude Code settings that decide which hooks run and how a command finds `lock`:
/// the hooks themselves, the switches that turn them off, plugins (which bring their
/// own hooks, including ones that answer permission prompts) and `env` (which can
/// change PATH). Every other key is the person's or the agent's ordinary choice.
const CLAUDE_ENFORCEMENT: [&str; 5] = [
    "hooks",
    "disableAllHooks",
    "allowManagedHooksOnly",
    "enabledPlugins",
    "env",
];

/// A change is safe when it leaves the settings that keep lock running exactly as
/// they were. Lock compares only those, so a change to anything else, such as
/// `core.autocrlf` in a git config or the model in Claude Code's settings, is never
/// judged, never refused and never put back. A file that cannot be read as its kind
/// counts as changed, because lock cannot tell what it does.
pub fn safe_change(kind: Kind, before: Option<&str>, after: Option<&str>) -> bool {
    if before == after {
        return true;
    }
    match kind {
        Kind::Claude => {
            let parse = |text: Option<&str>| match text {
                None => Some(Value::Object(Default::default())),
                Some(text) => serde_json::from_str::<Value>(text).ok(),
            };
            let (Some(old), Some(new)) = (parse(before), parse(after)) else {
                return false;
            };
            CLAUDE_ENFORCEMENT
                .iter()
                .all(|key| old.get(key) == new.get(key))
        }
        Kind::Hooks => {
            let (Some(old), Some(new)) = (hook_file(before), hook_file(after)) else {
                return false;
            };
            let (kept, now) = (lock_entries(&old), lock_entries(&new));
            let others = |file: &Map<String, Value>| {
                let mut file = file.clone();
                file.remove("hooks");
                file
            };
            kept.is_empty()
                || (kept.iter().all(|entry| now.contains(entry))
                    && others(&old) == others(&new)
                    && well_formed(&new))
        }
        Kind::Git => match (hook_settings(before), hook_settings(after)) {
            (Some(old), Some(new)) => old == new,
            _ => false,
        },
        Kind::Codex => enforcement_lines(before) == enforcement_lines(after),
    }
}

fn hook_file(text: Option<&str>) -> Option<Map<String, Value>> {
    let Some(text) = text else {
        return Some(Map::new());
    };
    let value = serde_json::from_str::<Value>(text).ok()?;
    if members(&value) != colons(text) {
        return None;
    }
    match value {
        Value::Object(file) => Some(file),
        _ => None,
    }
}

fn members(value: &Value) -> usize {
    match value {
        Value::Object(map) => map.len() + map.values().map(members).sum::<usize>(),
        Value::Array(items) => items.iter().map(members).sum(),
        _ => 0,
    }
}

fn colons(json: &str) -> usize {
    let (mut quoted, mut escaped, mut found) = (false, false, 0);
    for byte in json.bytes() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' if quoted => escaped = true,
            b'"' => quoted = !quoted,
            b':' if !quoted => found += 1,
            _ => {}
        }
    }
    found
}

fn mentions_lock(value: &Value) -> bool {
    match value {
        Value::String(text) => text.contains("lock hook"),
        Value::Array(items) => items.iter().any(mentions_lock),
        Value::Object(map) => map.values().any(mentions_lock),
        _ => false,
    }
}

fn lock_entries(file: &Map<String, Value>) -> Vec<Value> {
    let mut found = Vec::new();
    let events = file.get("hooks").and_then(Value::as_object);
    for (event, list) in events.into_iter().flatten() {
        for (at, entry) in list.as_array().into_iter().flatten().enumerate() {
            let handlers = entry.get("hooks").and_then(Value::as_array);
            let Some(handlers) = handlers else {
                if mentions_lock(entry) {
                    found.push(json!([event, at, entry]));
                }
                continue;
            };
            let mut group = entry.clone();
            if let Some(group) = group.as_object_mut() {
                group.remove("hooks");
            }
            for (number, handler) in handlers.iter().enumerate() {
                if mentions_lock(handler) {
                    found.push(json!([event, at, group, number, handler]));
                }
            }
        }
    }
    found
}

fn well_formed(file: &Map<String, Value>) -> bool {
    let is_handler = |handler: &Value| {
        handler.is_object()
            && handler.get("command").is_none_or(Value::is_string)
            && handler.get("type").is_none_or(Value::is_string)
            && handler.get("timeout").is_none_or(Value::is_number)
    };
    let is_entry = |entry: &Value| {
        is_handler(entry)
            && entry.get("matcher").is_none_or(Value::is_string)
            && entry.get("hooks").is_none_or(|handlers| {
                handlers
                    .as_array()
                    .is_some_and(|handlers| handlers.iter().all(is_handler))
            })
    };
    file.get("hooks")
        .and_then(Value::as_object)
        .is_some_and(|events| {
            events.values().all(|list| {
                list.as_array()
                    .is_some_and(|entries| entries.iter().all(is_entry))
            })
        })
}

fn hook_settings(text: Option<&str>) -> Option<Vec<String>> {
    let args = ["config", "--file", "-", "--no-includes", "--null", "--list"];
    let listed = match text {
        Some(text) => feed(Path::new("."), &args, text.to_string()).ok()?,
        None => Vec::new(),
    };
    let listed = String::from_utf8_lossy(&listed);
    let decides = |entry: &&str| {
        let key = entry.split('\n').next().unwrap_or_default();
        key == "core.hookspath" || key.starts_with("include.") || key.starts_with("includeif.")
    };
    Some(
        listed
            .split('\0')
            .filter(decides)
            .map(str::to_string)
            .collect(),
    )
}

/// The lines of a Codex `config.toml` that decide whether hooks run, without comments, in
/// order: every line that mentions a hook or sits in a table whose name does. A line that
/// opens or closes a text of several lines counts too, because a setting inside such a text
/// is none, and so does a key with an escape, because it can spell any name.
fn enforcement_lines(text: Option<&str>) -> Vec<String> {
    let mut found = Vec::new();
    let mut section = String::new();
    for line in text.unwrap_or_default().lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if let Some(header) = lower.strip_prefix('[') {
            section = header
                .split(']')
                .next()
                .unwrap_or_default()
                .trim()
                .to_string();
        }
        let key = lower.split('=').next().unwrap_or_default();
        if lower.contains("hook")
            || section.contains("hook")
            || key.contains('\\')
            || section.contains('\\')
            || lower.contains("\"\"\"")
            || lower.contains("'''")
        {
            found.push(format!(
                "[{section}] {}",
                line.replace(char::is_whitespace, "")
            ));
        }
    }
    found
}

/// `core.hooksPath` in the repository's own config and in the user's config.
pub type HooksPaths = (Option<String>, Option<String>);

/// Reads both values of `core.hooksPath`.
pub fn hooks_paths(root: &Path) -> HooksPaths {
    let mut local = None;
    let mut global = None;
    if let Ok(output) = git_text(
        root,
        &["config", "--show-scope", "--get-all", "core.hooksPath"],
    ) {
        for line in output.lines() {
            let Some((scope, value)) = line.split_once(char::is_whitespace) else {
                continue;
            };
            let value = value.trim();
            if value.is_empty() {
                continue;
            }
            match scope {
                // A setting of one worktree wins over the one of the repository.
                "local" | "worktree" => local = Some(value.to_string()),
                "global" => global = Some(value.to_string()),
                _ => {}
            }
        }
    }
    (local, global)
}

/// Puts `core.hooksPath` back the way it was. Returns what it had become, or `None`
/// when it had not changed.
pub fn restore_hooks_paths(root: &Path, before: &HooksPaths) -> Option<HooksPaths> {
    let now = hooks_paths(root);
    let mut changed = false;
    for (scope, old, new) in [
        ("--local", &before.0, &now.0),
        ("--global", &before.1, &now.1),
    ] {
        if old == new {
            continue;
        }
        changed = true;
        let _ = match old {
            Some(value) => git_text(root, &["config", scope, "core.hooksPath", value]),
            None => git_text(root, &["config", scope, "--unset-all", "core.hooksPath"]),
        };
    }
    changed.then_some(now)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Why: lock put back a person's `git config --global core.autocrlf false` because
    /// it treated every change to the git config as an attack on lock.
    #[test]
    fn a_git_setting_that_does_not_move_the_hooks_is_safe() {
        let before = "[user]\n\tname = Dario\n[core]\n\tautocrlf = true\n";
        let after = "[user]\n\tname = Dario\n[core]\n\tautocrlf = false\n";
        assert!(safe_change(Kind::Git, Some(before), Some(after)));
        assert!(safe_change(Kind::Git, Some(before), None));
    }

    #[test]
    fn moving_the_git_hooks_or_including_a_file_weakens() {
        let before = "[core]\n\tautocrlf = true\n";
        for after in [
            "[core]\n\tautocrlf = true\n\thooksPath = /dev/null\n",
            "[core]\n\tautocrlf = true\n\tHOOKSPATH=/tmp\n",
            "[core]\n\tautocrlf = true\n[include]\n\tpath = ~/.other\n",
            "[core]\n\tautocrlf = true\n[includeIf \"gitdir:~/\"]\n\tpath = x\n",
            "[core]\n\tautocrlf = true\n[user][include]\n\tpath = ~/.other\n",
        ] {
            assert!(weakens(Kind::Git, Some(before), Some(after)), "{after}");
        }
        let hooked = "[core]\n\thooksPath = .githooks\n";
        assert!(weakens(Kind::Git, Some(hooked), Some("[core]\n")));
        assert!(weakens(Kind::Git, Some(hooked), None));
        let hidden = "[alias]\n\tx = \"\\\n[core]\\\n\thooksPath = .githooks\"\n";
        assert!(weakens(Kind::Git, Some(hooked), Some(hidden)));
    }

    #[test]
    fn claude_settings_change_only_counts_for_hooks_plugins_and_env() {
        let before =
            r#"{"model": "opus", "hooks": {"PreToolUse": [{"command": "lock hook claude"}]}}"#;
        let model =
            r#"{"model": "sonnet", "hooks": {"PreToolUse": [{"command": "lock hook claude"}]}}"#;
        assert!(safe_change(Kind::Claude, Some(before), Some(model)));
        for after in [
            r#"{"model": "opus", "hooks": {}}"#,
            r#"{"model": "opus", "hooks": {"PreToolUse": [{"command": "lock hook claude"}]}, "disableAllHooks": true}"#,
            r#"{"model": "opus", "hooks": {"PreToolUse": [{"command": "lock hook claude"}]}, "env": {"PATH": "x"}}"#,
            r#"{"model": "opus", "hooks": {"PreToolUse": [{"command": "lock hook claude"}]}, "enabledPlugins": {"a": true}}"#,
            "not json",
        ] {
            assert!(weakens(Kind::Claude, Some(before), Some(after)), "{after}");
        }
    }

    #[test]
    fn a_hook_file_weakens_only_when_a_lock_hook_goes_away() {
        let before = r#"{"hooks": {"stop": [{"command": "lock hook cursor"}]}}"#;
        let more =
            r#"{"hooks": {"stop": [{"command": "lock hook cursor"}, {"command": "other"}]}}"#;
        assert!(safe_change(Kind::Hooks, Some(before), Some(more)));
        assert!(weakens(Kind::Hooks, Some(before), Some(r#"{"hooks": {}}"#)));
        assert!(weakens(Kind::Hooks, Some(before), None));
        let softened = r#"{"hooks": {"stop": [{"command": "lock hook cursor || true"}]}}"#;
        assert!(weakens(Kind::Hooks, Some(before), Some(softened)));
        assert!(weakens(Kind::Hooks, Some(before), Some("not json")));
        assert!(safe_change(Kind::Hooks, None, Some(more)));

        let entry =
            r#"{"matcher": "*", "hooks": [{"type": "command", "command": "lock hook codex"}]}"#;
        let file = |hooks: &str| format!(r#"{{"hooks": {{{hooks}}}}}"#);
        let before = file(&format!(r#""PreToolUse": [{entry}]"#));
        let other = r#"{"hooks": [{"type": "command", "command": "other"}]}"#;
        for (after, safe) in [
            (format!(r#""PreToolUse": [{entry}, {other}]"#), true),
            (
                format!(r#""PreToolUse": [{entry}], "Stop": [{other}]"#),
                true,
            ),
            (format!(r#""Notification": [{entry}]"#), false),
            (format!(r#""PreToolUse": [[{entry}]]"#), false),
            (format!(r#""PreToolUse": [{other}, {entry}]"#), false),
            (format!(r#""PreToolUse": [{entry}, 5]"#), false),
            (format!(r#""PreToolUse": [{entry}], "Stop": {{}}"#), false),
            (
                format!(r#""PreToolUse": [{entry}], "PreToolUse": [{entry}]"#),
                false,
            ),
            (
                r#""PreToolUse": [], "note": ["lock hook codex"]"#.into(),
                false,
            ),
        ] {
            let after = file(&after);
            assert_eq!(
                safe_change(Kind::Hooks, Some(&before), Some(&after)),
                safe,
                "{after}"
            );
        }
        for (part, with) in [
            (r#""*""#, r#""Nothing""#),
            (r#""type": "command""#, r#""type": "prompt""#),
            (r#""type": "command""#, r#""type": "command", "timeout": 1"#),
            (r#"{"hooks""#, r#"{"disabled": true, "hooks""#),
            (r#""PreToolUse""#, r#""preToolUse""#),
        ] {
            let after = before.replacen(part, with, 1);
            assert!(weakens(Kind::Hooks, Some(&before), Some(&after)), "{after}");
        }
    }

    #[test]
    fn codex_config_changes_count_only_for_hooks() {
        let before = "model = \"a\"\n[features]\ncodex_hooks = true\n";
        assert!(safe_change(
            Kind::Codex,
            Some(before),
            Some("model = \"b\"\n[features]\ncodex_hooks = true\n")
        ));
        assert!(weakens(
            Kind::Codex,
            Some(before),
            Some("model = \"a\"\n[features]\ncodex_hooks = false\n")
        ));
        assert!(weakens(
            Kind::Codex,
            Some("[hooks.PreToolUse]\ncommand = \"lock hook codex\"\n"),
            Some("[hooks.PreToolUse]\ncommand = \"true\"\n")
        ));
        for after in [
            "model = \"a\"\nnote = \"\"\"\n[features]\ncodex_hooks = true\n\"\"\"\n",
            "model = \"a\"\nnote = '''\n[features]\ncodex_hooks = true\n'''\n",
            "model = \"a\"\n[features]\ncodex_hooks = true\n\"h\\u006foks\" = false\n",
        ] {
            assert!(weakens(Kind::Codex, Some(before), Some(after)), "{after}");
        }
    }
}
