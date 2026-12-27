//! Ignore patterns, as gitignore(5) describes them. A file with a pattern that this code
//! does not fully know, such as one with a backslash, is left to git.

use std::collections::HashSet;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::Arc;

const LARGEST: u64 = 1 << 20;

#[derive(Debug, PartialEq)]
enum Part {
    Byte(u8),
    /// `?`: one byte.
    One,
    /// `[...]`: one byte in these ranges, or outside of them when `not` is set.
    Set {
        ranges: Vec<(u8, u8)>,
        not: bool,
    },
    /// `*`: any bytes in one name.
    Name,
    /// `**` at the end of a path: anything.
    Rest,
    /// `**/`: no folder, or any number of them.
    Folders,
}

struct Pattern {
    parts: Vec<Part>,
    /// It starts with `!`, so what it matches is not ignored.
    keeps: bool,
    only_folders: bool,
    /// It has no slash, so it is compared with the last name of a path.
    any_depth: bool,
}

/// The patterns of one file.
pub struct Patterns {
    /// How long the path of the folder is that they count from, with its slash.
    base: usize,
    list: Vec<Pattern>,
}

/// The patterns that hold in one folder, those of its own file first.
pub struct Rules {
    here: Patterns,
    above: Option<Arc<Rules>>,
}

impl Rules {
    pub fn new(here: Patterns, above: Option<Arc<Rules>>) -> Arc<Rules> {
        Arc::new(Rules { here, above })
    }

    /// Whether git ignores a path whose folder it does not ignore. The last pattern that
    /// matches decides, and a file in a deeper folder comes before one above it.
    pub fn ignores(&self, path: &[u8], is_folder: bool, fold: bool) -> bool {
        let mut rules = Some(self);
        while let Some(at) = rules {
            for pattern in at.here.list.iter().rev() {
                if pattern.matches(path, at.here.base, is_folder, fold) {
                    return !pattern.keeps;
                }
            }
            rules = at.above.as_deref();
        }
        false
    }
}

impl Patterns {
    /// The patterns in a file; none when there is no file. `None` when lock is not sure to
    /// read them like git.
    pub fn read(file: &Path, base: usize) -> Option<Patterns> {
        let none = Patterns {
            base,
            list: Vec::new(),
        };
        // git does not follow a link here, and says something about other odd cases.
        match fs::symlink_metadata(file) {
            Ok(found) if found.is_file() && found.len() < LARGEST => {}
            Err(error) if error.kind() == ErrorKind::NotFound => return Some(none),
            _ => return None,
        }
        Patterns::parse(&super::read(file, LARGEST).ok()?, base)
    }

    fn parse(bytes: &[u8], base: usize) -> Option<Patterns> {
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        let mut list = Vec::new();
        for line in bytes.split(|byte| *byte == b'\n') {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if line.is_empty() || line[0] == b'#' {
                continue;
            }
            // Each star can take some of the stack for each file.
            let stars = memchr::memchr_iter(b'*', line).count();
            if line.contains(&b'\\') || line.contains(&0) || stars > 32 || line.len() > 4_096 {
                return None;
            }
            let end = line.iter().rposition(|byte| *byte != b' ');
            let line = &line[..end.map_or(0, |end| end + 1)];
            let (keeps, line) = match line.strip_prefix(b"!") {
                Some(line) => (true, line),
                None => (false, line),
            };
            let (only_folders, line) = match line.strip_suffix(b"/") {
                Some(line) => (true, line),
                None => (false, line),
            };
            if line.is_empty() {
                continue;
            }
            let any_depth = !line.contains(&b'/');
            // git compares the letters before the first wildcard apart from the rest, and so
            // it takes `a**` for `a` and any number of folders, but `?a**` for one name.
            let plain = line.iter().position(|byte| b"*?[".contains(byte));
            if !any_depth
                && let Some(at) = plain
                && at > 0
                && line[at - 1] != b'/'
                && line[at..].starts_with(b"**")
            {
                return None;
            }
            list.push(Pattern {
                parts: parts(line.strip_prefix(b"/").unwrap_or(line), any_depth)?,
                keeps,
                only_folders,
                any_depth,
            });
        }
        Some(Patterns { base, list })
    }
}

