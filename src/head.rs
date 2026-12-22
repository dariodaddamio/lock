//! Where HEAD points, read the way git reads it. Every part of lock that compares HEAD
//! before and after a command asks here, so both ends resolve it the same way.

use crate::hook::common_dir;
use crate::repo::{git, git_dir, git_text};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

/// How many symbolic refs git follows before it gives up.
const DEPTH: usize = 5;

/// The commit that HEAD names, or `None` on a branch without commits. Anything that
/// cannot be read or understood is an error, because it is not the same as no commits.
pub fn head(root: &Path) -> Result<Option<String>, String> {
    let dir = git_dir(root);
    let common = common_dir(&dir);
    if common.join("reftable").is_dir() {
        return ask_git(root);
    }
    let mut from = dir.join("HEAD");
    let mut text = fs::read_to_string(&from).map_err(|error| unreadable(&from, &error))?;
    for _ in 0..DEPTH {
        let value = text.trim();
        if valid_id(value) {
            return Ok(Some(value.to_string()));
        }
        let name = value
            .strip_prefix("ref:")
            .map(str::trim)
            .filter(|name| name.starts_with("refs/") && !name.contains(".."))
            .ok_or_else(|| {
                format!(
                    "{} is damaged, so lock cannot tell which commit is checked out. Repair it, then try again",
                    from.display()
                )
            })?
            .to_string();
        // A linked worktree has its own HEAD, but shares the branches.
        let own = ["refs/bisect/", "refs/worktree/", "refs/rewritten/"]
            .iter()
            .any(|prefix| name.starts_with(prefix));
        from = if own { &dir } else { &common }.join(&name);
        text = match fs::read_to_string(&from) {
            Ok(text) => text,
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
                    || from.is_dir() =>
            {
                return packed(&common, &name);
            }
            Err(error) => return Err(unreadable(&from, &error)),
        };
    }
    Err("HEAD points through too many symbolic refs".into())
}

/// The branch that HEAD is on, or `None` when it is detached.
pub fn branch(root: &Path) -> Option<String> {
    let dir = git_dir(root);
    if common_dir(&dir).join("reftable").is_dir() {
        return git_text(root, &["symbolic-ref", "-q", "HEAD"]).ok();
    }
    let head = fs::read_to_string(dir.join("HEAD")).ok()?;
    head.strip_prefix("ref:")
        .map(|name| name.trim().to_string())
}

fn packed(common: &Path, name: &str) -> Result<Option<String>, String> {
    let file = common.join("packed-refs");
    let text = match fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(unreadable(&file, &error)),
    };
    for line in text.lines() {
        if let Some((id, found)) = line.split_once(' ')
            && found.trim() == name
        {
            return if valid_id(id) {
                Ok(Some(id.to_string()))
            } else {
                Err(format!("{} is damaged at {name}", file.display()))
            };
        }
    }
    Ok(None)
}

fn ask_git(root: &Path) -> Result<Option<String>, String> {
    if let Ok(id) = git_text(root, &["rev-parse", "--verify", "--quiet", "HEAD"]) {
        return Ok(Some(id));
    }
    let name = git_text(root, &["symbolic-ref", "-q", "HEAD"])?;
    if git(root, &["for-each-ref", &name])?.is_empty() {
        Ok(None)
    } else {
        Err(format!("git cannot read {name}"))
    }
}

fn unreadable(path: &Path, error: &std::io::Error) -> String {
    format!(
        "could not read {}, so lock cannot tell which commit is checked out: {error}",
        path.display()
    )
}

fn valid_id(id: &str) -> bool {
    matches!(id.len(), 40 | 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit())
}
