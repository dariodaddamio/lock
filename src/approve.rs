//! `lock approve`: a person reviews each blocked or changed lock and records the
//! changes they accept. It refuses to run without an interactive terminal, so an
//! agent cannot approve its own change.
//!
//! The screen logic in `review` reads and writes through plain traits, so it runs in
//! tests without a terminal. Only `run`, which `require_person` guards, connects it to
//! the real keyboard.

use crate::card;
use crate::pending::{self, Pending};
use crate::regions::{decode, hash, regions};
use crate::repo::{
    APPROVALS, RECORD_VERSION, View, WHOLE_FILE, git_text, lock_state, parse_approval, split_from,
    utc_time, violations_against,
};
use serde_json::json;
use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;
use std::process::Command;

/// How wide the thin rules around a diff are. Plain ASCII works in every terminal.
const RULE: &str = "------------------------------------------------------------";
/// How many changes `all` lists before it says how many more there are.
const LISTED: usize = 15;
const SLUG_CHARS: usize = 40;

const WORKTREE: &str = "working tree";
const COMMITS: &str = "commits";

struct Candidate {
    path: String,
    id: String,
    before: Option<String>,
    after: Option<String>,
    before_text: String,
    after_text: String,
    stays: Option<String>,
    pending: Option<Pending>,
    /// A change to agent settings outside the repository that lock put back after a
    /// command; approving writes it back.
    setting: Option<pending::Setting>,
    /// Where the region sits in the file now, and the note on its START marker.
    lines: Option<(usize, usize)>,
    note: String,
    place: &'static str,
    /// The commit that made the change, when it is known.
    commit: Option<String>,
}

impl Candidate {
    fn card(&self) -> card::Change<'_> {
        card::Change {
            path: &self.path,
            id: &self.id,
            before: &self.before_text,
            after: self.after.as_ref().map(|_| self.after_text.as_str()),
            stays: self.stays.as_deref(),
            lines: self.lines,
            note: Some(&self.note),
            asked_by: self
                .pending
                .as_ref()
                .and_then(|item| item.asked_by.as_deref()),
            agent_says: self
                .pending
                .as_ref()
                .and_then(|item| item.agent_says.as_deref()),
        }
    }

    /// Who asked, in plain words. A change in the working tree has no agent behind it
    /// that lock knows of.
    fn asked_by(&self) -> String {
        if let Some(setting) = &self.setting {
            let when = setting
                .at
                .map(|at| format!(" {}", age(crate::repo::epoch_seconds().saturating_sub(at))))
                .unwrap_or_default();
            return format!(
                "unknown: it changed while {} ran{when}, and lock cannot tell whether you or the agent changed it",
                setting.asked_by.as_deref().unwrap_or("an agent command")
            );
        }
        match &self.pending {
            Some(item) => {
                let who = item.asked_by.as_deref().unwrap_or("an agent");
                match item.at {
                    Some(at) => format!(
                        "{who}, {}",
                        age(crate::repo::epoch_seconds().saturating_sub(at))
                    ),
                    None => who.to_string(),
                }
            }
            None => match &self.commit {
                Some(commit) => format!("no agent: the file changed in your commit {commit}"),
                None => format!("no agent: the file changed in your {}", self.place),
            },
        }
    }
}

/// How long ago something happened, in the words a person would use.
fn age(seconds: u64) -> String {
    match seconds {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..86400 => format!("{} h ago", seconds / 3600),
        _ => format!("{} days ago", seconds / 86400),
    }
}

/// The diff under a card: indented, without git's `@@` hunk lines, which mean nothing
/// to a person; a gap between two hunks shows as `...`.
fn indented(diff: &str) -> String {
    let mut text = String::new();
    let mut hunks = 0;
    for line in diff.lines() {
        if line.contains("@@ -") {
            hunks += 1;
            if hunks > 1 {
                text.push_str("    ...\n");
            }
            continue;
        }
        text.push_str(&format!("    {line}\n"));
    }
    text
}

/// The region's lines in the file as it is on disk now, and its marker note.
fn details(
    root: &Path,
    path: &str,
    id: &str,
    before_text: &str,
) -> (Option<(usize, usize)>, String) {
    if id == WHOLE_FILE {
        return (None, String::new());
    }
    let note = regions(path, before_text)
        .ok()
        .and_then(|found| found.into_iter().next())
        .map(|region| region.note)
        .unwrap_or_default();
    let lines = fs::read(root.join(path))
        .ok()
        .and_then(|bytes| regions(path, &decode(&bytes).0).ok())
        .and_then(|found| found.into_iter().find(|region| region.id == id))
        .map(|region| region.lines);
    (lines, note)
}