fn parts(pattern: &[u8], any_depth: bool) -> Option<Vec<Part>> {
    let mut parts = Vec::new();
    let mut at = 0;
    while at < pattern.len() {
        match pattern[at] {
            b'?' => parts.push(Part::One),
            b'*' => {
                let start = at;
                while pattern.get(at + 1) == Some(&b'*') {
                    at += 1;
                }
                let whole = at > start && !any_depth && (start == 0 || pattern[start - 1] == b'/');
                match pattern.get(at + 1) {
                    None if whole => parts.push(Part::Rest),
                    Some(b'/') if whole => {
                        parts.push(Part::Folders);
                        at += 1;
                    }
                    _ => parts.push(Part::Name),
                }
            }
            b'[' => {
                let not = matches!(pattern.get(at + 1), Some(b'!' | b'^'));
                let from = at + 1 + usize::from(not);
                let end = from + memchr::memchr(b']', pattern.get(from..)?)?;
                let inside = &pattern[from..end];
                // `[]a]`, `[[:digit:]]` and a slash inside have rules of their own.
                if inside.is_empty() || inside.contains(&b'[') || inside.contains(&b'/') {
                    return None;
                }
                parts.push(Part::Set {
                    ranges: ranges(inside)?,
                    not,
                });
                at = end;
            }
            byte => parts.push(Part::Byte(byte)),
        }
        at += 1;
    }
    Some(parts)
}

fn ranges(inside: &[u8]) -> Option<Vec<(u8, u8)>> {
    let mut found = Vec::new();
    let mut at = 0;
    while at < inside.len() {
        match inside[at..] {
            // A range of one letter would look like that letter below.
            [from, b'-', to, ..] if from == to => return None,
            [from, b'-', to, ..] => {
                // git looks at the first byte also on its own.
                found.push((from, from));
                found.push((from, to));
                at += 3;
            }
            _ => {
                found.push((inside[at], inside[at]));
                at += 1;
            }
        }
    }
    Some(found)
}

impl Pattern {
    fn matches(&self, path: &[u8], base: usize, is_folder: bool, fold: bool) -> bool {
        if self.only_folders && !is_folder {
            return false;
        }
        let text = if self.any_depth {
            &path[memchr::memrchr(b'/', path).map_or(0, |slash| slash + 1)..]
        } else {
            &path[base..]
        };
        // Most patterns start with letters, and most paths do not start with the same.
        if let (Some(Part::Byte(first)), Some(start)) = (self.parts.first(), text.first())
            && !first.eq_ignore_ascii_case(start)
        {
            return false;
        }
        // The letters at the end of a pattern stand for the end of the path, whatever is before
        // them. Few paths get past this.
        for (part, byte) in self.parts.iter().rev().zip(text.iter().rev()) {
            match part {
                Part::Byte(_) if part.takes(*byte, fold) => {}
                Part::Byte(_) => return false,
                _ => break,
            }
        }
        let stars = self.parts.iter().filter(|part| part.is_star()).count();
        matches(&self.parts, text, fold, &mut (stars > 1).then(HashSet::new))
    }
}

/// Whether the parts match all of the text. `failed` holds the places that were tried after
/// a star, so a pattern with many stars does not take forever. One star needs no such list.
fn matches<'a>(
    mut parts: &'a [Part],
    mut text: &'a [u8],
    fold: bool,
    failed: &mut Option<HashSet<(usize, usize)>>,
) -> bool {
    while let Some((part, rest)) = parts.split_first() {
        let ends = match part {
            Part::Byte(_) | Part::One | Part::Set { .. } => {
                let Some((byte, after)) = text.split_first() else {
                    return false;
                };
                if !part.takes(*byte, fold) {
                    return false;
                }
                (parts, text) = (rest, after);
                continue;
            }
            Part::Rest => return true,
            Part::Name => memchr::memchr(b'/', text).unwrap_or(text.len()),
            Part::Folders => text.len(),
        };
        let folders = *part == Part::Folders;
        return (0..=ends).any(|at| {
            (!folders || at == 0 || text[at - 1] == b'/')
                && !failed
                    .as_ref()
                    .is_some_and(|failed| failed.contains(&(rest.len(), text.len() - at)))
                && (matches(rest, &text[at..], fold, failed) || {
                    if let Some(failed) = failed {
                        failed.insert((rest.len(), text.len() - at));
                    }
                    false
                })
        });
    }
    text.is_empty()
}

impl Part {
    fn is_star(&self) -> bool {
        matches!(self, Part::Name | Part::Folders)
    }

    fn takes(&self, byte: u8, fold: bool) -> bool {
        match self {
            Part::Byte(own) => *own == byte || fold && own.eq_ignore_ascii_case(&byte),
            Part::One => byte != b'/',
            Part::Set { ranges, not } => {
                // Without case, git compares single letters with the small letter only, and
                // ranges with both.
                let small = if fold {
                    byte.to_ascii_lowercase()
                } else {
                    byte
                };
                let found = ranges.iter().any(|(from, to)| {
                    (*from..=*to).contains(&small)
                        || fold && from != to && (*from..=*to).contains(&small.to_ascii_uppercase())
                });
                found != *not && byte != b'/'
            }
            _ => false,
        }
    }
}

#[cfg(test)]
pub fn ignored(pattern: &str, path: &str, is_folder: bool, fold: bool) -> Option<bool> {
    let patterns = Patterns::parse(pattern.as_bytes(), 0)?;
    Some(Rules::new(patterns, None).ignores(path.as_bytes(), is_folder, fold))
}
