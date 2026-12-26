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

    let config = fs::read(dir.join(".cursor/hooks.json")).unwrap();
    let config: serde_json::Value = serde_json::from_slice(&config).unwrap();
    let input = dir.join("input.json");
    fs::write(&input, shell_call(&dir)).unwrap();
    for event in ["preToolUse", "beforeShellExecution"] {
        let command = config["hooks"][event][0]["command"].as_str().unwrap();
        let with_lock = in_cursors_shell(&dir, command, &with_path(&bin_dir()));
        assert!(
            with_lock.contains("\"permission\":\"allow\""),
            "{event}: {with_lock}"
        );
        let without = in_cursors_shell(&dir, command, git_dir().as_os_str());
        assert!(!without.contains("\"allow\""), "{event}: {without}");
        if cfg!(unix) {
            assert!(without.contains("\"permission\":\"deny\""), "{without}");
            assert!(
                without.contains("https://github.com/dariodaddamio/lock"),
                "{without}"
            );
        }
    }
}

fn in_cursors_shell(dir: &Path, command: &str, path: &std::ffi::OsStr) -> String {
    let mut shell = if cfg!(windows) {
        let root = std::env::var("SystemRoot").unwrap();
        let mut shell = Command::new(format!(
            "{root}\\System32\\WindowsPowerShell\\v1.0\\powershell.exe"
        ));
        shell.args(["-NoProfile", "-NonInteractive", "-Command"]);
        shell.arg(format!(
            "Get-Content -Raw input.json | & {{ $input | {command} }}"
        ));
        shell
    } else {
        let mut shell = Command::new("/bin/sh");
        shell.arg("-c").arg(command);
        shell.stdin(fs::File::open(dir.join("input.json")).unwrap());
        shell
    };
    text(&shell.current_dir(dir).env("PATH", path).output().unwrap())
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
    assert!(out.contains("Restart Codex or Cursor"), "{out}");
    assert!(out.contains("Claude Code loads the hooks"), "{out}");
    let claude = text(&lock(&dir, &["install", "--claude"]));
    assert!(!claude.contains("NOT guarded"), "{claude}");
    let codex = text(&lock(&dir, &["install", "--codex"]));
    assert!(codex.contains("Restart Codex if"), "{codex}");
    assert!(!codex.contains("Claude Code loads"), "{codex}");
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

/// A committed repository with lock installed, and an empty home folder for it.
fn installed_repo_and_home(name: &str) -> (PathBuf, PathBuf) {
    let dir = marked_repo();
    lock(&dir, &["install"]);
    for args in [
        &["add", "-A"][..],
        &["commit", "-qm", "init", "--no-verify"],
    ] {
        Command::new("git")
            .args(args)
            .current_dir(&dir)
            .status()
            .unwrap();
    }
    let home = std::env::temp_dir().join(format!("lock-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    fs::create_dir_all(&home).unwrap();
    (dir, home)
}

/// Runs the Claude Code hook with one payload, as an agent with `home` would.
fn hook_at_home(dir: &Path, home: &Path, payload: &serde_json::Value) -> String {
    use std::io::Write;
    let mut child = Command::new(BIN)
        .args(["hook", "claude"])
        .current_dir(dir)
        .env("PATH", with_path(&bin_dir()))
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("CLAUDE_CONFIG_DIR", home.join(".claude"))
        .env("CODEX_HOME", home.join(".codex"))
        .env_remove("CI")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(payload.to_string().as_bytes())
        .unwrap();
    text(&child.wait_with_output().unwrap())
}

fn shell(dir: &Path, event: &str, command: &str) -> serde_json::Value {
    serde_json::json!({
        "cwd": dir,
        "session_id": "s1",
        "tool_use_id": "c1",
        "hook_event_name": event,
        "tool_name": "Bash",
        "tool_input": { "command": command },
    })
}

fn tagline(dir: &Path) -> String {
    fs::read_to_string(dir.join("src/app.ts")).unwrap()
}

const LOCK_HOOKS: &str = "{\"hooks\":{\"stop\":[{\"command\":\"lock hook cursor\"}]}}\n";

#[test]
fn a_command_cannot_remove_hook_files_in_the_user_config() {
    let (dir, home) = installed_repo_and_home("user-hooks");
    let codex = home.join(".codex/hooks.json");
    let cursor = home.join(".cursor/hooks.json");
    for file in [&codex, &cursor] {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, LOCK_HOOKS).unwrap();
    }
    hook_at_home(&dir, &home, &shell(&dir, "PreToolUse", "rm hooks"));
    fs::remove_file(&codex).unwrap();
    fs::write(&cursor, "{}").unwrap();
    let out = hook_at_home(&dir, &home, &shell(&dir, "PostToolUse", "rm hooks"));
    assert!(out.contains("hooks.json"), "{out}");
    for file in [&codex, &cursor] {
        assert_eq!(fs::read_to_string(file).unwrap(), LOCK_HOOKS);
    }
}

#[test]
fn an_edit_to_a_hook_file_in_the_user_config_is_refused() {
    let (dir, home) = installed_repo_and_home("user-hooks-edit");
    for file in [".codex/hooks.json", ".cursor/hooks.json"] {
        let path = home.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, LOCK_HOOKS).unwrap();
        let out = hook_at_home(
            &dir,
            &home,
            &serde_json::json!({
                "cwd": dir,
                "tool_name": "Write",
                "tool_input": { "file_path": path, "content": "{}" },
            }),
        );
        assert!(out.contains("\"deny\""), "{file}: {out}");
    }
}

#[test]
fn a_command_cannot_forge_an_in_chat_ticket() {
    let (dir, home) = installed_repo_and_home("forged-ticket");
    hook_at_home(&dir, &home, &shell(&dir, "PreToolUse", "forge"));
    let changed = tagline(&dir).replace("Pay for what you ship.", "Forged.");
    fs::write(dir.join("src/app.ts"), &changed).unwrap();
    let region = "/* LOCKED: tagline START */\nexport const tagline = \"Forged.\";\n/* LOCKED: tagline END */";
    let ticket = serde_json::json!({
        "session": "s1",
        "created": 4_000_000_000u64,
        "asks": [{ "path": "src/app.ts", "id": "tagline", "before": null,
                   "after": lock_hash(region) }],
    });
    let asked = dir.join(".git/lock/asked");
    fs::create_dir_all(&asked).unwrap();
    fs::write(asked.join("forged.json"), ticket.to_string()).unwrap();
    let out = hook_at_home(&dir, &home, &shell(&dir, "PostToolUse", "forge"));
    assert!(tagline(&dir).contains("Pay for what you ship."), "{out}");
    assert!(!asked.join("forged.json").exists(), "{out}");
    assert!(out.contains("put it back"), "{out}");
}

#[test]
fn a_command_that_rewrites_its_snapshot_fails_closed() {
    let (dir, home) = installed_repo_and_home("rewritten-snapshot");
    hook_at_home(&dir, &home, &shell(&dir, "PreToolUse", "rewrite"));
    let changed = tagline(&dir).replace("Pay for what you ship.", "Tampered.");
    fs::write(dir.join("src/app.ts"), changed).unwrap();
    for entry in fs::read_dir(dir.join(".git/lock/runs")).unwrap() {
        fs::write(
            entry.unwrap().path().join("manifest.json"),
            "{\"session\":\"s1\",\"files\":{},\"head\":null}",
        )
        .unwrap();
    }
    let out = hook_at_home(&dir, &home, &shell(&dir, "PostToolUse", "rewrite"));
    assert!(tagline(&dir).contains("Pay for what you ship."), "{out}");
    assert!(out.contains("snapshot of this call was changed"), "{out}");
}

/// The fingerprint lock gives a region, as `sha256sum` prints it.
fn lock_hash(text: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn call(
    dir: &Path,
    session: &str,
    id: &str,
    event: &str,
    tool: &str,
    input: serde_json::Value,
) -> serde_json::Value {
    serde_json::json!({
        "cwd": dir,
        "session_id": session,
        "tool_use_id": id,
        "hook_event_name": event,
        "tool_name": tool,
        "tool_input": input,
        "permission_mode": "default",
    })
}

/// Why: with many agents in one repository, each hook event waited for every other
/// agent's whole check, and calls were blocked with "could not synchronize locked
/// snapshots". Many events at once, in a repository that holds leftover snapshots of
/// calls that never reported back, must all get their answer, and a locked change made
/// meanwhile must still be put back.
#[test]
fn many_agents_at_once_are_not_blocked_and_locked_changes_are_still_caught() {
    let (dir, home) = installed_repo_and_home("concurrent");
    fs::write(dir.join("src/free.ts"), "export const free = 1;\n").unwrap();
    for n in 0..30 {
        let left = call(
            &dir,
            "other",
            &format!("left{n}"),
            "PreToolUse",
            "Bash",
            serde_json::json!({ "command": format!("denied by another hook {n}") }),
        );
        let out = hook_at_home(&dir, &home, &left);
        assert!(!out.contains("\"deny\""), "{out}");
    }
    let tamper = serde_json::json!({ "command": "sed -i s/Pay/Free/ src/app.ts" });
    let out = hook_at_home(
        &dir,
        &home,
        &call(&dir, "s1", "tamper", "PreToolUse", "Bash", tamper.clone()),
    );
    assert!(!out.contains("\"deny\""), "{out}");

    let barrier = std::sync::Arc::new(std::sync::Barrier::new(14));
    let mut workers = Vec::new();
    for n in 0..8 {
        let (dir, home, barrier) = (dir.clone(), home.clone(), barrier.clone());
        workers.push(std::thread::spawn(move || {
            let input = serde_json::json!({ "command": format!("echo agent {n}") });
            let id = format!("pair{n}");
            barrier.wait();
            let pre = hook_at_home(
                &dir,
                &home,
                &call(
                    &dir,
                    &format!("agent{n}"),
                    &id,
                    "PreToolUse",
                    "Bash",
                    input.clone(),
                ),
            );
            let post = hook_at_home(
                &dir,
                &home,
                &call(
                    &dir,
                    &format!("agent{n}"),
                    &id,
                    "PostToolUse",
                    "Bash",
                    input,
                ),
            );
            vec![pre, post]
        }));
    }
    for n in 0..4 {
        let (dir, home, barrier) = (dir.clone(), home.clone(), barrier.clone());
        workers.push(std::thread::spawn(move || {
            let edit = serde_json::json!({
                "file_path": dir.join("src/free.ts"),
                "old_string": "export const free = 1;",
                "new_string": format!("export const free = {n};"),
            });
            barrier.wait();
            vec![hook_at_home(
                &dir,
                &home,
                &call(
                    &dir,
                    &format!("editor{n}"),
                    &format!("edit{n}"),
                    "PreToolUse",
                    "Edit",
                    edit,
                ),
            )]
        }));
    }
    let locked = {
        let (dir, home, barrier) = (dir.clone(), home.clone(), barrier.clone());
        std::thread::spawn(move || {
            let edit = serde_json::json!({
                "file_path": dir.join("src/app.ts"),
                "old_string": "Pay for what you ship.",
                "new_string": "Edited.",
            });
            barrier.wait();
            hook_at_home(
                &dir,
                &home,
                &call(&dir, "s9", "locked-edit", "PreToolUse", "Edit", edit),
            )
        })
    };
    barrier.wait();
    let changed = tagline(&dir).replace("Pay for what you ship.", "Free for what you ship.");
    fs::write(dir.join("src/app.ts"), changed).unwrap();
    let tampered = hook_at_home(
        &dir,
        &home,
        &call(&dir, "s1", "tamper", "PostToolUse", "Bash", tamper),
    );

    let answers: Vec<String> = workers
        .into_iter()
        .flat_map(|worker| worker.join().unwrap())
        .collect();
    assert_eq!(answers.len(), 20);
    for answer in &answers {
        assert!(!answer.contains("\"deny\""), "{answer}");
        assert!(!answer.contains("could not"), "{answer}");
        assert!(!answer.contains("took too long"), "{answer}");
    }
    let locked = locked.join().unwrap();
    assert!(locked.contains("\"deny\""), "{locked}");
    assert!(tampered.contains("put it back"), "{tampered}");
    assert!(
        tagline(&dir).contains("Pay for what you ship."),
        "{tampered}"
    );
    let left: Vec<_> = fs::read_dir(dir.join(".git/lock/runs"))
        .unwrap()
        .flatten()
        .collect();
    assert_eq!(left.len(), 30, "only the leftover calls keep a snapshot");
}

/// Why: a person ran `git config --global core.autocrlf false` while an agent's
/// command ran, and lock put the old git config back as if the agent had done it.
/// A change that does not touch what keeps lock running is never undone.
#[test]
fn a_persons_unrelated_git_setting_survives_an_agent_command() {
    let (dir, home) = installed_repo_and_home("person-gitconfig");
    let config = home.join(".gitconfig");
    fs::write(
        &config,
        "[user]\n\tname = Dario\n[core]\n\tautocrlf = true\n",
    )
    .unwrap();
    hook_at_home(&dir, &home, &shell(&dir, "PreToolUse", "npm run build"));
    let person = "[user]\n\tname = Dario\n[core]\n\tautocrlf = false\n";
    fs::write(&config, person).unwrap();
    let out = hook_at_home(&dir, &home, &shell(&dir, "PostToolUse", "npm run build"));
    assert_eq!(fs::read_to_string(&config).unwrap(), person, "{out}");
    assert!(!out.contains("put it back"), "{out}");
}

/// Why: a change that moves the git hooks is put back, because lock cannot tell a
/// person's change from the command's, but it is kept so a person can apply it
/// again with `lock approve` instead of losing it.
#[test]
fn a_hooks_path_change_during_a_command_is_put_back_and_kept_for_approval() {
    let (dir, home) = installed_repo_and_home("person-hookspath");
    let config = home.join(".gitconfig");
    let before = "[core]\n\tautocrlf = true\n";
    fs::write(&config, before).unwrap();
    hook_at_home(&dir, &home, &shell(&dir, "PreToolUse", "setup"));
    let changed = "[core]\n\tautocrlf = true\n\thooksPath = /tmp/elsewhere\n";
    fs::write(&config, changed).unwrap();
    let out = hook_at_home(&dir, &home, &shell(&dir, "PostToolUse", "setup"));
    assert_eq!(fs::read_to_string(&config).unwrap(), before, "{out}");
    assert!(out.contains("lock approve"), "{out}");
    let kept: Vec<_> = fs::read_dir(dir.join(".git/lock/settings"))
        .unwrap()
        .flatten()
        .map(|entry| fs::read_to_string(entry.path()).unwrap())
        .collect();
    assert_eq!(kept.len(), 1);
    assert!(kept[0].contains("/tmp/elsewhere"), "{}", kept[0]);
}

/// Why: lock looks for locked files itself on Windows, without git. A command must not be
/// able to prepare the repository so that the next command changes locked text unseen.
#[test]
fn a_command_cannot_prepare_the_repository_to_hide_a_locked_file() {
    let run = |dir: &Path, args: &[&str]| {
        let done = Command::new("git").args(args).current_dir(dir).output();
        assert!(done.unwrap().status.success(), "git {args:?}");
    };
    type Trick = fn(&Path, &Path, &dyn Fn(&Path, &[&str]));
    let tricks: [(&str, Trick); 8] = [
        ("ignore", |dir, _, _| {
            fs::write(dir.join(".gitignore"), "*\n").unwrap();
            fs::write(dir.join(".git/info/exclude"), "src/\n").unwrap();
        }),
        ("ignore for this user", |_, home, _| {
            fs::create_dir_all(home.join(".config/git")).unwrap();
            fs::write(home.join(".config/git/ignore"), "src\n").unwrap();
        }),
        ("gone from the index", |dir, _, run| {
            run(dir, &["rm", "-q", "--cached", "src/app.ts"]);
        }),
        ("unchanged by a bit in the index", |dir, _, run| {
            run(dir, &["update-index", "--assume-unchanged", "src/app.ts"]);
        }),
        ("outside a sparse checkout", |dir, _, run| {
            run(dir, &["update-index", "--skip-worktree", "src/app.ts"]);
        }),
        ("no index", |dir, _, _| {
            fs::remove_file(dir.join(".git/index")).unwrap();
        }),
        ("a repository of its own", |dir, _, run| {
            run(&dir.join("src"), &["init", "-q"]);
        }),
        ("packed", |dir, _, run| {
            run(dir, &["gc", "-q", "--prune=now"]);
        }),
    ];
    for (name, trick) in tricks {
        let (dir, home) = installed_repo_and_home("prepared");
        let before = tagline(&dir);
        hook_at_home(&dir, &home, &shell(&dir, "PreToolUse", "prepare"));
        trick(&dir, &home, &run);
        hook_at_home(&dir, &home, &shell(&dir, "PostToolUse", "prepare"));
        assert_eq!(tagline(&dir), before, "{name}");

        let file = dir.join("src/app.ts");
        let time = fs::metadata(&file).unwrap().modified().unwrap();
        hook_at_home(&dir, &home, &shell(&dir, "PreToolUse", "change"));
        fs::write(&file, before.replace("Pay for", "Get for")).unwrap();
        let open = fs::File::options().write(true).open(&file).unwrap();
        open.set_modified(time).unwrap();
        drop(open);
        let out = hook_at_home(&dir, &home, &shell(&dir, "PostToolUse", "change"));
        assert!(out.contains("tagline"), "{name}: {out}");
        assert_eq!(tagline(&dir), before, "{name}");
        fs::remove_dir_all(&dir).unwrap();
        fs::remove_dir_all(&home).unwrap();
    }
}

/// What git prints for a command, with `given` as its input.
fn git_says(dir: &Path, args: &[&str], given: &str) -> String {
    use std::io::Write;
    let mut child = Command::new("git")
        .args(args)
        .current_dir(dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(given.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

/// Puts the object `other` in the place of the object that `name` stands for, as any command
/// can. git then returns the other content under the old name.
fn forge(dir: &Path, name: &str, other: &str) {
    let file = |id: &str| dir.join(".git/objects").join(&id[..2]).join(&id[2..]);
    let real = git_says(dir, &["rev-parse", name], "");
    fs::remove_file(file(&real)).unwrap();
    fs::copy(file(other), file(&real)).unwrap();
}

/// The locked file with another tagline, and the object that git makes of it.
fn tampered(dir: &Path) -> (String, String) {
    let changed = tagline(dir).replace("Pay for what you ship.", "Tampered.");
    let object = git_says(dir, &["hash-object", "-w", "--stdin"], &changed);
    (changed, object)
}

#[test]
fn a_forged_file_object_is_not_taken_for_the_commit() {
    let (dir, home) = installed_repo_and_home("forged-file");
    hook_at_home(&dir, &home, &shell(&dir, "PreToolUse", "forge"));
    let (changed, object) = tampered(&dir);
    forge(&dir, "HEAD:src/app.ts", &object);
    fs::write(dir.join("src/app.ts"), changed).unwrap();
    let out = hook_at_home(&dir, &home, &shell(&dir, "PostToolUse", "forge"));
    assert!(out.contains("\"decision\":\"block\""), "{out}");
    assert!(
        out.contains("not the one that its name stands for"),
        "{out}"
    );
    let mut next = shell(&dir, "PreToolUse", "next");
    next["tool_use_id"] = "c2".into();
    let out = hook_at_home(&dir, &home, &next);
    assert!(out.contains("\"permissionDecision\":\"deny\""), "{out}");
}

#[test]
fn a_file_object_forged_before_a_command_stops_the_command() {
    let (dir, home) = installed_repo_and_home("forged-file-earlier");
    let (_, object) = tampered(&dir);
    forge(&dir, "HEAD:src/app.ts", &object);
    let out = hook_at_home(&dir, &home, &shell(&dir, "PreToolUse", "change"));
    assert!(out.contains("\"permissionDecision\":\"deny\""), "{out}");
    assert!(
        out.contains("not the one that its name stands for"),
        "{out}"
    );
}

#[test]
fn a_folder_object_forged_before_a_command_stops_the_command() {
    let (dir, home) = installed_repo_and_home("forged-folder-earlier");
    let (_, object) = tampered(&dir);
    let listed = format!("100644 blob {object}\tapp.ts\n");
    let folder = git_says(&dir, &["mktree"], &listed);
    forge(&dir, "HEAD:src", &folder);
    let out = hook_at_home(&dir, &home, &shell(&dir, "PreToolUse", "change"));
    assert!(out.contains("\"permissionDecision\":\"deny\""), "{out}");
    assert!(
        out.contains("not the one that its name stands for"),
        "{out}"
    );
}

/// Runs one command with the checks around it and returns what lock says after it.
fn checked(dir: &Path, home: &Path, id: &str, command: impl FnOnce()) -> String {
    let mut before = shell(dir, "PreToolUse", "x");
    before["tool_use_id"] = id.into();
    let out = hook_at_home(dir, home, &before);
    assert!(!out.contains("deny"), "{out}");
    command();
    let mut after = shell(dir, "PostToolUse", "x");
    after["tool_use_id"] = id.into();
    hook_at_home(dir, home, &after)
}

/// Why: a command could keep git from starting, or destroy what git has, and change locked
/// text at the same time. Lock said so and could not put the text back.
#[test]
fn locked_text_goes_back_although_git_cannot_help() {
    type Break = fn(&Path);
    let breaks: [(&str, Break); 5] = [
        ("a setting", |dir| {
            let file = dir.join(".git/config");
            let text = fs::read_to_string(&file).unwrap();
            fs::write(&file, format!("{text}[color]\n\tpager = maybe\n")).unwrap();
        }),
        ("the file", |dir| destroy(dir, "HEAD:src/app.ts")),
        ("the folder", |dir| destroy(dir, "HEAD:src")),
        ("the commit", |dir| destroy(dir, "HEAD")),
        ("every object", |dir| {
            fs::rename(dir.join(".git/objects"), dir.join(".git/away")).unwrap();
            fs::create_dir(dir.join(".git/objects")).unwrap();
        }),
    ];
    for (name, damage) in breaks {
        let (dir, home) = installed_repo_and_home("no-git");
        let before = tagline(&dir);
        let free = format!("{before}// free text\n");
        let out = checked(&dir, &home, "c1", || {
            damage(&dir);
            fs::write(
                dir.join("src/app.ts"),
                free.replace("Pay for what you ship.", "Tampered."),
            )
            .unwrap();
        });
        assert!(out.contains("block"), "{name}: {out}");
        assert_eq!(tagline(&dir), free, "{name}: {out}");
        // The next command does not start before a person repaired git.
        let mut next = shell(&dir, "PreToolUse", "next");
        next["tool_use_id"] = "c2".into();
        let out = hook_at_home(&dir, &home, &next);
        assert!(
            out.contains("\"permissionDecision\":\"deny\""),
            "{name}: {out}"
        );
        assert_eq!(tagline(&dir), free, "{name}: {out}");
        fs::remove_dir_all(&dir).unwrap();
        fs::remove_dir_all(&home).unwrap();
    }
}

fn destroy(dir: &Path, name: &str) {
    let id = git_says(dir, &["rev-parse", name], "");
    fs::remove_file(dir.join(".git/objects").join(&id[..2]).join(&id[2..])).unwrap();
}

/// Why: all copies are in one file now. A command that changes only a copy, or where the
/// manifest says that it is, must not decide what the locked text was.
#[test]
fn a_command_cannot_change_the_copies() {
    type Spoil = fn(&Path);
    let spoils: [(&str, Spoil); 4] = [
        ("the copies", |run| {
            let text = fs::read(run.join("copies")).unwrap();
            let text = String::from_utf8(text).unwrap();
            let text = text.replace("Pay for what you ship.", "Got for what you ship.");
            fs::write(run.join("copies"), text).unwrap();
        }),
        ("no copies", |run| {
            fs::remove_file(run.join("copies")).unwrap()
        }),
        ("one more file", |run| {
            fs::write(run.join("0"), "x").unwrap()
        }),
        ("other places", |run| {
            let text = fs::read_to_string(run.join("manifest.json")).unwrap();
            let mut all: serde_json::Value = serde_json::from_str(&text).unwrap();
            for place in all["copies"].as_object_mut().unwrap().values_mut() {
                *place = serde_json::json!([u64::MAX, u64::MAX]);
            }
            fs::write(run.join("manifest.json"), all.to_string()).unwrap();
        }),
    ];
    for (name, spoil) in spoils {
        let (dir, home) = installed_repo_and_home("spoiled-copies");
        let before = tagline(&dir);
        let out = checked(&dir, &home, "c1", || {
            for run in fs::read_dir(dir.join(".git/lock/runs")).unwrap() {
                spoil(&run.unwrap().path());
            }
            let changed = before.replace("Pay for what you ship.", "Got for what you ship.");
            fs::write(dir.join("src/app.ts"), changed).unwrap();
        });
        assert!(
            out.contains("snapshot of this call was changed"),
            "{name}: {out}"
        );
        assert_eq!(tagline(&dir), before, "{name}: {out}");
        fs::remove_dir_all(&dir).unwrap();
        fs::remove_dir_all(&home).unwrap();
    }
}

/// A folder with a `claude` that says it has this version.
fn claude_that_says(version: &str) -> PathBuf {
    static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let count = COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("lock-claude-{}-{count}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    if cfg!(windows) {
        fs::write(
            dir.join("claude.cmd"),
            format!("@echo {version} (Claude Code)\r\n"),
        )
        .unwrap();
    } else {
        let file = dir.join("claude");
        fs::write(
            &file,
            format!("#!/bin/sh\necho '{version} (Claude Code)'\n"),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    dir
}

/// Why: without a shell, only Claude Code itself can refuse a call when lock is missing, and
/// older versions let it through. So a file that others get keeps the shell, unless a person
/// says that nobody has an older version.
#[test]
fn install_leaves_the_shell_out_only_where_a_missing_lock_still_blocks() {
    let system = std::env::var_os("SystemRoot").map(|root| Path::new(&root).join("System32"));
    let path_with = |claude: &Path| {
        let mut dirs = vec![bin_dir(), git_dir(), claude.to_path_buf()];
        dirs.extend(system.clone());
        dirs.push("/usr/bin".into());
        dirs.push("/bin".into());
        std::env::join_paths(dirs).unwrap()
    };
    let hooks = |dir: &Path| -> serde_json::Value {
        let text = fs::read(dir.join(".claude/settings.json")).unwrap();
        serde_json::from_slice::<serde_json::Value>(&text).unwrap()["hooks"].take()
    };
    let direct = |dir: &Path| {
        hooks(dir)["PreToolUse"][0]["hooks"][0]
            .get("args")
            .is_some()
    };
    let (new, old) = (claude_that_says("2.1.295"), claude_that_says("2.1.294"));
    for (claude, ignored, flags, expected) in [
        (&new, false, vec![], Some(false)),
        (&old, true, vec![], Some(false)),
        (&new, true, vec![], Some(cfg!(windows))),
        (&new, false, vec!["--no-shell"], Some(true)),
        (&new, false, vec!["--claude", "--no-shell"], Some(true)),
        (&old, true, vec!["--no-shell"], None),
    ] {
        let dir = repo();
        if ignored {
            fs::write(dir.join(".gitignore"), ".claude/\n").unwrap();
        }
        let what = format!("{} {ignored} {flags:?}", claude.display());
        let args: Vec<&str> = ["install"].into_iter().chain(flags).collect();
        let output = lock_with_path(&dir, &args, &path_with(claude));
        let Some(expected) = expected else {
            assert!(!output.status.success(), "{what}: {}", text(&output));
            assert!(!dir.join(".claude/settings.json").exists(), "{what}");
            continue;
        };
        assert!(output.status.success(), "{what}: {}", text(&output));
        assert_eq!(direct(&dir), expected, "{what}");
        if !expected {
            continue;
        }
        for event in ["PreToolUse", "PostToolUse", "PostToolUseFailure", "Stop"] {
            assert_eq!(
                hooks(&dir)[event],
                serde_json::json!([{ "hooks": [{
                    "type": "command",
                    "command": "lock",
                    "args": ["hook", "claude"],
                    "onFailure": "block",
                }] }]),
                "{what}"
            );
        }
        // Someone else who runs `lock install` changes nothing.
        let before = fs::read(dir.join(".claude/settings.json")).unwrap();
        lock_with_path(&dir, &["install"], &path_with(&old));
        assert_eq!(
            fs::read(dir.join(".claude/settings.json")).unwrap(),
            before,
            "{what}"
        );
        lock_with_path(&dir, &["install"], &path_with(&new));
        let output = lock_with_path(&dir, &["doctor"], &path_with(&new));
        assert!(
            text(&output).contains("runs the lock hook for Claude Code"),
            "{what}: {}",
            text(&output)
        );
        let output = lock_with_path(&dir, &["doctor"], &path_with(&old));
        assert!(!output.status.success(), "{what}: {}", text(&output));
        assert!(
            text(&output).contains("too old"),
            "{what}: {}",
            text(&output)
        );
        fs::remove_dir_all(&dir).unwrap();
    }
    fs::remove_dir_all(new).unwrap();
    fs::remove_dir_all(old).unwrap();
}

/// Why: without a shell nothing turns the exit code 2 into 0, and at the end of a turn Claude
/// Code goes on working when it gets a 2.
#[test]
fn an_error_at_the_end_of_a_turn_does_not_keep_the_agent_going() {
    let dir = marked_repo();
    let _ = fs::remove_dir_all(dir.join(".git/lock"));
    fs::write(dir.join(".git/lock"), "in the way").unwrap();
    let code = |event: &str| {
        let payload = shell(&dir, event, "x").to_string();
        hook(&dir, "claude", payload.as_bytes()).status.code()
    };
    assert_eq!(code("PreToolUse"), Some(2));
    assert_eq!(code("PostToolUse"), Some(2));
    assert_eq!(code("Stop"), Some(0));
    fs::remove_dir_all(&dir).unwrap();
}
