//! Approval in the chat. Claude Code can ask the person to confirm a tool call in its
//! own permission prompt, but the prompt does not show the hook's reason, so the first
//! attempt at a locked change is refused with a message in the chat, and the same edit
//! tried again opens the prompt. The hook asks only when that prompt reaches a person,
//! keeps a ticket for the call, and records the approval after the edit ran. The edit
//! runs only after the person chose yes, so a ticket that meets its edit on disk is a
//! person's approval.

use crate::regions::hash;
use crate::repo::{epoch_seconds, git_dir, lock_state};
use crate::{card, pending, watch};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};

/// One locked change in a tool call, as fingerprints before and after, with the
/// text and the details the approval card shows.
pub struct Ask {
    pub path: String,
    pub id: String,
    pub before: Option<String>,
    pub after: Option<String>,
    pub before_text: String,
    /// `None` when the change removes the locked text.
    pub after_text: Option<String>,
    /// What the file still holds when only the lock goes; see `card::Change`.
    pub stays: Option<String>,
    pub lines: Option<(usize, usize)>,
    pub note: String,
}

impl Ask {
    pub fn card<'a>(&'a self, requester: (Option<&'a str>, Option<&'a str>)) -> card::Change<'a> {
        let (asked_by, agent_says) = requester;
        card::Change {
            path: &self.path,
            id: &self.id,
            before: &self.before_text,
            after: self.after_text.as_deref(),
            stays: self.stays.as_deref(),
            lines: self.lines,
            note: Some(&self.note),
            asked_by,
            agent_says,
        }
    }
}

fn cards(asks: &[Ask], limit: usize) -> String {
    let changes: Vec<card::Change> = asks.iter().map(|ask| ask.card(card::requester())).collect();
    card::cards(&changes, limit)
}

/// The command that approves these changes, and what to print after the sentence with it.
fn approve(asks: &[Ask]) -> (String, String) {
    let mut targets: Vec<&str> = asks
        .iter()
        .map(|ask| card::approve_target(&ask.id, &ask.path))
        .collect();
    targets.dedup();
    card::approve_command(None, &targets, cfg!(unix))
}

/// What the agent and the person read after a command changed locked text and Lock put
/// it back.
pub fn put_back(asks: &[Ask], requester: (Option<&str>, Option<&str>)) -> String {
    let changes: Vec<card::Change> = asks.iter().map(|ask| ask.card(requester)).collect();
    let (command, names) = approve(asks);
    format!(
        "This command changed locked text, so Lock put it back. The command's other changes were kept.\n{}\nTo approve it, run `{command}` in your own terminal.{names}\n\n{AGENT}ask the user to approve it as above, then run the same command again. Do not work around the lock.",
        card::cards(&changes, card::CHAT_LINES)
    )
}

/// What every host shows when an edit meets a lock and no prompt can ask the person:
/// the card, how to approve it, and one line for the agent.
pub fn blocked(asks: &[Ask]) -> String {
    let (command, names) = approve(asks);
    format!(
        "Lock stopped this edit because it changes locked text. Nothing was written.\n{}\nTo approve it, run `{command}` in your own terminal.{names}\n\n{AGENT}ask the user to approve it as above, then retry the same edit. Do not work around the lock.",
        cards(asks, card::CHAT_LINES)
    )
}

/// Starts the line that only the agent needs. Cursor shows the person the text before it.
pub const AGENT: &str = "Agent: ";

/// Permission modes in which Claude Code shows a hook's question to the person. In
/// `bypassPermissions` the prompt is skipped and in `dontAsk` it is denied.
const PROMPTING: [&str; 2] = ["default", "acceptEdits"];
const STALE_SECONDS: u64 = 6 * 60 * 60;

fn tickets(root: &Path) -> PathBuf {
    git_dir(root).join("lock").join("asked")
}

fn refused(root: &Path) -> PathBuf {
    git_dir(root).join("lock").join("refused")
}

fn ticket(root: &Path, call: &str) -> PathBuf {
    tickets(root).join(format!("{}.json", &hash(call.as_bytes())[..16]))
}

/// Whether a question from the hook reaches a person. A `PermissionRequest` hook can
/// answer Claude Code's prompt by itself, so when one could see an edit, lock refuses
/// the edit instead of asking.
pub fn possible(root: &Path, payload: &Value) -> bool {
    let mode = payload.get("permission_mode").and_then(Value::as_str);
    mode.is_some_and(|mode| PROMPTING.contains(&mode)) && !answered_automatically(root)
}

