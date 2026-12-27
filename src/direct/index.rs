//! git's index, the list of the files that the next commit holds.

use super::objects::Id;
use super::{LONGEST_COMMITTED, MOST_BYTES};
use std::collections::HashSet;
use std::path::Path;

pub struct Staged {
    pub path: Vec<u8>,
    pub mode: u32,
    pub id: Id,
    /// 0, or the side of a conflict.
    pub stage: u8,
    /// Added with `git add -N`, so the content is not in the index yet.
    pub announced: bool,
}

impl Staged {
    /// Whether a search of the index reads this entry.
    pub fn is_searched(&self) -> bool {
        self.mode & 0o170_000 == 0o100_000 && self.stage == 0 && !self.announced
    }
}

/// The entries of an index file; none when there is no index. `None` when it is in a form
/// that lock does not read.
pub fn read(file: &Path) -> Option<Vec<Staged>> {
    match super::read(file, MOST_BYTES as u64) {
        Ok(bytes) => parse(&bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(Vec::new()),
        Err(_) => None,
    }
}

fn number(bytes: &[u8], at: usize) -> Option<usize> {
    let field = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_be_bytes(field.try_into().ok()?) as usize)
}

fn parse(bytes: &[u8]) -> Option<Vec<Staged>> {
    const HASH: usize = 20;
    /// The times, owner and size of the file, its mode, its object, and the flags.
    const FIXED: usize = 62;
    let end = bytes.len().checked_sub(HASH)?;
    let bytes = &bytes[..end];
    let (version, count) = (number(bytes, 4)?, number(bytes, 8)?);
    if bytes.get(..4)? != b"DIRC" || !(2..=4).contains(&version) || count > bytes.len() / FIXED {
        return None;
    }
    let mut at = 12;
    let mut entries: Vec<Staged> = Vec::with_capacity(count);
    let mut names = 0;
    for _ in 0..count {
        let start = at;
        let flags = bytes.get(at + 60..at + 62)?;
        let extended = flags[0] & 0x40 != 0;
        if extended && version < 3 {
            return None;
        }
        at += FIXED;
        let mut announced = false;
        if extended {
            let more = bytes.get(at..at + 2)?;
            // git refuses an index that uses one of the other bits.
            if more[0] & !0x60 != 0 || more[1] != 0 {
                return None;
            }
            announced = more[0] & 0x20 != 0;
            at += 2;
        }
        let mut path = Vec::new();
        if version == 4 {
            // Each name starts like the one before it, less some bytes at the end.
            let mut byte = *bytes.get(at)?;
            let mut less = usize::from(byte & 0x7f);
            at += 1;
            while byte & 0x80 != 0 {
                byte = *bytes.get(at)?;
                at += 1;
                less = less.checked_add(1)?.checked_mul(128)? + usize::from(byte & 0x7f);
            }
            let before = entries.last().map_or(&[][..], |entry| &entry.path);
            path.extend_from_slice(before.get(..before.len().checked_sub(less)?)?);
        }
        let length = memchr::memchr(0, bytes.get(at..)?)?;
        path.extend_from_slice(&bytes[at..at + length]);
        names += path.len();
        if path.len() > LONGEST_COMMITTED || names > MOST_BYTES {
            return None;
        }
        // git goes by the length in the flags, so with another one it reads another name.
        if usize::from(flags[0] & 0x0f) << 8 | usize::from(flags[1]) != path.len().min(0xfff) {
            return None;
        }
        at += length + 1;
        if version < 4 {
            at = start + (at - start).next_multiple_of(8);
        }
        let entry = Staged {
            path,
            mode: number(bytes, start + 24)? as u32,
            id: bytes.get(start + 40..start + 60)?.try_into().ok()?,
            stage: flags[0] >> 4 & 3,
            announced,
        };
        // A folder in the place of its files would hide them: with it, the hash of the folder
        // above comes out as in HEAD. Only an index with an extension for it may have one.
        let known = matches!(entry.mode, 0o100_644 | 0o100_755 | 0o120_000 | 0o160_000);
        let sorted = entries
            .last()
            .is_none_or(|last| (&last.path, last.stage) < (&entry.path, entry.stage));
        let whole = !entry.path.split(|byte| *byte == b'/').any(<[u8]>::is_empty);
        if !sorted || !known || !whole {
            return None;
        }
        entries.push(entry);
    }
    // A name in lower case marks an extension that changes what the entries mean, such as
    // an index in two files, or folders in the place of their files.
    while at < bytes.len() {
        // The last two tell git where to start reading, which can be another place.
        let name = bytes.get(at..at + 4)?;
        if !name[0].is_ascii_uppercase() || matches!(name, b"EOIE" | b"IEOT") {
            return None;
        }
        let start = at.checked_add(8)?;
        at = start.checked_add(number(bytes, at + 4)?)?;
        let content = bytes.get(start..at)?;
        let is_whole = match name {
            b"TREE" => content.starts_with(&[0]) && after_folder(content, 0)?.is_empty(),
            b"FSMN" => is_file_monitor(content, count)?,
            _ => true,
        };
        if !is_whole {
            return None;
        }
    }
    (at == bytes.len()).then_some(entries)
}

fn after_folder(content: &[u8], level: usize) -> Option<&[u8]> {
    const MOST_LEVELS: usize = 200;
    let name_end = memchr::memchr(0, content)?;
    let numbers = &content[name_end + 1..];
    let line_end = memchr::memchr(b'\n', numbers)?;
    let line = std::str::from_utf8(&numbers[..line_end]).ok()?;
    let (files, folders) = line.split_once(' ')?;
    let is_number = |text: &str| text.bytes().all(|digit| digit.is_ascii_digit());
    let is_known = files == "-1" || is_number(files);
    if !is_known || !is_number(folders) || level > MOST_LEVELS {
        return None;
    }
    files.parse::<i32>().ok()?;
    let hash = if files == "-1" { 0 } else { 20 };
    let mut rest = numbers.get(line_end + 1 + hash..)?;
    let mut names = HashSet::new();
    for _ in 0..folders.parse::<u32>().ok()? {
        let name = &rest[..memchr::memchr(0, rest)?];
        if name.is_empty() || !names.insert(name) {
            return None;
        }
        rest = after_folder(rest, level + 1)?;
    }
    Some(rest)
}

fn is_file_monitor(content: &[u8], files: usize) -> Option<bool> {
    let map = match number(content, 0)? {
        1 => content.get(12..)?,
        2 => {
            let token = content.get(4..)?;
            &token[memchr::memchr(0, token)? + 1..]
        }
        _ => return None,
    };
    let (size, bits, words) = (number(map, 0)?, number(map, 4)?, number(map, 8)?);
    let whole = words.checked_mul(8)?.checked_add(12)?;
    Some(size == whole && map.len() == 4 + size && bits <= files)
}
