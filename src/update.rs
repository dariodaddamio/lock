//! `lock update`: run the official installer in the directory of this binary.
//!
//! The installer is the single source of truth for release downloads and
//! SHA256SUMS verification. Keeping that work out of this binary also keeps the
//! hook small: the update command is not on the hook's hot path.

use std::path::{Path, PathBuf};
use std::process::Command;

const REPO: &str = "dariodaddamio/lock";
const CURRENT: &str = env!("CARGO_PKG_VERSION");
const UPDATE_AVAILABLE: i32 = 2;

pub fn run(args: &[String]) -> Result<i32, String> {
    let check_only = match args {
        [] => false,
        [flag] if flag == "--check" => true,
        _ => return Err("lock update takes no arguments other than --check".into()),
    };
    let exe = current_exe()?;
    remove_leftovers(&exe);
    let latest = latest_version()?;
    let current = Version::parse(CURRENT).ok_or("this build has no valid version")?;

    if latest <= current {
        if latest == current {
            println!("lock {CURRENT} is the latest release.");
        } else {
            println!("lock {CURRENT} is newer than the latest release, v{latest}.");
        }
        return Ok(0);
    }
    let cargo = installed_by_cargo(&exe, cargo_home().as_deref());
    if check_only {
        println!("lock {latest} is available. This is lock {CURRENT}.");
        println!(
            "{}",
            if cargo {
                "Run `cargo install lock-hook --force` to update it."
            } else {
                "Run `lock update` to install it."
            }
        );
        return Ok(UPDATE_AVAILABLE);
    }
    if cargo {
        return Err(format!(
            "{} was installed by cargo, so cargo should replace it. Run `cargo install lock-hook --force` to update to v{latest}.",
            exe.display()
        ));
    }
    let dir = install_dir(&exe)?;
    let command = installer_command(std::env::consts::OS, &dir)?;
    println!("Running the official installer in {}.", dir.display());
    if cfg!(windows) {
        run_windows_installer(&exe, &dir, &command)
    } else {
        run_installer(&command)?;
        ensure_installed(&dir)
    }
}

fn current_exe() -> Result<PathBuf, String> {
    let exe = std::env::current_exe()
        .map_err(|error| format!("cannot find the running lock binary: {error}"))?;
    if cfg!(windows) {
        Ok(exe)
    } else {
        std::fs::canonicalize(&exe).map_err(|error| format!("{}: {error}", exe.display()))
    }
}

fn install_dir(exe: &Path) -> Result<PathBuf, String> {
    exe.parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .ok_or_else(|| {
            format!(
                "cannot determine the install directory for {}",
                exe.display()
            )
        })
}

#[derive(Debug, PartialEq, Eq)]
struct InstallerCommand {
    program: &'static str,
    args: Vec<String>,
    install_dir: PathBuf,
}

fn installer_command(os: &str, dir: &Path) -> Result<InstallerCommand, String> {
    let install_dir = dir.to_path_buf();
    if os == "windows" {
        Ok(InstallerCommand {
            program: "powershell",
            args: vec![
                "-NoProfile".into(),
                "-ExecutionPolicy".into(),
                "Bypass".into(),
                "-Command".into(),
                "irm https://raw.githubusercontent.com/dariodaddamio/lock/main/install.ps1 | iex"
                    .into(),
            ],
            install_dir,
        })
    } else if matches!(os, "linux" | "macos") {
        Ok(InstallerCommand { program: "sh", args: vec!["-c".into(), "curl -fsSL https://raw.githubusercontent.com/dariodaddamio/lock/main/install.sh | sh".into()], install_dir })
    } else {
        Err(format!(
            "lock update does not support {os}; build it with Rust instead: cargo install lock-hook --locked"
        ))
    }
}

