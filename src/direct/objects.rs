//! The objects of a repository, from its loose files and its packs. Each one is hashed after
//! it was read, and counts only when the hash is its name.

use super::{fill, read};
use crate::paths::open;
use miniz_oxide::inflate::TINFLStatus;
use miniz_oxide::inflate::core::{DecompressorOxide, decompress, inflate_flags};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// A SHA-1 name. A repository that uses SHA-256 is left to git.
pub type Id = [u8; 20];

/// Larger objects are left to git. A process that runs out of memory cannot refuse
/// anything, and a pack can claim any size.
const LARGEST: usize = 1 << 28;
/// git makes chains of at most 50 by default, and 250 when asked to pack well.
const DEEPEST: usize = 5_000;
/// How many of the objects in a pack may start with the same byte. This is enough for a
/// thousand million objects.
const MOST_NAMES: usize = 1 << 22;

/// The name of an object. `None` when the content was built to share its name with another
/// one: then the name does not say which of the two it is. `sha1-checked` returns a name for
/// such content too, so this asks for the collision.
fn id(kind: &str, content: &[u8]) -> Option<Id> {
    let mut hasher = sha1_checked::Sha1::new();
    hasher.update(format!("{kind} {}\0", content.len()));
    hasher.update(content);
    let found = hasher.try_finalize();
    (!found.has_collision()).then(|| (*found.hash()).into())
}

/// Whether an object has the content that its name stands for. git does not look at this when
/// it reads one, and any command can write another file in its place.
pub fn is_named(name: &str, kind: &str, content: &[u8]) -> bool {
    if name.len() == 64 {
        let head = format!("{kind} {}\0", content.len());
        let hash = Sha256::new().chain_update(head).chain_update(content);
        let hash: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        return hash == name;
    }
    from_hex(name).is_some_and(|name| id(kind, content) == Some(name))
}

pub fn blob_id(content: &[u8]) -> Option<Id> {
    id("blob", content)
}

pub(super) fn tree_id(content: &[u8]) -> Option<Id> {
    id("tree", content)
}

pub(super) fn from_hex(text: &str) -> Option<Id> {
    let digits = text.as_bytes();
    if digits.len() != 40 {
        return None;
    }
    let mut id = [0; 20];
    for (byte, pair) in id.iter_mut().zip(digits.as_chunks::<2>().0) {
        let high = char::from(pair[0]).to_digit(16)?;
        let low = char::from(pair[1]).to_digit(16)?;
        *byte = (high * 16 + low) as u8;
    }
    Some(id)
}

/// Unpacks exactly `size` bytes.
fn inflate(packed: &[u8], size: usize) -> Option<Vec<u8>> {
    // No packed byte stands for more than about 1,032 bytes.
    if size / 1_040 > packed.len() {
        return None;
    }
    let mut content = vec![0; size];
    let flags = inflate_flags::TINFL_FLAG_PARSE_ZLIB_HEADER
        | inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF;
    let mut state = DecompressorOxide::new();
    let (status, _, written) = decompress(&mut state, packed, &mut content, 0, flags);
    (status == TINFLStatus::Done && written == size).then_some(content)
}

/// Unpacks a loose object, whose size is only known from its content. `None` for one with more
/// bytes behind it, which some commands of git read and `git fsck` calls damaged.
fn inflate_all(packed: &[u8]) -> Option<Vec<u8>> {
    let flags = inflate_flags::TINFL_FLAG_PARSE_ZLIB_HEADER
        | inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF;
    let mut state = DecompressorOxide::new();
    let mut content = vec![0; packed.len().saturating_mul(3).clamp(256, LARGEST)];
    let (mut read, mut written) = (0, 0);
    loop {
        let (status, more, new) =
            decompress(&mut state, &packed[read..], &mut content, written, flags);
        read += more;
        written += new;
        match status {
            TINFLStatus::Done if read == packed.len() => {
                content.truncate(written);
                return Some(content);
            }
            TINFLStatus::HasMoreOutput if content.len() < LARGEST => {
                content.resize((content.len() * 2).min(LARGEST), 0);
            }
            _ => return None,
        }
    }
}