/// The lock's current state on disk, to tell whether a pending proposal still applies.
fn current(root: &Path, path: &str, id: &str) -> Option<String> {
    lock_state(path, id, &fs::read(root.join(path)).ok()?)
}

fn changed(
    root: &Path,
    view: &View,
    base: &str,
    reference: Option<&str>,
    found: &mut Vec<Candidate>,
) -> Result<(), String> {
    for problem in violations_against(root, view, base, reference)? {
        let after = problem.after.as_ref().and_then(|entry| entry.hash.clone());
        if found.iter().any(|seen| {
            seen.pending.is_none()
                && seen.path == problem.before.path
                && seen.id == problem.before.id
                && seen.before == problem.before.hash
                && seen.after == after
        }) {
            continue;
        }
        let (lines, note) = details(
            root,
            &problem.before.path,
            &problem.before.id,
            &problem.before.text,
        );
        found.push(Candidate {
            lines,
            note,
            path: problem.before.path.clone(),
            id: problem.before.id.clone(),
            before: problem.before.hash.clone(),
            after,
            before_text: problem.before.text.clone(),
            after_text: problem.after.map(|entry| entry.text).unwrap_or_default(),
            stays: problem.stays,
            pending: None,
            setting: None,
            place: match view {
                View::Worktree => WORKTREE,
                View::Index => "staged files",
                View::Commit(_) => COMMITS,
            },
            commit: problem.commit,
        });
    }
    Ok(())
}

fn candidates(root: &Path) -> Result<Vec<Candidate>, String> {
    let mut found = Vec::new();
    for item in pending::list(root) {
        if item
            .before
            .as_ref()
            .map(|_| hash(item.before_text.as_bytes()))
            != item.before
            || item
                .after
                .as_ref()
                .map(|_| hash(item.after_text.as_bytes()))
                != item.after
        {
            let _ = fs::remove_file(&item.file);
            continue;
        }
        if current(root, &item.path, &item.id) != item.before {
            // The lock moved on since the agent proposed this; the proposal is stale.
            let _ = fs::remove_file(&item.file);
            continue;
        }
        let (lines, note) = details(root, &item.path, &item.id, &item.before_text);
        found.push(Candidate {
            path: item.path.clone(),
            id: item.id.clone(),
            before: item.before.clone(),
            after: item.after.clone(),
            before_text: item.before_text.clone(),
            after_text: item.after_text.clone(),
            stays: item.stays.clone(),
            place: WORKTREE,
            pending: Some(item),
            setting: None,
            commit: None,
            lines,
            note,
        });
    }
    changed(root, &View::Worktree, "HEAD", None, &mut found)?;
    changed(root, &View::Index, "HEAD", None, &mut found)?;
    for setting in pending::settings(root) {
        let now = fs::read(&setting.path)
            .ok()
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
        if now != setting.before {
            // The file changed again since lock put it back; the kept change is stale.
            pending::forget_setting(root, &setting);
            continue;
        }
        found.push(Candidate {
            path: setting.path.clone(),
            id: card::SETTINGS.into(),
            before: setting.before.as_deref().map(|text| hash(text.as_bytes())),
            after: setting.after.as_deref().map(|text| hash(text.as_bytes())),
            before_text: setting.before.clone().unwrap_or_default(),
            after_text: setting.after.clone().unwrap_or_default(),
            stays: None,
            pending: None,
            lines: None,
            note: String::new(),
            place: WORKTREE,
            commit: None,
            setting: Some(setting),
        });
    }
    Ok(found)
}

/// Writes a kept settings change back, and takes it into every running snapshot so
/// the check after an agent command keeps it.
fn apply_setting(root: &Path, setting: &pending::Setting) -> Result<(), String> {
    match &setting.after {
        Some(text) => fs::write(&setting.path, text),
        None => fs::remove_file(&setting.path),
    }
    .map_err(|error| format!("could not write {}: {error}", setting.path))?;
    crate::watch::keep_setting(root, &setting.path);
    pending::forget_setting(root, setting);
    Ok(())
}

