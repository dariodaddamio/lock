//! The approval card: the one block of plain text that tells a person what a locked
//! change is. Every place that asks for an approval or reports a blocked change shows
//! it, with the same fields in the same order and the same words: the chat refusal,
//! Claude Code's permission prompt, Codex and Cursor, the report after a command, and
//! `lock approve`. It never shows fingerprints, record file names or other internals.

use crate::repo::WHOLE_FILE;
use std::sync::OnceLock;

/// One locked change. `before` and `after` are the locked text (a region with its
/// marker lines, or a whole file); `after` is `None` when the change removes it.
pub struct Change<'a> {
    pub path: &'a str,
    pub id: &'a str,
    pub before: &'a str,
    pub after: Option<&'a str>,
    /// What the file still holds without the lock, when `after` is `None` and the change
    /// takes only the lock away: the whole file, or the text of the region.
    pub stays: Option<&'a str>,
    /// The lines of the region in the file, counted from 1.
    pub lines: Option<(usize, usize)>,
    /// The note on the lock's START marker.
    pub note: Option<&'a str>,
    /// Which agent and tool asked for the change, in plain words.
    pub asked_by: Option<&'a str>,
    /// What the agent said the change is for, in its own words.
    pub agent_says: Option<&'a str>,
}

/// The id of a kept change to agent settings outside the repository; see
/// `pending::Setting`.
pub const SETTINGS: &str = "settings";

/// How many diff lines a card shows before it says how many more there are.
pub const CHAT_LINES: usize = 12;
pub const PROMPT_LINES: usize = 6;
const COMMAND_CHARS: usize = 100;
const LABEL: usize = 13;
const VALUE_WIDTH: usize = 64;

/// Who asked for the changes this process handles: set once, from the hook input.
static REQUESTER: OnceLock<(String, Option<String>)> = OnceLock::new();

pub fn set_requester(asked_by: String, agent_says: Option<String>) {
    let _ = REQUESTER.set((asked_by, agent_says));
}

pub fn requester() -> (Option<&'static str>, Option<&'static str>) {
    match REQUESTER.get() {
        Some((asked_by, says)) => (Some(asked_by.as_str()), says.as_deref()),
        None => (None, None),
    }
}

/// "Claude Code, Edit tool" or "Codex, shell command `npm run build`".
pub fn describe(host: &str, tool: &str, command: Option<&str>) -> String {
    match command {
        Some(command) => {
            let line = command.lines().next().unwrap_or_default().trim();
            let mut shown: String = line.chars().take(COMMAND_CHARS).collect();
            if shown.len() < line.len() || command.trim().lines().count() > 1 {
                shown.push_str(" ...");
            }
            format!("{host}, shell command `{shown}`")
        }
        None if tool.is_empty() => host.to_string(),
        None => format!("{host}, {tool} tool"),
    }
}

/// How a lock is named to a person: `"pricing-copy" (lines 12-14)` or `whole file`.
pub fn lock_name(id: &str, lines: Option<(usize, usize)>) -> String {
    if id == WHOLE_FILE {
        return "whole file".into();
    }
    if id == SETTINGS {
        return "agent settings outside this repository".into();
    }
    match lines {
        Some((first, last)) => format!("\"{id}\", lines {first}-{last}"),
        None => format!("\"{id}\""),
    }
}