struct Pack {
    /// The name of its index, as `multi-pack-index` has it.
    name: String,
    index: File,
    data: File,
    /// How many objects have a first byte up to each value.
    counts: Vec<usize>,
}

/// Reads up to `length` bytes. It leaves the place in the file alone where the next read
/// would start, so several threads can use one file.
fn read_at(file: &File, at: u64, length: usize) -> Option<Vec<u8>> {
    // A damaged list can ask for any length, so the memory grows with what is there.
    let mut bytes = Vec::new();
    while bytes.len() < length {
        let from = bytes.len();
        bytes.resize(from + (length - from).min(1 << 20), 0);
        let count = fill(file, &mut bytes[from..], at.checked_add(from as u64)?).ok()?;
        bytes.truncate(from + count);
        if from + count < length.min(from + (1 << 20)) {
            break;
        }
    }
    Some(bytes)
}

fn exactly(file: &File, at: u64, length: usize) -> Option<Vec<u8>> {
    read_at(file, at, length).filter(|bytes| bytes.len() == length)
}

fn numbers(bytes: &[u8]) -> impl Iterator<Item = u32> {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|b| u32::from_be_bytes(*b))
}

impl Pack {
    fn open(index: &Path) -> Option<Pack> {
        let name = index.file_name()?.to_str()?.to_string();
        let data = open(&index.with_extension("pack")).ok()?;
        let index = open(index).ok()?;
        let head = exactly(&index, 0, 8 + 1024)?;
        if head[..8] != [0xff, b't', b'O', b'c', 0, 0, 0, 2] {
            return None;
        }
        let counts: Vec<usize> = numbers(&head[8..]).map(|count| count as usize).collect();
        counts.is_sorted().then_some(Pack {
            name,
            index,
            data,
            counts,
        })
    }

    /// Where the data of an object starts, or 0 when the pack does not have it: no object
    /// starts there. `None` when the list of the objects is damaged. git looks through that
    /// list in other steps, so it may find an object that lock does not.
    fn find(&self, id: &Id) -> Option<u64> {
        const NAMES: u64 = 8 + 1024;
        let first = usize::from(id[0]);
        let from = if first == 0 {
            0
        } else {
            self.counts[first - 1]
        };
        let count = self.counts[first] - from;
        if count > MOST_NAMES {
            return None;
        }
        let names = exactly(&self.index, NAMES + from as u64 * 20, count * 20)?;
        let names = names.as_chunks::<20>().0;
        if !names.is_sorted() {
            return None;
        }
        let Ok(at) = names.binary_search(id) else {
            return Some(0);
        };
        // With a name that is there twice, git may take the other one of the two.
        if at > 0 && names[at - 1] == *id || names.get(at + 1) == Some(id) {
            return None;
        }
        let at = at + from;
        let total = self.counts[255] as u64;
        // After the names come four bytes of checksum and four of offset for each object.
        let offsets = NAMES + total * 24;
        let offset = numbers(&exactly(&self.index, offsets + at as u64 * 4, 4)?).next()?;
        if offset & 1 << 31 == 0 {
            return Some(u64::from(offset)).filter(|at| *at != 0);
        }
        let large = offsets + total * 4 + u64::from(offset & !(1 << 31)) * 8;
        let large = exactly(&self.index, large, 8)?;
        Some(u64::from_be_bytes(large.try_into().ok()?)).filter(|at| *at != 0)
    }

