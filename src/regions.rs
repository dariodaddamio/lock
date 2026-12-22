//! Finding locked regions in one file.
//!
//! A region is a pair of marker lines, `LOCKED: <id> START` and `LOCKED: <id> END`,
//! each written as a comment in the syntax of the file. The marker must be the first
//! thing on its line. Markers inside fenced code blocks in Markdown are examples and
//! do not create a lock. A malformed pair is an error, so a broken lock fails closed.

use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Clone, Debug)]
pub struct Region {
    pub id: String,
    pub text: String,
    pub hash: String,
    /// The text after `START` on the marker line: a note for people about the lock.
    pub note: String,
    /// The lines of the START and END markers, counted from 1.
    pub lines: (usize, usize),
}

/// The comment openers a file type accepts for markers.
fn openers(path: &str) -> &'static [&'static str] {
    let ext = Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx" | "css" | "scss" | "less"
        | "rs" | "go" | "java" | "kt" | "kts" | "swift" | "c" | "h" | "cc" | "cpp" | "hpp"
        | "cs" | "php" | "scala" | "dart" | "groovy" | "zig" => &["{/*", "/*", "//"],
        "vue" | "svelte" | "astro" => &["<!--", "{/*", "/*", "//"],
        "py" | "rb" | "sh" | "bash" | "zsh" | "ps1" | "psm1" | "yaml" | "yml" | "toml" | "r"
        | "pl" | "ex" | "exs" | "nix" | "tf" | "hcl" => &["#"],
        "sql" | "lua" | "hs" | "elm" => &["--"],
        "md" | "markdown" | "html" | "htm" | "svg" | "xml" => &["<!--"],
        "mdx" => &["<!--", "{/*"],
        _ => &[],
    }
}

/// Whether a path can hold LOCKED markers at all.
pub fn supports_markers(path: &str) -> bool {
    !openers(path).is_empty()
}

fn is_markup(path: &str) -> bool {
    let openers = openers(path);
    openers.contains(&"<!--") && !openers.contains(&"//")
}

/// The note after `START` or `END` on a marker line, without the comment's closer.
fn note(line: &str) -> String {
    let mut note = line.trim();
    for closer in ["*/}", "*/", "-->"] {
        note = note.strip_suffix(closer).unwrap_or(note).trim_end();
    }
    note.to_string()
}

/// Parses one marker line into `(id, is_start)`.
fn marker(line: &str, openers: &[&str]) -> Option<(String, bool)> {
    let line = line.trim_start();
    let rest = openers
        .iter()
        .find_map(|opener| line.strip_prefix(opener))?;
    let rest = rest.trim_start().strip_prefix("LOCKED:")?.trim_start();
    let end = rest
        .find(|c: char| !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'))
        .unwrap_or(rest.len());
    if end == 0 {
        return None;
    }
    let (id, rest) = rest.split_at(end);
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let rest = rest.trim_start();
    let edge = |word: &str| {
        rest.strip_prefix(word)
            .is_some_and(|after| !after.starts_with(|c: char| c.is_alphanumeric() || c == '_'))
    };
    if edge("START") {
        Some((id.to_string(), true))
    } else if edge("END") {
        Some((id.to_string(), false))
    } else {
        None
    }
}

/// SHA-256 of the text with line endings normalized, so a checkout with CRLF and one
/// with LF agree.
pub fn hash(bytes: &[u8]) -> String {
    let digest = if bytes.contains(&0) {
        Sha256::digest(bytes)
    } else {
        let mut normalized = Vec::with_capacity(bytes.len());
        let mut index = 0;
        while index < bytes.len() {
            if bytes[index] == b'\r' && bytes.get(index + 1) == Some(&b'\n') {
                index += 1;
                continue;
            }
            normalized.push(bytes[index]);
            index += 1;
        }
        Sha256::digest(&normalized)
    };
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Every region in one file, in order.
/// File bytes as text without losing any byte. Valid UTF-8 is read as UTF-8. Anything
/// else is read one byte per character, so two different byte sequences never look
/// the same, and `encode` turns the text back into the same bytes. Returns whether
/// the bytes were read one per character.
pub fn decode(bytes: &[u8]) -> (String, bool) {
    // A UTF-8 BOM before a line-1 marker would otherwise hide START and orphan END.
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => (text.to_string(), false),
        Err(_) => (bytes.iter().map(|&byte| char::from(byte)).collect(), true),
    }
}

/// The bytes of text that `decode` produced.
pub fn encode(text: &str, bytewise: bool) -> Vec<u8> {
    if bytewise {
        text.chars().map(|c| c as u32 as u8).collect()
    } else {
        text.as_bytes().to_vec()
    }
}

fn markers(path: &str, rows: &[&str]) -> Vec<(usize, String, bool)> {
    let openers = openers(path);
    let markup = is_markup(path);
    let mut found = Vec::new();
    let mut fenced = false;
    for (index, row) in rows.iter().enumerate() {
        let row = row.strip_suffix('\r').unwrap_or(row);
        if markup {
            let trimmed = row.trim_start();
            if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
                fenced = !fenced;
            }
            if fenced {
                continue;
            }
        }
        if let Some((id, start)) = marker(row, openers) {
            found.push((index, id, start));
        }
    }
    found
}