fn managed_settings() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(r"C:\Program Files\ClaudeCode\managed-settings.json")
    } else if cfg!(target_os = "macos") {
        PathBuf::from("/Library/Application Support/ClaudeCode/managed-settings.json")
    } else {
        PathBuf::from("/etc/claude-code/managed-settings.json")
    }
}

fn answered_automatically(root: &Path) -> bool {
    let mut files = vec![
        root.join(".claude/settings.json"),
        root.join(".claude/settings.local.json"),
        managed_settings(),
    ];
    if let Some(dir) = crate::guard::claude_dir() {
        files.push(dir.join("settings.json"));
        files.push(dir.join("settings.local.json"));
        for install in installed_plugins(&dir) {
            json_files(&install, 4, &mut files);
        }
    }
    files.iter().any(|file| {
        crate::paths::read(file)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .is_some_and(|value| answers_edits(&value))
    })
}

fn installed_plugins(dir: &Path) -> Vec<PathBuf> {
    let Some(list) = crate::paths::read(dir.join("plugins/installed_plugins.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    else {
        return Vec::new();
    };
    list.get("plugins")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|plugins| plugins.values())
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(|install| install.get("installPath").and_then(Value::as_str))
        .map(PathBuf::from)
        .collect()
}

fn json_files(dir: &Path, depth: u8, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            if depth > 0 {
                json_files(&path, depth - 1, found);
            }
        } else if path.extension().is_some_and(|ext| ext == "json") {
            found.push(path);
        }
    }
}

/// Whether a settings or plugin file has a `PermissionRequest` hook that could match an
/// edit tool. A matcher that only names other tools is safe; anything else is not.
fn answers_edits(value: &Value) -> bool {
    match value {
        Value::Object(map) => map.iter().any(|(key, entry)| {
            if key == "PermissionRequest" {
                return entry.as_array().is_none_or(|list| {
                    list.iter().any(|hook| {
                        let matcher = hook.get("matcher").and_then(Value::as_str).unwrap_or("");
                        let named = !matcher.is_empty()
                            && matcher
                                .chars()
                                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '|');
                        !named
                            || matcher
                                .split('|')
                                .any(|tool| ["Edit", "MultiEdit", "Write"].contains(&tool))
                    })
                });
            }
            answers_edits(entry)
        }),
        Value::Array(list) => list.iter().any(answers_edits),
        _ => false,
    }
}

/// What the agent and the person read in the chat when an edit first meets a lock.
pub fn first_refusal(asks: &[Ask]) -> String {
    format!(
        "Lock stopped this edit because it changes locked text. Nothing was written.\n{}\n{AGENT}show this to the user and ask whether they want this exact change. If they say yes, retry the same edit, and Claude Code will ask them to approve it. Do not work around the lock.",
        cards(asks, card::CHAT_LINES)
    )
}

/// The reason that goes with the permission prompt.
pub fn question(asks: &[Ask]) -> String {
    format!(
        "Lock: this edit changes locked text.\n{}\nYes approves this exact change once and records it in .locks/approvals/. No keeps the locked text as it is.",
        cards(asks, card::PROMPT_LINES)
    )
}

/// Whether this session already tried the same locked change and was refused. The
/// first attempt leaves a mark and the second one uses it up, so each prompt follows
/// a refusal that the chat shows. Marks outlive the turn, because the agent usually
/// asks the user and waits for the answer.
pub fn retried(root: &Path, session: &str, asks: &[Ask]) -> Result<bool, String> {
    let mut key = session.to_string();
    for ask in asks {
        key.push_str(&format!(
            "\n{}\n{}\n{}\n{}",
            ask.path,
            ask.id,
            ask.before.as_deref().unwrap_or("-"),
            ask.after.as_deref().unwrap_or("-")
        ));
    }
    let mark = refused(root).join(format!("{}.json", &hash(key.as_bytes())[..16]));
    if fs::remove_file(&mark).is_ok() {
        watch::keep_state(root, &mark);
        return Ok(true);
    }
    fs::create_dir_all(refused(root)).map_err(|error| error.to_string())?;
    crate::paths::write(
        &mark,
        format!("{:#}\n", json!({ "created": epoch_seconds() })),
    )
    .map_err(|error| error.to_string())?;
    watch::keep_state(root, &mark);
    Ok(false)
}