    fn read(&self, mut at: u64) -> Option<(&'static str, Vec<u8>)> {
        let mut changes = Vec::new();
        let mut unpacked = 0;
        let (kind, mut content) = loop {
            let head = read_at(&self.data, at, 64)?;
            let mut bytes = head.iter();
            let mut byte = *bytes.next()?;
            let kind = byte >> 4 & 7;
            let mut size = usize::from(byte & 15);
            let mut shift = 4;
            while byte & 0x80 != 0 {
                byte = *bytes.next()?;
                size |= usize::from(byte & 0x7f).checked_shl(shift)?;
                shift += 7;
            }
            unpacked += size;
            if size > LARGEST || unpacked > LARGEST || changes.len() > DEEPEST {
                return None;
            }
            let base = match kind {
                6 => {
                    byte = *bytes.next()?;
                    let mut back = u64::from(byte & 0x7f);
                    while byte & 0x80 != 0 {
                        byte = *bytes.next()?;
                        back = back.checked_add(1)?.checked_mul(128)? + u64::from(byte & 0x7f);
                    }
                    Some(at.checked_sub(back).filter(|base| *base < at)?)
                }
                7 => {
                    let id: Id = bytes.as_slice().get(..20)?.try_into().ok()?;
                    bytes = bytes.as_slice()[20..].iter();
                    // git completes each pack that it stores, so the base is in here too.
                    Some(self.find(&id).filter(|base| *base != at && *base != 0)?)
                }
                _ => None,
            };
            let start = at + (head.len() - bytes.len()) as u64;
            // Data that does not shrink grows a little when it is packed.
            let packed = read_at(&self.data, start, size + size / 1000 + 64)?;
            let content = inflate(&packed, size)?;
            match (kind, base) {
                (1, _) => break ("commit", content),
                (2, _) => break ("tree", content),
                (3, _) => break ("blob", content),
                (_, Some(base)) => {
                    changes.push(content);
                    at = base;
                }
                _ => return None,
            }
        };
        while let Some(change) = changes.pop() {
            content = apply(&content, &change)?;
        }
        Some((kind, content))
    }
}

/// Builds an object from another one, as a pack describes it: copy these bytes, add those.
fn apply(base: &[u8], change: &[u8]) -> Option<Vec<u8>> {
    let mut bytes = change.iter().copied();
    let mut size = || {
        let (mut size, mut shift) = (0usize, 0);
        loop {
            let byte = bytes.next()?;
            size |= usize::from(byte & 0x7f).checked_shl(shift)?;
            shift += 7;
            if byte & 0x80 == 0 {
                return Some(size);
            }
        }
    };
    if size()? != base.len() {
        return None;
    }
    let size = size().filter(|size| *size <= LARGEST)?;
    let mut built = Vec::with_capacity(size);
    while let Some(step) = bytes.next() {
        if step & 0x80 != 0 {
            let mut field = |bits: std::ops::Range<u8>| {
                let mut value = 0usize;
                for (place, bit) in bits.enumerate() {
                    if step & 1 << bit != 0 {
                        value |= usize::from(bytes.next()?) << (8 * place);
                    }
                }
                Some(value)
            };
            let from = field(0..4)?;
            let length = match field(4..7)? {
                0 => 0x10000,
                length => length,
            };
            built.extend_from_slice(base.get(from..from.checked_add(length)?)?);
        } else {
            for _ in 0..step {
                built.push(bytes.next()?);
            }
            if step == 0 {
                return None;
            }
        }
        if built.len() > size {
            return None;
        }
    }
    (built.len() == size).then_some(built)
}

/// The one list of the objects in several packs, which git asks before it asks the packs.
struct Many {
    file: File,
    packs: Vec<String>,
    counts: Vec<usize>,
    names: u64,
    places: u64,
    large: Option<u64>,
}