/// The lines that differ, with the lines both versions share at the start and the
/// end left out. Locked regions are short, so one changed span says enough.
pub fn changed_lines(before: &str, after: Option<&str>) -> (Vec<String>, Vec<String>) {
    let old: Vec<&str> = before.lines().collect();
    let new: Vec<&str> = after.map(|text| text.lines().collect()).unwrap_or_default();
    let start = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let end = old[start..]
        .iter()
        .rev()
        .zip(new[start..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    (
        old[start..old.len() - end]
            .iter()
            .map(|line| line.to_string())
            .collect(),
        new[start..new.len() - end]
            .iter()
            .map(|line| line.to_string())
            .collect(),
    )
}

fn plural(count: usize, word: &str) -> String {
    if count == 1 {
        format!("1 {word}")
    } else {
        format!("{count} {word}s")
    }
}

fn counts(before: &str, after: &str) -> Option<String> {
    let (removed, added) = changed_lines(before, Some(after));
    match (removed.len(), added.len()) {
        (0, 0) => None,
        (r, a) if r == a => Some(format!("{} changed", plural(r, "line"))),
        (0, a) => Some(format!("{} added", plural(a, "line"))),
        (r, 0) => Some(format!("{} removed", plural(r, "line"))),
        (r, a) => Some(format!("{} removed, {a} added", plural(r, "line"))),
    }
}

/// "1 line changed", "2 lines added", "3 lines removed, 1 added".
pub fn summary(change: &Change) -> String {
    match (change.after, change.stays, change.id == WHOLE_FILE) {
        (Some(after), _, _) => {
            counts(change.before, after).unwrap_or_else(|| "only line endings change".into())
        }
        (None, Some(stays), true) => match counts(change.before, stays) {
            Some(counts) => format!("removes the lock and changes the file ({counts})"),
            None => "removes the lock; the file stays".into(),
        },
        (None, None, true) => "deletes the file".into(),
        (None, Some(_), false) => "removes the lock; the text inside it stays".into(),
        (None, None, false) => "removes the lock and the text inside it".into(),
    }
}

/// What a yes allows, in one sentence.
pub fn effect(change: &Change) -> &'static str {
    if change.id == SETTINGS {
        return "your version of this file is written back. Agents still cannot change its hook settings.";
    }
    match (change.id == WHOLE_FILE, change.after, change.stays) {
        (false, Some(_), _) => "this exact new text is allowed once. The lock stays on.",
        (true, Some(_), _) => "this exact new content is allowed once. The file stays locked.",
        (false, None, Some(_)) => "the lock is removed, and agents can change the text.",
        (true, None, Some(_)) => "the lock is removed, and agents can change the file.",
        (false, None, None) => "the lock and the text inside it are removed.",
        (true, None, None) => "the file is deleted.",
    }
}

/// One field of the card. A long value wraps between words, under the value, so the
/// card stays within 80 columns.
pub fn field(label: &str, value: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let value = visible(value);
    for word in value.split(' ') {
        match lines.last_mut() {
            Some(line) if line.len() + 1 + word.len() <= VALUE_WIDTH => {
                line.push(' ');
                line.push_str(word);
            }
            _ => lines.push(word.to_string()),
        }
    }
    let pad = " ".repeat(LABEL + 2);
    let mut text = format!(
        "  {label:<LABEL$}{}\n",
        lines.first().map_or("", String::as_str)
    );
    for line in lines.iter().skip(1) {
        text.push_str(&format!("{pad}{line}\n"));
    }
    text
}

/// The diff lines of a card, at most `limit`, each indented under the fields.
pub fn diff_lines(change: &Change, limit: usize) -> String {
    let after = change
        .after
        .or(change.stays.filter(|_| change.id == WHOLE_FILE));
    let (removed, added) = changed_lines(change.before, after);
    let lines: Vec<String> = removed
        .iter()
        .map(|line| format!("- {line}"))
        .chain(added.iter().map(|line| format!("+ {line}")))
        .collect();
    let mut text = String::new();
    let pad = " ".repeat(LABEL + 2);
    for line in lines.iter().take(limit) {
        text.push_str(&format!("{pad}{}\n", visible(line)));
    }
    if lines.len() > limit {
        text.push_str(&format!(
            "{pad}... {} not shown; `lock approve` shows all of it\n",
            plural(lines.len() - limit, "line")
        ));
    }
    text
}

/// The card's fields, without a title, each line indented by two spaces.
pub fn fields(change: &Change, limit: usize) -> String {
    let mut text = field("File", &shown_path(change.path));
    text.push_str(&field("Lock", &lock_name(change.id, change.lines)));
    if let Some(note) = change.note.filter(|note| !note.is_empty()) {
        text.push_str(&field("Note", note));
    }
    text.push_str(&field("Change", &summary(change)));
    if change.after.is_some() || (change.id == WHOLE_FILE && change.stays.is_some()) {
        text.push_str(&diff_lines(change, limit));
    }
    if let Some(asked_by) = change.asked_by {
        text.push_str(&field("Asked by", asked_by));
    }
    if let Some(says) = change.agent_says.filter(|says| !says.trim().is_empty()) {
        text.push_str(&field("Agent says", &format!("\"{}\"", says.trim())));
    }
    text.push_str(&field("If approved", effect(change)));
    text
}

/// Every card for a list of changes, numbered when there is more than one.
pub fn cards(changes: &[Change], limit: usize) -> String {
    let mut text = String::new();
    for (index, change) in changes.iter().enumerate() {
        if changes.len() > 1 {
            text.push_str(&format!("\n  Change {} of {}\n", index + 1, changes.len()));
        } else {
            text.push('\n');
        }
        text.push_str(&fields(change, limit));
    }
    text
}

/// Text as a terminal can show it without acting on it. Characters that move the cursor,
/// change colors or reorder a line would let a change look different from what it is.
pub fn visible(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let harmless = matches!(c, '\n' | '\t') || (c == '\r' && chars.peek() == Some(&'\n'));
        let reorders = matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
        if (c.is_control() && !harmless) || reorders {
            shown.extend(c.escape_unicode());
        } else {
            shown.push(c);
        }
    }
    shown
}

/// A path on one line.
pub fn shown_path(path: &str) -> String {
    visible(path).replace('\n', "\\n").replace('\t', "\\t")
}

/// One argument as a POSIX shell reads it, or `None` when it cannot be shown safely.
/// Without `posix` the shell is unknown, and only a plain word means the same in all.
fn quoted(word: &str, posix: bool) -> Option<String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_-./".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        return Some(word.to_string());
    }
    (posix && shown_path(word) == word).then(|| format!("'{}'", word.replace('\'', "'\\''")))
}

/// The `lock approve` command for some ids and paths, safe to paste, and what to print
/// after it: nothing, or the names that the command cannot carry.
pub fn approve_command(base: Option<&str>, targets: &[&str], posix: bool) -> (String, String) {
    let mut command = String::from("lock approve");
    let mut left_out = Vec::new();
    if let Some(base) = base {
        match quoted(base, posix) {
            Some(base) => command.push_str(&format!(" --base {base}")),
            None => {
                command.push_str(" --base <ref>");
                left_out.push(format!("  ref: {}", shown_path(base)));
            }
        }
    }
    match targets
        .iter()
        .map(|target| quoted(target, posix))
        .collect::<Option<Vec<_>>>()
    {
        Some(words) => {
            if targets.iter().any(|target| target.starts_with('-')) {
                command.push_str(" --");
            }
            for word in words {
                command.push_str(&format!(" {word}"));
            }
        }
        None => left_out.extend(
            targets
                .iter()
                .map(|target| format!("  change: {}", shown_path(target))),
        ),
    }
    if left_out.is_empty() {
        return (command, String::new());
    }
    let note = format!(
        "\nThese names are not in the command, because your shell could read them differently:\n{}",
        left_out.join("\n")
    );
    (command, note)
}

/// The id or path to pass to `lock approve` for one change.
pub fn approve_target<'a>(id: &'a str, path: &'a str) -> &'a str {
    if id == WHOLE_FILE { path } else { id }
}

#[cfg(test)]
#[path = "card_tests.rs"]
mod tests;