pub fn save(root: &Path, session: &str, call: &str, asks: &[Ask]) -> Result<(), String> {
    let record = json!({
        "session": session,
        "created": epoch_seconds(),
        "asks": asks.iter().map(|ask| json!({
            "path": ask.path,
            "id": ask.id,
            "before": ask.before,
            "after": ask.after,
        })).collect::<Vec<_>>(),
    });
    fs::create_dir_all(tickets(root)).map_err(|error| error.to_string())?;
    let file = ticket(root, call);
    crate::paths::write(&file, format!("{record:#}\n")).map_err(|error| error.to_string())?;
    watch::keep_state(root, &file);
    Ok(())
}

/// A lock's state on disk, fingerprinted the way the hook fingerprints a proposal.
fn state(root: &Path, path: &str, id: &str) -> Option<String> {
    lock_state(path, id, &crate::paths::read(root.join(path)).ok()?)
}

/// After an edit ran: records each change that the person approved in the prompt. A
/// change that is not on disk as asked, because the edit failed or differs, records
/// nothing.
pub fn confirm(root: &Path, call: &str) -> Result<Option<String>, String> {
    let file = ticket(root, call);
    let Ok(bytes) = crate::paths::read(&file) else {
        return Ok(None);
    };
    let record: Value = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    let mut recorded = Vec::new();
    for ask in record
        .get("asks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let text = |key: &str| ask.get(key).and_then(Value::as_str);
        let (Some(path), Some(id)) = (text("path"), text("id")) else {
            continue;
        };
        let after = text("after");
        if state(root, path, id).as_deref() != after {
            continue;
        }
        // Record the approval before dropping the ticket. A parallel settle must not
        // see a gap where neither the open ticket nor a disk approval protects the edit.
        let saved = crate::approve::record(
            root,
            path,
            id,
            text("before"),
            after,
            "Approved in Claude Code.",
        )?;
        watch::keep(root, &saved);
        watch::keep_state(root, &pending::approval_notes(root));
        pending::forget(root, path, id, after);
        recorded.push(saved);
    }
    // Drop the ticket only after approvals are on disk (or none matched).
    let _ = fs::remove_file(&file);
    watch::keep_state(root, &file);
    if recorded.is_empty() {
        return Ok(None);
    }
    Ok(Some(format!(
        "Lock: the user approved this change in the permission prompt. Lock recorded the approval in .locks/approvals/ ({}). Commit it together with the change.",
        if recorded.len() == 1 {
            "1 new file".to_string()
        } else {
            format!("{} new files", recorded.len())
        }
    )))
}

/// Whether an open in-chat approval ticket expects this lock to end in `after`.
/// A parallel Read or other tool must not put the region back while that yes is still
/// landing, or the edit's own PostToolUse would find nothing to record.
pub fn expecting(root: &Path, path: &str, id: &str, after: Option<&str>) -> bool {
    let Ok(entries) = fs::read_dir(tickets(root)) else {
        return false;
    };
    for entry in entries.flatten() {
        let Ok(bytes) = crate::paths::read(entry.path()) else {
            continue;
        };
        let Ok(record) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        for ask in record
            .get("asks")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let text = |key: &str| ask.get(key).and_then(Value::as_str);
            if text("path") == Some(path) && text("id") == Some(id) && text("after") == after {
                return true;
            }
        }
    }
    false
}

/// Removes the tickets of a turn that ended, and stale tickets and marks. A ticket
/// whose prompt was answered with no never meets its edit.
pub fn prune(root: &Path, session: &str) {
    for (dir, by_session) in [(tickets(root), true), (refused(root), false)] {
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let record = crate::paths::read(entry.path())
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
            let field = |key: &str| record.as_ref().and_then(|value| value.get(key).cloned());
            let mine =
                by_session && field("session").as_ref().and_then(Value::as_str) == Some(session);
            let created = field("created")
                .as_ref()
                .and_then(Value::as_u64)
                .unwrap_or(0);
            if mine || epoch_seconds().saturating_sub(created) > STALE_SECONDS {
                let _ = fs::remove_file(entry.path());
                watch::keep_state(root, &entry.path());
            }
        }
    }
}

/// Removes every open ticket. lock does this when it cannot trust what a call did to
/// its state; a person whose prompt was open is asked again.
pub fn drop_tickets(root: &Path) {
    let _ = fs::remove_dir_all(tickets(root));
}