/// Colors only for a terminal that shows them: not when `NO_COLOR` is set to a value
/// (see no-color.org) and not with `TERM=dumb`.
fn wants_color(no_color: Option<&OsStr>, term: Option<&str>) -> bool {
    no_color.is_none_or(OsStr::is_empty) && term != Some("dumb")
}

/// The classic Windows console prints color codes as text, such as `←[31m`, unless the
/// program turns on their processing for its window. Returns whether colors will show.
#[cfg(windows)]
fn terminal_shows_color() -> bool {
    type Handle = *mut std::ffi::c_void;
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;
    unsafe extern "system" {
        fn GetStdHandle(which: u32) -> Handle;
        fn GetConsoleMode(console: Handle, mode: *mut u32) -> i32;
        fn SetConsoleMode(console: Handle, mode: u32) -> i32;
    }
    // SAFETY: these calls only read and set the mode flags of this process's own
    // output handle, and `mode` outlives the call that writes it.
    unsafe {
        let console = GetStdHandle(STD_OUTPUT_HANDLE);
        let mut mode = 0u32;
        GetConsoleMode(console, &mut mode) != 0
            && (mode & ENABLE_VIRTUAL_TERMINAL_PROCESSING != 0
                || SetConsoleMode(console, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0)
    }
}

#[cfg(not(windows))]
fn terminal_shows_color() -> bool {
    true
}

/// Added and removed lines in a diff. The file headers before the first hunk are not
/// counted.
fn count_lines(diff: &str) -> (usize, usize) {
    diff.lines()
        .skip_while(|line| !line.starts_with("@@"))
        .fold((0, 0), |(added, removed), line| {
            if line.starts_with('+') {
                (added + 1, removed)
            } else if line.starts_with('-') {
                (added, removed + 1)
            } else {
                (added, removed)
            }
        })
}

/// What a change looks like on the screen: line counts and the diff to print.
struct Diff {
    added: usize,
    removed: usize,
    shown: String,
}

/// What `review` needs from the outside world, so tests can stand in for git and the
/// approval records.
trait Review {
    fn diff(&self, change: &Candidate) -> Diff;
    /// Records the approval and returns the record's path.
    fn approve(&self, change: &Candidate) -> Result<String, String>;
}

struct Real<'a> {
    root: &'a Path,
    reason: &'a str,
    color: bool,
}

/// The hunks of `git diff` between two files. The header names the temporary files, so
/// only the hunks are kept. git exits with 1 whenever the files differ.
fn hunks(a: &Path, b: &Path, color: bool) -> String {
    let flag = if color {
        "--color=always"
    } else {
        "--color=never"
    };
    let Ok(output) = Command::new("git")
        .args(["diff", "--no-index", flag, "--"])
        .arg(a)
        .arg(b)
        .output()
    else {
        return String::new();
    };
    let text = String::from_utf8_lossy(&output.stdout);
    let mut kept = String::new();
    for line in text.lines().skip_while(|line| !line.contains("@@")) {
        kept.push_str(line);
        kept.push('\n');
    }
    kept
}

impl Review for Real<'_> {
    fn diff(&self, change: &Candidate) -> Diff {
        let dir = std::env::temp_dir().join(format!("lock-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        let (a, b) = (dir.join("before"), dir.join("after"));
        // Region text has no newline after its END marker; a whole file usually ends
        // with one already, and a second would show up as an added empty line.
        // Control characters show as text, so they cannot hide a part of the change.
        let line = |text: &str| {
            let text = &card::visible(text);
            if text.is_empty() || text.ends_with('\n') {
                text.to_string()
            } else {
                format!("{text}\n")
            }
        };
        let _ = fs::write(&a, line(&change.before_text));
        let _ = fs::write(
            &b,
            match (&change.after, &change.stays) {
                (Some(_), _) => line(&change.after_text),
                (None, Some(stays)) => line(stays),
                (None, None) => String::new(),
            },
        );
        let plain = hunks(&a, &b, false);
        let (added, removed) = count_lines(&plain);
        let shown = if self.color {
            hunks(&a, &b, true)
        } else {
            plain
        };
        let _ = fs::remove_dir_all(&dir);
        Diff {
            added,
            removed,
            shown,
        }
    }

    fn approve(&self, change: &Candidate) -> Result<String, String> {
        if let Some(setting) = &change.setting {
            apply_setting(self.root, setting)?;
            return Ok(String::new());
        }
        let file = record(
            self.root,
            &change.path,
            &change.id,
            change.before.as_deref(),
            change.after.as_deref(),
            self.reason,
        )?;
        if let Some(done) = &change.pending {
            let _ = fs::remove_file(&done.file);
        }
        Ok(file)
    }
}

fn fresh_id() -> String {
    use std::hash::{BuildHasher, RandomState};
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_nanos());
    let seed = [
        RandomState::new().hash_one(time),
        RandomState::new().hash_one(std::process::id()),
    ];
    hash(format!("{seed:?} {time} {}", std::process::id()).as_bytes())[..32].to_string()
}