/// Each region as its id and its first and last row, with rows split on `\n`.
fn spans(path: &str, rows: &[&str]) -> Result<Vec<(String, usize, usize)>, String> {
    let mut found: Vec<(String, usize, usize)> = Vec::new();
    let mut open: Option<(String, usize)> = None;
    for (index, id, start) in markers(path, rows) {
        if start {
            if let Some((outer, _)) = &open {
                return Err(format!("{path}: LOCKED {id} starts inside {outer}"));
            }
            if found.iter().any(|(seen, _, _)| *seen == id) {
                return Err(format!("{path}: LOCKED {id} appears twice"));
            }
            open = Some((id, index));
            continue;
        }
        match open.take() {
            Some((open_id, first)) if open_id == id => found.push((id, first, index)),
            _ => return Err(format!("{path}: LOCKED {id} END has no matching START")),
        }
    }
    if let Some((id, _)) = open {
        return Err(format!("{path}: LOCKED {id} has no END"));
    }
    Ok(found)
}

pub fn regions(path: &str, source: &str) -> Result<Vec<Region>, String> {
    if openers(path).is_empty() || !source.contains("LOCKED:") {
        return Ok(Vec::new());
    }
    let source = source.replace("\r\n", "\n");
    let rows: Vec<&str> = source.split('\n').collect();
    Ok(spans(path, &rows)?
        .into_iter()
        .map(|(id, first, last)| {
            let text = rows[first..=last].join(
                "
",
            );
            let hash = hash(text.as_bytes());
            let start = rows[first].trim_end_matches('\r');
            let after_start = start
                .find("START")
                .map_or("", |at| &start[at + "START".len()..]);
            Region {
                id,
                text,
                hash,
                note: note(after_start),
                lines: (first + 1, last + 1),
            }
        })
        .collect())
}

/// Copies the regions named in `ids` from `from` into `into`, byte for byte, and
/// leaves every other byte of `into` as it is, line endings included. Returns `None`
/// when that is not possible, such as when a marker is broken, a region is missing,
/// or the two versions are not decoded the same way; the caller then restores the
/// whole file.
pub fn splice(path: &str, from: &[u8], into: &[u8], ids: &[&str]) -> Option<Vec<u8>> {
    let (old, old_bytewise) = decode(from);
    let (new, new_bytewise) = decode(into);
    if old_bytewise != new_bytewise {
        return None;
    }
    let offsets = |text: &str| -> Vec<usize> {
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|(at, _)| at + 1));
        starts
    };
    let old_rows: Vec<&str> = old.split('\n').collect();
    let new_rows: Vec<&str> = new.split('\n').collect();
    let (old_spans, new_spans) = (spans(path, &old_rows).ok()?, spans(path, &new_rows).ok()?);
    let (old_at, new_at) = (offsets(&old), offsets(&new));
    // The byte range of rows first..=last, without the newline after the last row.
    let range = |at: &[usize], rows: &[&str], first: usize, last: usize| {
        (at[first], at[last] + rows[last].len())
    };
    let mut edits = Vec::new();
    for id in ids {
        let (_, first, last) = old_spans.iter().find(|(seen, _, _)| seen == id)?;
        let (_, to_first, to_last) = new_spans.iter().find(|(seen, _, _)| seen == id)?;
        let (from_start, from_end) = range(&old_at, &old_rows, *first, *last);
        let (to_start, to_end) = range(&new_at, &new_rows, *to_first, *to_last);
        edits.push((to_start, to_end, &old[from_start..from_end]));
    }
    edits.sort_by_key(|edit| std::cmp::Reverse(edit.0));
    let mut text = new.clone();
    for (start, end, replacement) in edits {
        text.replace_range(start..end, replacement);
    }
    Some(encode(&text, new_bytewise))
}