impl Many {
    /// `None` when it is in a form that lock does not know.
    fn open(file: &Path) -> Option<Many> {
        const MOST_PACKS: usize = 1 << 16;
        let file = open(file).ok()?;
        let size = file.metadata().ok()?.len();
        let head = exactly(&file, 0, 12)?;
        // The version, SHA-1, the number of parts, and that it does not build on another one.
        if head[..6] != *b"MIDX\x01\x01" || head[7] != 0 {
            return None;
        }
        let packs = numbers(&head[8..]).next()? as usize;
        let table = exactly(&file, 12, (usize::from(head[6]) + 1) * 12)?;
        let parts: Vec<(&[u8], u64)> = table
            .as_chunks::<12>()
            .0
            .iter()
            .map(|part| {
                let at = part[4..]
                    .iter()
                    .fold(0, |at, byte| at << 8 | u64::from(*byte));
                (&part[..4], at)
            })
            .collect();
        let sorted = parts.windows(2).all(|two| two[0].1 <= two[1].1);
        if !sorted || packs > MOST_PACKS || parts.last()?.1 > size {
            return None;
        }
        // Where a part starts, and how long it is.
        let part = |name: &[u8]| {
            let mut found = parts.windows(2).filter(|two| two[0].0 == name);
            let two = found.next()?;
            found
                .next()
                .is_none()
                .then(|| (two[0].1, two[1].1 - two[0].1))
        };
        let (at, length) = part(b"PNAM")?;
        let listed = exactly(
            &file,
            at,
            usize::try_from(length).ok().filter(|l| *l < 1 << 24)?,
        )?;
        let mut names = listed.split(|byte| *byte == 0);
        let packs: Vec<String> = (0..packs)
            .map(|_| String::from_utf8(names.next()?.to_vec()).ok())
            .collect::<Option<_>>()?;
        let counts = exactly(&file, part(b"OIDF").filter(|(_, l)| *l == 1024)?.0, 1024)?;
        let counts: Vec<usize> = numbers(&counts).map(|count| count as usize).collect();
        let total = counts[255] as u64;
        let whole = |name, each: u64| part(name).filter(|(_, l)| *l == total * each);
        let made = Many {
            names: whole(b"OIDL", 20)?.0,
            places: whole(b"OOFF", 8)?.0,
            large: part(b"LOFF").map(|(at, _)| at),
            file,
            packs,
            counts,
        };
        made.counts.is_sorted().then_some(made)
    }

    /// The pack and the place in it where git reads an object, or `Some(None)` when this list
    /// does not have it.
    fn find(&self, id: &Id) -> Option<Option<(&str, u64)>> {
        let first = usize::from(id[0]);
        let from = first.checked_sub(1).map_or(0, |before| self.counts[before]);
        let count = self.counts[first] - from;
        if count > MOST_NAMES {
            return None;
        }
        let names = exactly(&self.file, self.names + from as u64 * 20, count * 20)?;
        let names = names.as_chunks::<20>().0;
        // Sorted, and each name once.
        if !names.is_sorted_by(|one, next| one < next) {
            return None;
        }
        let Ok(at) = names.binary_search(id) else {
            return Some(None);
        };
        let place = exactly(&self.file, self.places + (at + from) as u64 * 8, 8)?;
        let [pack, offset] = numbers(&place).collect::<Vec<_>>()[..] else {
            return None;
        };
        let pack = self.packs.get(pack as usize)?;
        let offset = match (offset & 1 << 31 == 0, self.large) {
            (false, Some(large)) => {
                let place = large + u64::from(offset & !(1 << 31)) * 8;
                u64::from_be_bytes(exactly(&self.file, place, 8)?.try_into().ok()?)
            }
            _ => u64::from(offset),
        };
        Some(Some((pack, offset)))
    }
}

/// Every place where git looks for an object in packs.
struct Packs {
    all: Vec<Pack>,
    many: Option<Many>,
    /// Whether these are all of the places, and lock knows their form.
    known: bool,
}

pub struct Store {
    dir: PathBuf,
    packs: OnceLock<Packs>,
    /// What `keeps` said about an object, while this process runs.
    kept: Mutex<HashMap<Id, bool>>,
}

impl Store {
    pub fn new(common: &Path) -> Store {
        Store {
            dir: common.join("objects"),
            packs: OnceLock::new(),
            kept: Mutex::default(),
        }
    }

    /// Opens the packs, so that no thread has to wait for it later.
    pub fn open_packs(&self) {
        self.packs();
    }

    /// Whether `keeps` finds this object. Looks once for each.
    pub fn keeps_once(&self, name: &Id) -> bool {
        let known = || {
            self.kept
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
        };
        if let Some(kept) = known().get(name) {
            return *kept;
        }
        let kept = self.keeps(name).is_some();
        known().insert(*name, kept);
        kept
    }