fn run_installer(command: &InstallerCommand) -> Result<(), String> {
    let status = Command::new(command.program)
        .args(&command.args)
        .env("LOCK_INSTALL_DIR", &command.install_dir)
        .status()
        .map_err(|error| format!("cannot run the official installer: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("the official installer failed with {status}"))
    }
}

fn ensure_installed(dir: &Path) -> Result<i32, String> {
    let binary = dir.join(BINARY);
    if binary.is_file() {
        println!("Updated lock in {}.", binary.display());
        Ok(0)
    } else {
        Err(format!(
            "the official installer finished, but {} does not exist; the running lock was not replaced",
            binary.display()
        ))
    }
}

#[cfg(windows)]
fn run_windows_installer(
    exe: &Path,
    dir: &Path,
    command: &InstallerCommand,
) -> Result<i32, String> {
    let aside = sibling(exe, ".old");
    if aside.exists() {
        std::fs::remove_file(&aside)
            .map_err(|error| format!("cannot remove {}: {error}", aside.display()))?;
    }
    std::fs::rename(exe, &aside)
        .map_err(|error| format!("cannot move {} aside: {error}", exe.display()))?;
    let result = run_installer(command).and_then(|_| ensure_installed(dir));
    match result {
        Ok(code) => Ok(code),
        Err(error) => {
            let _ = std::fs::remove_file(exe);
            match std::fs::rename(&aside, exe) {
                Ok(()) => Err(format!("{error}; the previous lock is back in place")),
                Err(restore) => Err(format!(
                    "{error}; cannot restore {} to {}: {restore}",
                    aside.display(),
                    exe.display()
                )),
            }
        }
    }
}

#[cfg(not(windows))]
fn run_windows_installer(
    _exe: &Path,
    _dir: &Path,
    _command: &InstallerCommand,
) -> Result<i32, String> {
    unreachable!()
}

pub fn remove_leftover() {
    if cfg!(windows)
        && let Ok(exe) = std::env::current_exe()
    {
        remove_leftovers(&exe);
    }
}

const BINARY: &str = if cfg!(windows) { "lock.exe" } else { "lock" };

fn sibling(exe: &Path, suffix: &str) -> PathBuf {
    let mut name = exe.file_name().unwrap_or_default().to_os_string();
    name.push(suffix);
    exe.with_file_name(name)
}

fn remove_leftovers(exe: &Path) {
    let _ = std::fs::remove_file(sibling(exe, ".old"));
    let (Some(dir), Some(name)) = (exe.parent(), exe.file_name()) else {
        return;
    };
    let prefix = format!("{}.", name.to_string_lossy());
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        if file.starts_with(&prefix) && file.ends_with(".old") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn latest_version() -> Result<Version, String> {
    let output = git_ls_remote_command().output().map_err(|error| {
        format!("cannot check the latest release with git; install git or update manually: {error}")
    })?;
    if !output.status.success() {
        return Err(format!(
            "cannot check the latest release with git: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.split_whitespace().nth(1))
        .filter_map(|name| name.strip_prefix("refs/tags/"))
        .filter_map(Version::parse)
        .max()
        .ok_or_else(|| "the repository has no semver release tags".into())
}

fn git_ls_remote_command() -> Command {
    let mut command = Command::new("git");
    command.args([
        "ls-remote",
        "--tags",
        "--refs",
        &format!("https://github.com/{REPO}"),
    ]);
    command
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Version {
    major: u64,
    minor: u64,
    patch: u64,
    release: bool,
    pre: String,
}

impl Version {
    fn parse(text: &str) -> Option<Version> {
        let text = text.trim();
        let text = text.strip_prefix('v').unwrap_or(text);
        let text = text.split('+').next()?;
        let (numbers, pre) = match text.split_once('-') {
            Some((numbers, pre)) if !pre.is_empty() => (numbers, Some(pre)),
            Some(_) => return None,
            None => (text, None),
        };
        let mut parts = numbers.split('.');
        let mut number = || -> Option<u64> {
            let part = parts.next()?;
            if part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            part.parse().ok()
        };
        let (major, minor, patch) = (number()?, number()?, number()?);
        if parts.next().is_some() {
            return None;
        }
        if let Some(pre) = pre {
            for identifier in pre.split('.') {
                if identifier.is_empty()
                    || !identifier
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                    || (identifier.len() > 1
                        && identifier.starts_with('0')
                        && identifier.bytes().all(|byte| byte.is_ascii_digit()))
                {
                    return None;
                }
            }
        }
        Some(Version {
            major,
            minor,
            patch,
            release: pre.is_none(),
            pre: pre.unwrap_or_default().to_string(),
        })
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.release, other.release) {
                (true, true) | (false, false) => std::cmp::Ordering::Equal,
                (true, false) => std::cmp::Ordering::Greater,
                (false, true) => std::cmp::Ordering::Less,
            })
            .then_with(|| {
                if self.release || other.release {
                    return std::cmp::Ordering::Equal;
                }
                self.pre
                    .split('.')
                    .zip(other.pre.split('.'))
                    .map(
                        |(left, right)| match (left.parse::<u64>(), right.parse::<u64>()) {
                            (Ok(left), Ok(right)) => left.cmp(&right),
                            (Ok(_), Err(_)) => std::cmp::Ordering::Less,
                            (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
                            (Err(_), Err(_)) => left.cmp(right),
                        },
                    )
                    .find(|ordering| *ordering != std::cmp::Ordering::Equal)
                    .unwrap_or_else(|| {
                        self.pre
                            .split('.')
                            .count()
                            .cmp(&other.pre.split('.').count())
                    })
            })
    }
}
impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl std::fmt::Display for Version {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(formatter, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.release {
            write!(formatter, "-{}", self.pre)?;
        }
        Ok(())
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn swap_in(
    exe: &Path,
    staged: &Path,
    aside: &Path,
    rename: &mut dyn FnMut(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), String> {
    rename(exe, aside).map_err(|error| {
        format!(
            "cannot move {} aside: {error}. Nothing was changed.",
            exe.display()
        )
    })?;
    let Err(error) = rename(staged, exe) else {
        return Ok(());
    };
    match rename(aside, exe) {
        Ok(()) => Err(format!(
            "cannot move the new binary to {}: {error}. The previous lock is back in place.",
            exe.display()
        )),
        Err(restore) => Err(format!(
            "cannot move the new binary to {}: {error}, and cannot move the previous one back: {restore}. Rename {} to {} to restore it.",
            exe.display(),
            aside.display(),
            exe.display()
        )),
    }
}

fn cargo_home() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("CARGO_HOME").filter(|home| !home.is_empty()) {
        return Some(PathBuf::from(home));
    }
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .filter(|home| !home.is_empty())
        .map(|home| PathBuf::from(home).join(".cargo"))
}
fn installed_by_cargo(exe: &Path, cargo_home: Option<&Path>) -> bool {
    let Some(dir) = exe.parent() else {
        return false;
    };
    if let Some(home) = cargo_home
        && same_path(dir, &home.join("bin"))
    {
        return true;
    }
    dir.parent().is_some_and(|root| {
        std::fs::read_to_string(root.join(".crates2.json"))
            .or_else(|_| std::fs::read_to_string(root.join(".crates.toml")))
            .is_ok_and(|record| record.contains("lock-hook "))
    })
}
fn same_path(a: &Path, b: &Path) -> bool {
    let a = std::fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf());
    let b = std::fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());
    if cfg!(windows) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

#[cfg(test)]
#[path = "update_tests.rs"]
mod tests;