/// The text between a region's markers, when a file that lost the markers still has it.
/// A line that also occurs elsewhere proves nothing, so the new file must hold the text
/// as often as the old one did.
pub fn text_left(region: &str, old_file: &str, new_file: &str) -> Option<String> {
    let rows: Vec<&str> = region.lines().collect();
    let body = rows.get(1..rows.len().checked_sub(1)?)?;
    let times = |file: &str| {
        let lines: Vec<&str> = file.lines().collect();
        lines
            .windows(body.len().max(1))
            .filter(|window| body.is_empty() || *window == body)
            .count()
    };
    (times(new_file) >= times(old_file).max(1)).then(|| body.join("\n"))
}

fn guarded(path: &str, text: &str) -> Option<(usize, usize)> {
    let rows: Vec<&str> = text.split('\n').collect();
    let found = markers(path, &rows);
    let ((first, _, opens), (last, _, closed)) = (found.first()?, found.last()?);
    let offset = |row: usize| rows[..row].iter().map(|row| row.len() + 1).sum::<usize>();
    Some((
        if *opens { offset(*first) } else { 0 },
        if *closed {
            text.len()
        } else {
            offset(*last) + rows[*last].len()
        },
    ))
}

/// What becomes of a file with broken markers that changed; see `keep_guarded`.
pub enum Guarded {
    /// Nothing that may be locked changed.
    Unchanged,
    /// The new version with the text that may be locked put back.
    Restored(Vec<u8>),
    /// The two cannot be told apart, so the whole file has to go back.
    Unclear,
}

/// Compares two versions of a file whose markers were broken before the change. Which
/// lines are locked is unknown, so everything from the first marker to the last one
/// counts as locked, up to the end of the file when the last marker opens a region, and
/// from its start when the first one closes a region. The text outside that is free.
pub fn keep_guarded(path: &str, old: &[u8], new: &[u8]) -> Guarded {
    let ((old, old_bytewise), (new, new_bytewise)) = (decode(old), decode(new));
    let (Some((from, to)), Some((start, end))) = (guarded(path, &old), guarded(path, &new)) else {
        return Guarded::Unclear;
    };
    if old_bytewise != new_bytewise {
        return Guarded::Unclear;
    }
    let block = &old[from..to];
    if hash(block.as_bytes()) == hash(&new.as_bytes()[start..end]) {
        return Guarded::Unchanged;
    }
    let text = format!("{}{block}{}", &new[..start], &new[end..]);
    match guarded(path, &text) {
        Some((start, end)) if &text[start..end] == block => {
            Guarded::Restored(encode(&text, new_bytewise))
        }
        _ => Guarded::Unclear,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bom_before_line_one_marker_is_stripped() {
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend(b"/* LOCKED: bom START */\nconst x = 1;\n/* LOCKED: bom END */\n");
        let (text, bytewise) = decode(&bytes);
        assert!(!bytewise);
        let found = regions("src/app.ts", &text).expect("markers parse");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "bom");
    }

    #[test]
    fn unsupported_extension_finds_no_regions() {
        let source = "# LOCKED: none START\nx\n# LOCKED: none END\n";
        let found = regions("Dockerfile", source).expect("no markers");
        assert!(found.is_empty());
    }
}
