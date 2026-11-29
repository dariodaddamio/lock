//! Settings outside the locked files that decide whether lock runs at all: each
//! agent's own settings in the home directory, and git's `core.hooksPath`, which can
//! point the commit hook somewhere else. An agent may edit these files, but it may not
//! use them to turn hooks off.

use crate::repo::git_text;
use serde_json::Value;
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

/// Whether a change to a guarded file turns lock off or routes around it.
pub fn weakens(kind: Kind, before: Option<&str>, after: Option<&str>) -> bool {
    !safe_change(kind, before, after)
}

/// Agent settings are safe to edit only when the change is confined to Claude's
/// ordinary permission choices. Hook execution, hook files, trust, and git
/// configuration are enforcement state, so they have no agent-safe edits.
pub fn safe_change(kind: Kind, before: Option<&str>, after: Option<&str>) -> bool {
    if before == after {
        return true;
    }
    match kind {
        Kind::Claude => {
            let old = before.and_then(|text| serde_json::from_str::<Value>(text).ok());
            let new = after.and_then(|text| serde_json::from_str::<Value>(text).ok());
            let (Some(mut old), Some(mut new)) = (old, new) else {
                return false;
            };
            let old_permissions = old.get("permissions").cloned();
            let new_permissions = new.get("permissions").cloned();
            if old_permissions == new_permissions {
                return false;
            }
            if let (Some(old), Some(new)) = (old.as_object_mut(), new.as_object_mut()) {
                old.remove("permissions");
                new.remove("permissions");
                old == new
            } else {
                false
            }
        }
        Kind::Codex | Kind::Hooks | Kind::Git => false,
    }
}

/// `core.hooksPath` in the repository's own config and in the user's config.
pub fn hooks_paths(root: &Path) -> (Option<String>, Option<String>) {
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
                "local" => local = Some(value.to_string()),
                "global" => global = Some(value.to_string()),
                _ => {}
            }
        }
    }
    (local, global)
}

/// Puts `core.hooksPath` back the way it was. Returns whether anything changed.
pub fn restore_hooks_paths(root: &Path, before: &(Option<String>, Option<String>)) -> bool {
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
    changed
}