    /// The kind and the content of an object. `None` when lock cannot find or read it; git
    /// may still know more places to look.
    pub fn read(&self, name: &Id) -> Option<(&'static str, Vec<u8>)> {
        let (kind, content) = self.loose(name).or_else(|| self.packed(name))?;
        (id(kind, &content)? == *name).then_some((kind, content))
    }

    /// The same, and only when git gets this content from every place where it may look: it
    /// takes the first copy that it finds, and it does not check it.
    pub fn keeps(&self, name: &Id) -> Option<(&'static str, Vec<u8>)> {
        let packs = self.packs();
        if !packs.known {
            return None;
        }
        let mut found = None;
        let mut take = |copy: Option<(&'static str, Vec<u8>)>| {
            let copy = copy?;
            // A second copy that is the same as the first one needs no second hash.
            if found.as_ref() != Some(&copy) {
                if id(copy.0, &copy.1)? != *name {
                    return None;
                }
                found = Some(copy);
            }
            Some(())
        };
        if fs::symlink_metadata(self.loose_file(name)).is_ok() {
            take(self.loose(name))?;
        }
        let mut listed = match &packs.many {
            Some(many) => many.find(name)?,
            None => None,
        };
        for pack in &packs.all {
            let at = pack.find(name)?;
            if let Some((_, place)) = listed.take_if(|(named, _)| *named == pack.name)
                && place != at
            {
                return None;
            }
            if at != 0 {
                take(pack.read(at))?;
            }
        }
        // git would look in a pack that is not there.
        if listed.is_some() {
            return None;
        }
        found
    }

    fn loose_file(&self, name: &Id) -> PathBuf {
        let hex: String = name.iter().map(|byte| format!("{byte:02x}")).collect();
        self.dir.join(&hex[..2]).join(&hex[2..])
    }

    fn loose(&self, name: &Id) -> Option<(&'static str, Vec<u8>)> {
        let packed = read(&self.loose_file(name), LARGEST as u64).ok()?;
        let mut content = inflate_all(&packed)?;
        let end = memchr::memchr(0, &content)?;
        let (kind, size) = std::str::from_utf8(&content[..end]).ok()?.split_once(' ')?;
        let kind = ["blob", "tree", "commit"]
            .into_iter()
            .find(|known| *known == kind)?;
        // git ends when the size is another one, or is written in another way.
        if size != (content.len() - end - 1).to_string() {
            return None;
        }
        content.drain(..=end);
        Some((kind, content))
    }

    fn packed(&self, name: &Id) -> Option<(&'static str, Vec<u8>)> {
        self.packs().all.iter().find_map(|pack| {
            let at = pack.find(name).filter(|at| *at != 0)?;
            pack.read(at)
        })
    }

    fn packs(&self) -> &Packs {
        self.packs.get_or_init(|| {
            let folder = self.dir.join("pack");
            let mut files: Vec<PathBuf> = fs::read_dir(&folder)
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.path())
                .collect();
            files.sort();
            let named = |name: &str| files.iter().any(|path| path.ends_with(name));
            let lists = files
                .iter()
                .filter(|path| path.extension().is_some_and(|kind| kind == "idx"));
            let count = lists.clone().count();
            let all: Vec<Pack> = lists.filter_map(|path| Pack::open(path)).collect();
            let is_there = named("multi-pack-index");
            let many = is_there
                .then(|| Many::open(&folder.join("multi-pack-index")))
                .flatten();
            // git complains about a pack that this list names and that is not there.
            let whole = many.as_ref().is_none_or(|many| {
                many.packs
                    .iter()
                    .all(|name| all.iter().any(|pack| pack.name == *name))
            });
            let known = all.len() == count
                && many.is_some() == is_there
                && whole
                && !named("multi-pack-index.d")
                && !self.dir.join("info/alternates").exists();
            Packs { all, many, known }
        })
    }
}