/// Writes one approval record and returns its path from the repository root.
pub fn record(
    root: &Path,
    path: &str,
    id: &str,
    before: Option<&str>,
    after: Option<&str>,
    reason: &str,
) -> Result<String, String> {
    let name = git_text(root, &["config", "user.name"]).unwrap_or_default();
    let email = git_text(root, &["config", "user.email"]).unwrap_or_default();
    let approval = fresh_id();
    let record = json!({
        "version": RECORD_VERSION,
        "approval": approval,
        "lock": { "path": path, "id": id },
        "before": before,
        "after": after,
        "approvedBy": format!("{name} <{email}>"),
        "approvedAt": utc_time(),
        "reason": reason,
    });
    let slug: String = if id == WHOLE_FILE {
        path.replace(['/', '\\'], "-")
    } else {
        id.to_string()
    }
    .chars()
    .take(SLUG_CHARS)
    .collect();
    let file = format!(
        "{APPROVALS}/{slug}.{}.{}.update-lock-to-read.json",
        &hash(path.as_bytes())[..6],
        &approval[..12]
    );
    fs::create_dir_all(root.join(APPROVALS)).map_err(|error| error.to_string())?;
    let text = format!("{record:#}\n");
    let print = parse_approval(&file, text.as_bytes())?.print();
    fs::write(root.join(&file), text).map_err(|error| error.to_string())?;
    pending::remember_approval(root, &print)?;
    Ok(file)
}

/// Refuses to go on unless a person types into this terminal. Agents and CI run
/// commands without a keyboard.
pub fn require_person(command: &str) -> Result<(), String> {
    if !std::io::stdin().is_terminal()
        || !std::io::stdout().is_terminal()
        || std::env::var_os("CI").is_some()
    {
        return Err(format!(
            "{command} needs a person at an interactive terminal; it never runs in CI or from piped input"
        ));
    }
    Ok(())
}

/// What a person typed at the prompt. The lock's id is never part of an answer.
#[derive(Debug, PartialEq)]
enum Answer {
    Yes,
    All,
    Skip,
    Quit,
    Unknown,
}

fn parse_answer(typed: &str) -> Answer {
    match typed.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" | "approve" => Answer::Yes,
        "a" | "all" => Answer::All,
        "n" | "no" | "skip" | "" => Answer::Skip,
        "q" | "quit" => Answer::Quit,
        _ => Answer::Unknown,
    }
}

