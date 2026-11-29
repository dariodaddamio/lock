use super::*;
use std::cell::Cell;

fn v(text: &str) -> Version {
    Version::parse(text).unwrap_or_else(|| panic!("{text} should parse"))
}

#[test]
fn versions_compare_by_number_not_by_text() {
    assert!(v("v0.3.10") > v("0.3.9"));
    assert!(v("1.0.0-rc.10") > v("1.0.0-rc.2"));
    assert!(v("1.0.0-rc.1") < v("1.0.0"));
    assert_eq!(v("0.3.4+build.7"), v("0.3.4"));
}

#[test]
fn invalid_versions_do_not_parse() {
    for text in [
        "", "latest", "1.2", "1.2.3.4", "1.2.3-", "1.2.3-01", "v 1.2.3",
    ] {
        assert_eq!(Version::parse(text), None, "{text:?}");
    }
}

#[test]
fn installer_commands_use_the_official_script_and_destination() {
    let dir = PathBuf::from("/tmp/lock-bin");
    let windows = installer_command("windows", &dir).unwrap();
    assert_eq!(windows.program, "powershell");
    assert_eq!(
        windows.args,
        [
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            "irm https://raw.githubusercontent.com/dariodaddamio/lock/main/install.ps1 | iex"
        ]
    );
    assert_eq!(windows.install_dir, dir);
    let posix = installer_command("linux", Path::new("/home/me/.local/bin")).unwrap();
    assert_eq!(posix.program, "sh");
    assert_eq!(
        posix.args,
        [
            "-c",
            "curl -fsSL https://raw.githubusercontent.com/dariodaddamio/lock/main/install.sh | sh"
        ]
    );
    assert_eq!(installer_command("freebsd", Path::new("/tmp")), Err("lock update does not support freebsd; build it with Rust instead: cargo install lock-hook --locked".into()));
}

#[test]
fn install_directory_is_the_binary_directory() {
    assert_eq!(
        install_dir(Path::new("/a/b/lock")).unwrap(),
        PathBuf::from("/a/b")
    );
    assert!(install_dir(Path::new("lock")).is_err());
}

#[test]
fn git_check_command_is_network_free_to_construct() {
    let command = git_ls_remote_command();
    assert_eq!(command.get_program(), "git");
    assert_eq!(
        command.get_args().collect::<Vec<_>>(),
        [
            "ls-remote",
            "--tags",
            "--refs",
            "https://github.com/dariodaddamio/lock"
        ]
    );
}

struct TempDir(PathBuf);
impl TempDir {
    fn new(name: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!("lock-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn swap_in_moves_aside_and_rolls_back_on_failure() {
    let dir = TempDir::new("swap");
    let exe = dir.0.join("lock.exe");
    let staged = dir.0.join("lock.exe.new.exe");
    let aside = sibling(&exe, ".old");
    std::fs::write(&exe, "old").unwrap();
    std::fs::write(&staged, "new").unwrap();
    swap_in(&exe, &staged, &aside, &mut |from, to| {
        std::fs::rename(from, to)
    })
    .unwrap();
    assert_eq!(read(&exe), "new");
    assert_eq!(read(&aside), "old");
    std::fs::write(&staged, "new").unwrap();
    let calls = Cell::new(0);
    let error = swap_in(&exe, &staged, &aside, &mut |from, to| {
        calls.set(calls.get() + 1);
        if calls.get() == 2 {
            return Err(std::io::Error::other("injected"));
        }
        std::fs::rename(from, to)
    })
    .unwrap_err();
    assert_eq!(calls.get(), 3);
    assert!(error.contains("previous lock is back in place"));
    assert_eq!(read(&exe), "new");
}

#[test]
fn swap_in_leaves_old_binary_when_first_rename_fails() {
    let dir = TempDir::new("noaside");
    let exe = dir.0.join("lock.exe");
    let staged = dir.0.join("lock.exe.new.exe");
    let aside = sibling(&exe, ".old");
    std::fs::write(&exe, "old").unwrap();
    std::fs::write(&staged, "new").unwrap();
    let error = swap_in(&exe, &staged, &aside, &mut |_, _| {
        Err(std::io::Error::other("injected"))
    })
    .unwrap_err();
    assert!(error.contains("Nothing was changed"));
    assert_eq!(read(&exe), "old");
    assert_eq!(read(&staged), "new");
}

#[test]
fn leftovers_are_removed_but_unrelated_old_files_remain() {
    let dir = TempDir::new("leftovers");
    let exe = dir.0.join(BINARY);
    let old = sibling(&exe, ".old");
    let old_pid = sibling(&exe, ".1234.old");
    let unrelated = dir.0.join("other.old");
    for path in [&old, &old_pid, &unrelated] {
        std::fs::write(path, "x").unwrap();
    }
    remove_leftovers(&exe);
    assert!(!old.exists() && !old_pid.exists() && unrelated.exists());
}

#[test]
fn cargo_locations_are_detected() {
    let dir = TempDir::new("cargo");
    let home = dir.0.join("cargo-home");
    std::fs::create_dir_all(home.join("bin")).unwrap();
    assert!(installed_by_cargo(
        &home.join("bin").join(BINARY),
        Some(&home)
    ));
    assert!(!installed_by_cargo(
        &dir.0.join("elsewhere").join(BINARY),
        Some(&home)
    ));
    std::fs::create_dir_all(dir.0.join("root/bin")).unwrap();
    std::fs::write(dir.0.join("root/.crates2.json"), "lock-hook 0.3.4").unwrap();
    assert!(installed_by_cargo(&dir.0.join("root/bin/lock"), None));
}

#[test]
fn update_rejects_unknown_arguments() {
    assert!(run(&["--force".into()]).is_err());
    assert!(run(&["--check".into(), "x".into()]).is_err());
}
