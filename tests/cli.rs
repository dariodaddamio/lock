//! End-to-end checks for `lock install` and `lock doctor` against throwaway repositories.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_lock");
static COUNT: AtomicUsize = AtomicUsize::new(0);

fn bin_dir() -> PathBuf {
    Path::new(BIN).parent().unwrap().to_path_buf()
}

fn with_path(extra: &Path) -> std::ffi::OsString {
    let mut paths = vec![extra.to_path_buf()];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    std::env::join_paths(paths).unwrap()
}

/// The directory that holds git, so a test can run with a PATH that has no `lock`.
fn git_dir() -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .find(|dir| dir.join("git").exists() || dir.join("git.exe").exists())
        .expect("git on PATH")
}

fn repo() -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "lock-cli-{}-{}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.name", "tester"],
        &["config", "user.email", "t@example.com"],
    ] {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(&dir)
                .status()
                .unwrap()
                .success()
        );
    }
    dir
}

fn lock(dir: &Path, args: &[&str]) -> Output {
    lock_with_path(dir, args, &with_path(&bin_dir()))
}

fn lock_with_path(dir: &Path, args: &[&str], path: &std::ffi::OsStr) -> Output {
    Command::new(BIN)
        .args(args)
        .current_dir(dir)
        .env("PATH", path)
        .env_remove("CI")
        .output()
        .unwrap()
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn marked_repo() -> PathBuf {
    let dir = repo();
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("src/app.ts"),
        "export const free = 1;\n/* LOCKED: tagline START */\nexport const tagline = \"Pay for what you ship.\";\n/* LOCKED: tagline END */\n",
    )
    .unwrap();
    dir
}

fn hook(dir: &Path, host: &str, input: &[u8]) -> Output {
    use std::io::Write;
    let mut child = Command::new(BIN)
        .args(["hook", host])
        .current_dir(dir)
        .env("PATH", with_path(&bin_dir()))
        .env_remove("CI")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

fn shell_call(dir: &Path) -> String {
    serde_json::json!({
        "hook_event_name": "beforeShellExecution",
        "command": "echo hi",
        "cwd": dir.to_string_lossy(),
    })
    .to_string()
}

#[test]
fn hook_accepts_input_that_starts_with_a_byte_order_mark() {
    let dir = marked_repo();
    assert!(lock(&dir, &["install"]).status.success());
    let mut input = "\u{feff}".as_bytes().to_vec();
    input.extend_from_slice(shell_call(&dir).as_bytes());
    let out = hook(&dir, "cursor", &input);
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("\"permission\":\"allow\""),
        "{}",
        text(&out)
    );
}

#[test]
fn hook_still_blocks_input_that_is_not_json() {
    let dir = marked_repo();
    assert!(lock(&dir, &["install"]).status.success());
    let out = hook(&dir, "cursor", "\u{feff}not json".as_bytes());
    assert!(
        text(&out).contains("\"permission\":\"deny\""),
        "{}",
        text(&out)
    );
}

#[test]
fn install_ends_with_next_steps() {
    let dir = marked_repo();
    let out = text(&lock(&dir, &["install"]));
    assert!(out.contains("Next steps"), "{out}");
    assert!(out.contains("Restart any agent"), "{out}");
    assert!(out.contains("NOT guarded"), "{out}");
    assert!(out.contains("/hooks"), "{out}");
    assert!(out.contains("lock doctor"), "{out}");
}

#[test]
fn install_warns_when_lock_is_not_on_the_path() {
    let dir = marked_repo();
    let out = text(&lock_with_path(&dir, &["install"], git_dir().as_os_str()));
    assert!(out.contains("not on your PATH"), "{out}");
}

#[test]
fn install_warns_when_hook_files_are_git_ignored() {
    let dir = marked_repo();
    fs::write(dir.join(".gitignore"), ".claude/\n").unwrap();
    let out = text(&lock(&dir, &["install"]));
    assert!(out.contains("git-ignored"), "{out}");
    assert!(out.contains(".claude/settings.json"), "{out}");
    assert!(out.contains("teammates"), "{out}");
    assert!(out.contains("!.claude/settings.json"), "{out}");
    assert!(!out.contains(".codex/hooks.json is git-ignored"), "{out}");
}

#[test]
fn install_does_not_warn_when_hook_files_are_shared() {
    let dir = marked_repo();
    let out = text(&lock(&dir, &["install"]));
    assert!(!out.contains("git-ignored"), "{out}");
}

#[test]
fn doctor_passes_in_an_installed_repository() {
    let dir = marked_repo();
    lock(&dir, &["install"]);
    let run = lock(&dir, &["doctor"]);
    let out = text(&run);
    assert_eq!(run.status.code(), Some(0), "{out}");
    assert!(out.contains("PASS"), "{out}");
    assert!(!out.contains("FAIL"), "{out}");
    assert!(out.contains("would be denied"), "{out}");
}

#[test]
fn doctor_canary_covers_whole_file_locks() {
    let dir = repo();
    fs::write(dir.join("catalog.json"), "{\n  \"name\": \"catalog\"\n}\n").unwrap();
    fs::create_dir_all(dir.join(".locks")).unwrap();
    fs::write(
        dir.join(".locks/files.json"),
        "{ \"files\": [\"catalog.json\"] }",
    )
    .unwrap();
    lock(&dir, &["install"]);
    let run = lock(&dir, &["doctor"]);
    let out = text(&run);
    assert_eq!(run.status.code(), Some(0), "{out}");
    assert!(out.contains("catalog.json"), "{out}");
    assert!(out.contains("would be denied"), "{out}");
}