/// The second question for `a` lists every change it covers and needs a yes.
fn confirms_all(typed: &str) -> bool {
    matches!(typed.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

/// The card above one change's diff: which change, the file, the lock and its note,
/// how much changes, and who asked.
fn header(number: usize, total: usize, change: &Candidate) -> String {
    let card = change.card();
    let title = format!("---- Change {number} of {total} ");
    let mut text = format!(
        "{title}{}\n",
        "-".repeat(RULE.len().saturating_sub(title.len()))
    );
    text.push_str(&card::field("File", &card::shown_path(&change.path)));
    text.push_str(&card::field(
        "Lock",
        &card::lock_name(&change.id, change.lines),
    ));
    if !change.note.is_empty() {
        text.push_str(&card::field("Note", &change.note));
    }
    text.push_str(&card::field("Change", &card::summary(&card)));
    text.push_str(&card::field("Asked by", &change.asked_by()));
    if let Some(says) = card.agent_says.filter(|says| !says.trim().is_empty()) {
        text.push_str(&card::field("Agent says", &format!("\"{}\"", says.trim())));
    }
    text
}

/// The overview before the first change: how many there are and where they are from.
fn overview(items: &[Candidate]) -> String {
    let mut text = format!(
        "Lock: {} wait{} for your approval\n",
        if items.len() == 1 {
            "1 change".to_string()
        } else {
            format!("{} changes", items.len())
        },
        if items.len() == 1 { "s" } else { "" }
    );
    let width = items.iter().map(|item| item.path.len()).max().unwrap_or(0);
    let locks: Vec<String> = items
        .iter()
        .map(|item| card::lock_name(&item.id, None))
        .collect();
    let lock_width = locks.iter().map(String::len).max().unwrap_or(0);
    for (index, (item, lock)) in items.iter().zip(&locks).enumerate() {
        let from = match &item.pending {
            Some(pending) => pending.asked_by.as_deref().unwrap_or("an agent"),
            None => item.place,
        };
        text.push_str(&format!(
            "  {:>2}  {:<width$}  {:<lock_width$}  {from}\n",
            index + 1,
            card::shown_path(&item.path),
            lock
        ));
    }
    text
}

/// What a review did, for the closing summary.
#[derive(Default)]
struct Summary {
    approved: usize,
    skipped: usize,
    files: Vec<String>,
    committed: bool,
    /// An agent's blocked change was approved, so the agent can retry it.
    retry: bool,
}

impl Summary {
    fn text(&self) -> String {
        let mut text = format!(
            "Done: {} approved, {} skipped.",
            self.approved, self.skipped
        );
        if !self.files.is_empty() {
            text.push_str(&format!(
                "\n  Next: commit {}{} in {APPROVALS}/.",
                if self.committed {
                    ""
                } else {
                    "the change together with "
                },
                if self.files.len() == 1 {
                    "its new approval record".to_string()
                } else {
                    format!("the {} new approval records", self.files.len())
                }
            ));
        }
        if self.retry {
            text.push_str("\n  Then tell the agent to retry the same edit or command.");
        }
        if self.skipped > 0 {
            text.push_str("\n  Skipped changes stay locked.");
        }
        text
    }
}

fn ask(
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    prompt: &str,
) -> Result<Option<String>, String> {
    write!(out, "{prompt}").map_err(|error| error.to_string())?;
    out.flush().map_err(|error| error.to_string())?;
    let mut typed = String::new();
    let read = input
        .read_line(&mut typed)
        .map_err(|error| error.to_string())?;
    // Closed input must end the review, or the prompt would ask forever.
    Ok((read > 0).then_some(typed))
}

/// Shows each change and asks what to do with it. Every answer is read from `input`,
/// so the caller decides who is typing.
fn review(
    items: &[Candidate],
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    ui: &dyn Review,
) -> Result<Summary, String> {
    let mut summary = Summary {
        committed: items.iter().all(|item| item.place == COMMITS),
        ..Summary::default()
    };
    let total = items.len();
    write!(out, "{}", overview(items)).map_err(|error| error.to_string())?;
    let mut at = 0;
    while at < total {
        let change = &items[at];
        let remaining = total - at - 1;
        let diff = ui.diff(change);
        let shown = header(at + 1, total, change);
        writeln!(out, "\n{shown}").map_err(|error| error.to_string())?;
        if change.after.is_some() || diff.added + diff.removed > 0 {
            write!(out, "{}", indented(&diff.shown)).map_err(|error| error.to_string())?;
            writeln!(out).map_err(|error| error.to_string())?;
        }
        writeln!(
            out,
            "{}",
            card::field("If approved", card::effect(&change.card()))
        )
        .map_err(|error| error.to_string())?;
        let line = if remaining > 0 {
            "Approve this change?  [y] yes   [n] skip   [a] approve all remaining   [q] quit
> "
        } else {
            "Approve this change?  [y] yes   [n] skip   [q] quit
> "
        };
        let again = if remaining > 0 {
            "Not valid. Press y, n, a, or q, then Enter.
"
        } else {
            "Not valid. Press y, n, or q, then Enter.
"
        };
        let mut prompt = line.to_string();
        let answer = loop {
            let Some(typed) = ask(input, out, &prompt)? else {
                writeln!(out, "\nInput ended.").map_err(|error| error.to_string())?;
                break Answer::Quit;
            };
            match parse_answer(&typed) {
                Answer::All if remaining == 0 => prompt = format!("{again}{line}"),
                Answer::Unknown => prompt = format!("{again}{line}"),
                known => break known,
            }
        };
        match answer {
            Answer::Yes => {
                let file = ui.approve(change)?;
                if file.is_empty() {
                    writeln!(out, "Approved. Your version of the file is back.")
                } else {
                    writeln!(out, "Approved. The record is in {APPROVALS}/.")
                }
                .map_err(|error| error.to_string())?;
                summary.approved += 1;
                summary.retry |= change.pending.is_some();
                if !file.is_empty() {
                    summary.files.push(file);
                }
                at += 1;
            }
            Answer::All => {
                let count = total - at;
                writeln!(out, "\nThis approves {count} changes, this one included:")
                    .map_err(|error| error.to_string())?;
                for change in items[at..].iter().take(LISTED) {
                    writeln!(
                        out,
                        "  {} ({}, {})",
                        card::shown_path(&change.path),
                        card::lock_name(&change.id, None),
                        card::summary(&change.card())
                    )
                    .map_err(|error| error.to_string())?;
                }
                if count > LISTED {
                    writeln!(out, "  and {} more", count - LISTED)
                        .map_err(|error| error.to_string())?;
                }
                let confirm = format!("Approve all {count} remaining changes? [y/n]: ");
                let typed = ask(input, out, &confirm)?;
                if !typed.is_some_and(|typed| confirms_all(&typed)) {
                    writeln!(out, "Cancelled. Nothing was approved; back to this change.")
                        .map_err(|error| error.to_string())?;
                    continue;
                }
                for change in &items[at..] {
                    let file = ui.approve(change)?;
                    writeln!(out, "Approved {}.", card::shown_path(&change.path))
                        .map_err(|error| error.to_string())?;
                    summary.approved += 1;
                    summary.retry |= change.pending.is_some();
                    if !file.is_empty() {
                        summary.files.push(file);
                    }
                }
                at = total;
            }
            Answer::Skip => {
                writeln!(out, "Skipped. It stays locked.").map_err(|error| error.to_string())?;
                summary.skipped += 1;
                at += 1;
            }
            Answer::Quit | Answer::Unknown => {
                summary.skipped += total - at;
                at = total;
            }
        }
    }
    writeln!(out, "\n{}", summary.text()).map_err(|error| error.to_string())?;
    Ok(summary)
}

fn committed(root: &Path, reference: &str) -> Result<Vec<Candidate>, String> {
    let base = split_from(root, reference)?;
    let mut found = Vec::new();
    let head = View::Commit("HEAD".into());
    changed(root, &head, &base, Some(reference), &mut found)?;
    Ok(found)
}

/// With `base`, reviews the changes that are already committed since HEAD split off from
/// that ref, as `lock check --base` sees them. Without it, those that are not committed.
pub fn run(
    root: &Path,
    filters: &[String],
    reason: Option<&str>,
    base: Option<&str>,
) -> Result<i32, String> {
    require_person("lock approve")?;
    let removed = crate::watch::remove_finished(root)?;
    if removed > 0 {
        println!(
            "Lock removed {removed} leftover snapshot{} of agent calls that have ended.\n",
            if removed == 1 { "" } else { "s" }
        );
    }
    if crate::watch::agent_running(root) {
        // The check after that command undoes any approval made while it ran, because
        // an agent could fake a terminal. lock cannot tell the two apart.
        println!(
            "Note: an agent command is running in this repository.\n  Lock undoes approvals made while it runs, because it cannot tell them from\n  the agent's own. Approve after the agent's turn ends.\n"
        );
    }
    // Only records that HEAD does not have yet count, as in the hook and the commit check.
    let records = crate::repo::disk_approvals(root, None, false)?;
    let mut list = Vec::new();
    let offered = match base {
        Some(reference) => committed(root, reference)?,
        None => candidates(root)?,
    };
    for item in offered {
        let wanted = filters.is_empty() || filters.iter().any(|f| *f == item.id || *f == item.path);
        if wanted
            && !records.allow(
                &item.path,
                &item.id,
                item.before.as_deref(),
                item.after.as_deref(),
            )?
        {
            list.push(item);
        }
    }
    list.dedup_by(|a, b| {
        a.path == b.path && a.id == b.id && a.before == b.before && a.after == b.after
    });
    if list.is_empty() {
        println!(
            "Nothing to approve. Every lock matches {} or already has an approval.",
            base.unwrap_or("the last commit")
        );
        return Ok(0);
    }
    let ui = Real {
        root,
        reason: reason.unwrap_or_default(),
        color: wants_color(
            std::env::var_os("NO_COLOR").as_deref(),
            std::env::var("TERM").ok().as_deref(),
        ) && terminal_shows_color(),
    };
    let stdin = std::io::stdin();
    review(&list, &mut stdin.lock(), &mut std::io::stdout(), &ui)?;
    Ok(0)
}

#[cfg(test)]
#[path = "approve_tests.rs"]
mod tests;
