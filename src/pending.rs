//! Changes an agent proposed and the hook blocked, kept in the git directory until a
//! person reviews them with `lock approve`. A pending change grants nothing by itself.

use crate::regions::hash;
use crate::repo::git_dir;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Debug)]
pub struct Pending {
    pub file: PathBuf,
    pub path: String,
    pub id: String,
    pub before: Option<String>,
    pub after: Option<String>,
    pub before_text: String,
    pub after_text: String,
    /// Which agent and tool asked, in plain words, if the record says.
    pub asked_by: Option<String>,
    /// What the agent said the change is for.
    pub agent_says: Option<String>,
    /// When the agent asked, in seconds since 1970.
    pub at: Option<u64>,
}

/// While set, `save` writes nothing. `lock doctor` replays an edit to see whether it is
/// refused, and that must not leave a proposal behind.
static DRY_RUN: AtomicBool = AtomicBool::new(false);

pub fn dry_run(on: bool) {
    DRY_RUN.store(on, Ordering::SeqCst);
}

fn dir(root: &Path) -> PathBuf {
    git_dir(root).join("lock").join("pending")
}

fn key(path: &str, id: &str, after: Option<&str>) -> String {
    let key = hash(format!("{path}\n{id}\n{}", after.unwrap_or("removed")).as_bytes());
    format!("{}.json", &key[..16])
}

pub fn save(
    root: &Path,
    path: &str,
    id: &str,
    before: (Option<String>, &str),
    after: (Option<String>, &str),
    requester: (Option<&str>, Option<&str>),
) {
    if DRY_RUN.load(Ordering::SeqCst) {
        return;
    }
    let key = key(path, id, after.0.as_deref());
    let dir = dir(root);
    let record = json!({
        "path": path,
        "id": id,
        "before": before.0,
        "after": after.0,
        "beforeText": before.1,
        "afterText": after.1,
        "askedBy": requester.0,
        "agentSays": requester.1,
        "at": crate::repo::epoch_seconds(),
    });
    // A failure to save only means the person sees no proposal to review; the block stands.
    let file = dir.join(key);
    if fs::create_dir_all(&dir).is_ok() && fs::write(&file, format!("{record:#}\n")).is_ok() {
        crate::watch::keep_state(root, &file);
    }
}

/// Drops a proposal that a person approved some other way.
pub fn forget(root: &Path, path: &str, id: &str, after: Option<&str>) {
    let file = dir(root).join(key(path, id, after));
    if fs::remove_file(&file).is_ok() {
        crate::watch::keep_state(root, &file);
    }
}

pub fn list(root: &Path) -> Vec<Pending> {
    let Ok(entries) = fs::read_dir(dir(root)) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let value: Value = serde_json::from_slice(&fs::read(entry.path()).ok()?).ok()?;
            let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
            Some(Pending {
                file: entry.path(),
                path: text("path")?,
                id: text("id")?,
                before: text("before"),
                after: text("after"),
                before_text: text("beforeText").unwrap_or_default(),
                after_text: text("afterText").unwrap_or_default(),
                asked_by: text("askedBy"),
                agent_says: text("agentSays"),
                at: value.get("at").and_then(Value::as_u64),
            })
        })
        .collect()
}

/// A change to an agent's settings outside the repository that lock put back after a
/// command, kept so a person can apply it again with `lock approve`. Lock cannot tell
/// whether the command or the person made it while the command ran.
#[derive(Clone, Debug)]
pub struct Setting {
    pub file: PathBuf,
    /// The settings file, as an absolute path.
    pub path: String,
    /// The file as lock put it back, and as the change had it; `None` when absent.
    pub before: Option<String>,
    pub after: Option<String>,
    pub asked_by: Option<String>,
    pub at: Option<u64>,
}

fn settings_dir(root: &Path) -> PathBuf {
    git_dir(root).join("lock").join("settings")
}

pub fn save_setting(
    root: &Path,
    path: &str,
    before: Option<&[u8]>,
    after: Option<&[u8]>,
    requester: (Option<&str>, Option<&str>),
) {
    if DRY_RUN.load(Ordering::SeqCst) {
        return;
    }
    let text =
        |bytes: Option<&[u8]>| bytes.map(|bytes| String::from_utf8_lossy(bytes).into_owned());
    let record = json!({
        "path": path,
        "before": text(before),
        "after": text(after),
        "askedBy": requester.0,
        "at": crate::repo::epoch_seconds(),
    });
    let dir = settings_dir(root);
    let file = dir.join(format!("{}.json", &hash(path.as_bytes())[..16]));
    if fs::create_dir_all(&dir).is_ok() && fs::write(&file, format!("{record:#}\n")).is_ok() {
        crate::watch::keep_state(root, &file);
    }
}

pub fn settings(root: &Path) -> Vec<Setting> {
    let Ok(entries) = fs::read_dir(settings_dir(root)) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let value: Value = serde_json::from_slice(&fs::read(entry.path()).ok()?).ok()?;
            let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_string);
            Some(Setting {
                file: entry.path(),
                path: text("path")?,
                before: text("before"),
                after: text("after"),
                asked_by: text("askedBy"),
                at: value.get("at").and_then(Value::as_u64),
            })
        })
        .collect()
}

/// Drops a kept settings change, after a person applied it or it went stale.
pub fn forget_setting(root: &Path, setting: &Setting) {
    if fs::remove_file(&setting.file).is_ok() {
        crate::watch::keep_state(root, &setting.file);
    }
}