#[test]
fn doctor_leaves_the_repository_untouched() {
    let dir = marked_repo();
    lock(&dir, &["install"]);
    let status = |dir: &Path| {
        let out = Command::new("git")
            .args(["status", "--porcelain", "-uall"])
            .current_dir(dir)
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let before_status = status(&dir);
    let before_file = fs::read(dir.join("src/app.ts")).unwrap();
    lock(&dir, &["doctor"]);
    assert_eq!(status(&dir), before_status);
    assert_eq!(fs::read(dir.join("src/app.ts")).unwrap(), before_file);
    assert!(!dir.join(".git/lock/pending").exists());
}

#[test]
fn doctor_fails_when_nothing_is_installed() {
    let dir = marked_repo();
    let run = lock(&dir, &["doctor"]);
    let out = text(&run);
    assert_eq!(run.status.code(), Some(1), "{out}");
    assert!(out.contains("FAIL"), "{out}");
    assert!(out.contains("lock install"), "{out}");
}

#[test]
fn doctor_fails_outside_a_repository() {
    let dir = std::env::temp_dir().join(format!("lock-cli-plain-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let run = lock(&dir, &["doctor"]);
    let out = text(&run);
    assert_eq!(run.status.code(), Some(1), "{out}");
    assert!(out.contains("FAIL"), "{out}");
    assert!(out.contains("git repository"), "{out}");
}

#[test]
fn doctor_fails_when_lock_is_not_on_the_path() {
    let dir = marked_repo();
    lock(&dir, &["install"]);
    let run = lock_with_path(&dir, &["doctor"], git_dir().as_os_str());
    let out = text(&run);
    assert_eq!(run.status.code(), Some(1), "{out}");
    assert!(out.contains("FAIL"), "{out}");
}

#[test]
fn doctor_fails_on_a_broken_marker() {
    let dir = marked_repo();
    lock(&dir, &["install"]);
    fs::write(
        dir.join("src/app.ts"),
        "/* LOCKED: tagline START */\nexport const tagline = 1;\n",
    )
    .unwrap();
    let run = lock(&dir, &["doctor"]);
    let out = text(&run);
    assert_eq!(run.status.code(), Some(1), "{out}");
    assert!(out.contains("FAIL"), "{out}");
}

#[test]
fn doctor_fails_when_an_agent_config_lacks_the_hook() {
    let dir = marked_repo();
    lock(&dir, &["install"]);
    fs::write(dir.join(".claude/settings.json"), "{ \"hooks\": {} }\n").unwrap();
    let run = lock(&dir, &["doctor"]);
    let out = text(&run);
    assert_eq!(run.status.code(), Some(1), "{out}");
    assert!(out.contains("FAIL"), "{out}");
    assert!(out.contains(".claude/settings.json"), "{out}");
}

#[test]
fn doctor_warns_about_git_ignored_hook_files_without_failing() {
    let dir = marked_repo();
    fs::write(dir.join(".gitignore"), ".cursor/\n").unwrap();
    lock(&dir, &["install"]);
    let run = lock(&dir, &["doctor"]);
    let out = text(&run);
    assert_eq!(run.status.code(), Some(0), "{out}");
    assert!(out.contains("WARN"), "{out}");
    assert!(out.contains(".cursor/hooks.json"), "{out}");
}

fn lock_at_home(dir: &Path, home: &Path, path: &std::ffi::OsStr) -> Output {
    Command::new(BIN)
        .arg("doctor")
        .current_dir(dir)
        .env("PATH", path)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("CLAUDE_CONFIG_DIR", home.join(".claude"))
        .env("CODEX_HOME", home.join(".codex"))
        .env_remove("CI")
        .output()
        .unwrap()
}

#[test]
fn doctor_fails_when_a_used_agents_hook_file_is_absent() {
    let dir = marked_repo();
    lock(&dir, &["install", "--claude", "--git"]);
    let home = std::env::temp_dir().join(format!("lock-home-{}", std::process::id()));
    fs::create_dir_all(home.join(".codex")).unwrap();
    let run = lock_at_home(&dir, &home, &with_path(&bin_dir()));
    let out = text(&run);
    assert_eq!(run.status.code(), Some(1), "{out}");
    assert!(out.contains("FAIL  .codex/hooks.json is missing"), "{out}");
}

#[test]
fn doctor_only_warns_for_an_agent_that_is_not_in_use() {
    let dir = marked_repo();
    lock(&dir, &["install", "--claude", "--git"]);
    let home = std::env::temp_dir().join(format!("lock-home-empty-{}", std::process::id()));
    fs::create_dir_all(&home).unwrap();
    // A PATH with only lock and git cannot hold the other agents' commands.
    let only = std::env::join_paths([bin_dir(), git_dir()]).unwrap();
    let run = lock_at_home(&dir, &home, &only);
    let out = text(&run);
    assert_eq!(run.status.code(), Some(0), "{out}");
    assert!(out.contains("WARN  .codex/hooks.json is missing"), "{out}");
}
