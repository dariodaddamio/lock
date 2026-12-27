//! Turning the paths that agents send into repository-relative paths.

use std::fs::{self, File, OpenOptions};
use std::io::{Error, ErrorKind, Read};
use std::path::{Path, PathBuf};

/// Reads a file that a command may have changed. A command can put a pipe or a device where a
/// file was. Reading that never ends, and a check that never ends puts nothing back. So such
/// a thing counts as no file.
pub fn read(path: impl AsRef<Path>) -> std::io::Result<Vec<u8>> {
    let path = path.as_ref();
    let found = fs::metadata(path)?;
    if !found.is_file() && !found.is_dir() {
        return Err(ErrorKind::NotFound.into());
    }
    let mut bytes = Vec::new();
    open(path)?.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Opens a file to read it, without waiting for anything. What is not a file is an error.
pub fn open(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
    let file = options.open(path)?;
    if cfg!(unix) && !file.metadata()?.is_file() {
        return Err(Error::other("it is not a file"));
    }
    Ok(file)
}

/// Reads one of git's or lock's own files as text. What is not a file is an error, because
/// that is not the same as no file.
pub fn read_text(path: impl AsRef<Path>) -> std::io::Result<String> {
    let mut text = String::new();
    open(path.as_ref())?.read_to_string(&mut text)?;
    Ok(text)
}

/// Writes one of lock's own files, whatever is at its place now.
pub fn write(path: impl AsRef<Path>, bytes: impl AsRef<[u8]>) -> std::io::Result<()> {
    let path = path.as_ref();
    if fs::metadata(path).is_ok_and(|found| !found.is_file() && !found.is_dir()) {
        fs::remove_file(path)?;
    }
    fs::write(path, bytes)
}

/// A path with forward slashes. Only Windows separates folders with a backslash; elsewhere
/// it is a part of a name.
pub fn slash(text: &str) -> String {
    if cfg!(windows) {
        text.replace('\\', "/")
    } else {
        text.to_string()
    }
}

/// A resolved path the way other programs write it. Windows resolves `C:/x` to `//?/C:/x`,
/// which git does not open.
pub fn plain(path: &Path) -> String {
    let text = slash(&path.to_string_lossy());
    match (text.strip_prefix("//?/UNC/"), text.strip_prefix("//?/")) {
        (Some(share), _) => format!("//{share}"),
        (None, Some(path)) => path.to_string(),
        (None, None) => text,
    }
}

/// `/c/Users/...` from Git Bash becomes `C:/Users/...` when the root has a drive.
fn windows_drive(path: &str, root: &str) -> String {
    let bytes = path.as_bytes();
    if cfg!(windows)
        && root.as_bytes().get(1) == Some(&b':')
        && bytes.len() >= 3
        && bytes[0] == b'/'
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b'/'
    {
        return format!("{}:{}", (bytes[1] as char).to_ascii_uppercase(), &path[2..]);
    }
    path.to_string()
}

pub(crate) fn normalize(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    let joined = parts.join("/");
    if path.starts_with('/') {
        format!("/{joined}")
    } else {
        joined
    }
}

fn is_absolute(path: &str) -> bool {
    path.starts_with('/') || cfg!(windows) && path.as_bytes().get(1) == Some(&b':')
}

fn same(a: &str, b: &str) -> bool {
    if cfg!(any(windows, target_os = "macos")) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

pub fn under(path: &str, dir: &str) -> bool {
    same(path, dir)
        || path.len() > dir.len() && {
            path.get(..dir.len()).is_some_and(|head| same(head, dir))
                && path.as_bytes().get(dir.len()) == Some(&b'/')
        }
}

/// The path relative to `root`, or `None` when it points outside the repository.
/// Relative paths resolve against `cwd`.
pub fn relative(root: &Path, cwd: &Path, raw: &str) -> Option<String> {
    let root_path = root.to_path_buf();
    let root = normalize(&slash(&root_path.to_string_lossy()));
    let raw = windows_drive(&slash(raw), &root);
    let full = if is_absolute(&raw) {
        normalize(&raw)
    } else {
        normalize(&format!("{}/{raw}", slash(&cwd.to_string_lossy())))
    };
    let textual = || {
        if same(&full, &root) {
            return Some(String::new());
        }
        let prefix = format!("{root}/");
        match (full.get(..prefix.len()), full.get(prefix.len()..)) {
            (Some(head), Some(rest)) if !rest.is_empty() && same(head, &prefix) => {
                Some(rest.to_string())
            }
            _ => None,
        }
    };

    let target = if is_absolute(&raw) {
        PathBuf::from(&raw)
    } else {
        cwd.join(&raw)
    };
    let canonical_root = std::fs::canonicalize(&root_path);
    // A new file can sit in folders that do not exist yet, so resolve the nearest
    // folder that does and add the rest back. A symlink anywhere on the way counts.
    let canonical_target = {
        let mut existing = target.as_path();
        let mut rest = Vec::new();
        loop {
            if let Ok(found) = std::fs::canonicalize(existing) {
                break Ok(rest
                    .iter()
                    .rev()
                    .fold(found, |path: PathBuf, part| path.join(part)));
            }
            match (existing.parent(), existing.file_name()) {
                (Some(parent), Some(name)) => {
                    rest.push(name.to_owned());
                    existing = parent;
                }
                _ => break Err(()),
            }
        }
    };
    let (Ok(canonical_root), Ok(canonical_target)) = (canonical_root, canonical_target) else {
        return textual();
    };
    if canonical_target.to_str().is_none() {
        return textual();
    }
    let canonical_root = normalize(&plain(&canonical_root));
    let canonical_target = normalize(&plain(&canonical_target));
    if same(&canonical_root, &canonical_target) {
        Some(String::new())
    } else {
        let prefix = format!("{canonical_root}/");
        match (
            canonical_target.get(..prefix.len()),
            canonical_target.get(prefix.len()..),
        ) {
            (Some(head), Some(rest)) if !rest.is_empty() && same(head, &prefix) => {
                Some(rest.to_string())
            }
            _ => None,
        }
    }
}

/// Case-insensitive on Windows, where the file system is.
pub fn eq(a: &str, b: &str) -> bool {
    same(a, b)
}
