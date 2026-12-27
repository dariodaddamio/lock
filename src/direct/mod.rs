//! Reads what lock needs from a git repository without starting git. Starting a process
//! takes 50 to 500 ms on a busy Windows computer and a few on others, and the check before a
//! command used to start seven of them, one after another.
//!
//! The answers must be the ones that git gives, so three rules hold here:
//!
//! - Nothing is kept between two runs of lock. Each check reads every file again, whatever
//!   its size and time say, because a command can set both.
//! - A git object counts only when its content has the hash that is its name. So neither an
//!   error in this code nor a changed pack can pass off other content as committed.
//! - What this code does not fully know, it does not judge. It answers `None`, and the
//!   caller asks git, as lock did before. This covers settings, ignore patterns, index
//!   formats, links, file names, and files that cannot be read.

#[cfg(all(feature = "through-git", not(debug_assertions)))]
compile_error!("through-git is a switch for tests and must not be in a release");

/// Whether lock reads git's files itself. Only tests turn it off, to compare both ways.
pub const ON: bool = cfg!(not(feature = "through-git"));

mod config;
mod ignore;
mod index;
mod objects;
mod scan;
#[cfg(test)]
mod tests;
#[cfg(all(test, unix))]
mod unix_tests;
#[cfg(windows)]
mod windows;
#[cfg(all(test, windows))]
mod windows_tests;

use crate::paths::open;
use std::fs::File;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A process that runs out of memory cannot refuse anything, and agents take its end as a
/// yes. So lock leaves longer paths to git, and paths that take more bytes together: a small
/// index or commit can stand for any number of them.
const LONGEST_COMMITTED: usize = 4_096;
const MOST_BYTES: usize = 1 << 27;

/// Reads from a place in a file. Several threads can read from one file like this.
fn read_at(file: &File, into: &mut [u8], at: u64) -> std::io::Result<usize> {
    #[cfg(windows)]
    let read = std::os::windows::fs::FileExt::seek_read(file, into, at);
    #[cfg(unix)]
    let read = std::os::unix::fs::FileExt::read_at(file, into, at);
    read
}

/// Fills `into` from a place in a file. Fewer bytes mean that the file ends there.
fn fill(file: &File, into: &mut [u8], at: u64) -> std::io::Result<usize> {
    let mut count = 0;
    while count < into.len() {
        match read_at(file, &mut into[count..], at + count as u64)? {
            0 => break,
            more => count += more,
        }
    }
    Ok(count)
}

/// The rest of a file that starts with `start`, up to `most` bytes in all. A file can claim a
/// size that no memory holds, and it can grow meanwhile.
fn read_rest(file: &File, start: &[u8], most: u64) -> std::io::Result<Vec<u8>> {
    let size = file.metadata()?.len();
    if size > most {
        return Err(ErrorKind::FileTooLarge.into());
    }
    let mut content = Vec::with_capacity((size as usize).max(start.len()) + 1);
    content.extend_from_slice(start);
    loop {
        let from = content.len();
        if from as u64 > most {
            return Err(ErrorKind::FileTooLarge.into());
        }
        let space = (content.capacity() - from).max(1 << 16);
        content.resize(from + space, 0);
        let count = fill(file, &mut content[from..], from as u64)?;
        content.truncate(from + count);
        if count < space {
            return Ok(content);
        }
    }
}

/// Reads a file of up to `most` bytes. Opens the file once and asks for nothing that it does
/// not need: on Windows, each such step takes longer than reading most files.
fn read(path: &Path, most: u64) -> std::io::Result<Vec<u8>> {
    let file = open(path)?;
    let mut start = vec![0; 1 << 14];
    let count = fill(&file, &mut start, 0)?;
    if count == start.len() || count as u64 > most {
        return read_rest(&file, &start, most);
    }
    start.truncate(count);
    Ok(start)
}

/// Does the same for every item, in some threads at once, and keeps the order. On Windows a
/// virus scanner looks at each file that is opened, and it can look at several at a time.
/// Elsewhere, starting the threads takes longer than reading a few small files.
pub fn at_once<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> R + Sync) -> Vec<R> {
    const THREADS: usize = 8;
    const WORTH_THREADS: usize = if cfg!(windows) { THREADS } else { 64 };
    if items.len() < WORTH_THREADS {
        return items.iter().map(work).collect();
    }
    let next = AtomicUsize::new(0);
    let some = || {
        let mut done = Vec::new();
        loop {
            let at = next.fetch_add(1, Ordering::Relaxed);
            let Some(item) = items.get(at) else {
                return done;
            };
            done.push((at, work(item)));
        }
    };
    let mut all = std::thread::scope(|scope| {
        // When the computer has no thread left, fewer do the work.
        let threads: Vec<_> = (1..THREADS)
            .filter_map(|_| std::thread::Builder::new().spawn_scoped(scope, some).ok())
            .collect();
        let mut all = some();
        for thread in threads {
            match thread.join() {
                Ok(done) => all.extend(done),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        all
    });
    all.sort_unstable_by_key(|(at, _)| *at);
    all.into_iter().map(|(_, done)| done).collect()
}

pub use config::Settings;
pub use objects::is_named;
pub use scan::{hooks_folder, scan};
