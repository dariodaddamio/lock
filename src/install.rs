//! `lock install`: registers the agent hook with Claude Code, Codex, and Cursor, before
//! and after each tool call and at the end of each turn. It adds the staged check to
//! the git pre-commit hook. Running it again changes nothing.
//!
//! Cursor runs its hooks in PowerShell on Windows and in a POSIX shell elsewhere, and one
//! file serves both. The command for the checks before a call ends in a part that only a
//! POSIX shell runs: it answers with the place to get lock when lock is missing. To
//! PowerShell that part is a comment, from `<#` to `#>`, so there a missing lock gives only
//! the error of PowerShell. A POSIX shell runs the words between the
//! backticks as a command, which is only a comment and gives nothing.
//!
//! Claude Code starts Git Bash for a command on Windows, which takes longer than the check. It
//! can also start lock itself, see `no_shell_hook`. Codex and Cursor cannot.

use crate::paths::slash;
use crate::regions::hash;
use crate::repo::{git, git_text, read_disk};
use serde_json::{Map, Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The hook files that `lock install` writes for each agent, as the agent's name and
/// the path from the repository root.
pub(crate) const AGENT_FILES: [(&str, &str); 3] = [
    ("Claude Code", ".claude/settings.json"),
    ("Codex", ".codex/hooks.json"),
    ("Cursor", ".cursor/hooks.json"),
];

const HOME: &str = "https://github.com/dariodaddamio/lock";

/// Exit code 2 is what makes Claude Code block the call, so a missing binary blocks
/// edits instead of letting them through unchecked. At the end of a turn exit code 2
/// would keep the agent going, so that hook never uses it. Codex runs hooks in Windows
/// PowerShell on Windows and in a POSIX shell elsewhere, so its command is the one
/// form that both shells run.
fn hook_command(host: &str, event: &str) -> String {
    if host == "codex" {
        return format!("lock hook {host}");
    }
    if event == "Stop" {
        return format!("command -v lock >/dev/null 2>&1 && lock hook {host}; exit 0");
    }
    format!(
        "command -v lock >/dev/null 2>&1 || {{ echo 'lock is not installed, so edits are blocked. Install it: {HOME}' >&2; exit 2; }}; lock hook {host}"
    )
}

/// The first Claude Code that blocks a call when a hook with `onFailure` cannot start.
const BLOCKS_ON_FAILURE: [u64; 3] = [2, 1, 295];

/// The hook for Claude Code without a shell. When lock is missing, Claude Code itself blocks
/// the call. A version before 2.1.295 lets the call through, and one before 2.1.139 starts lock
/// without the arguments, so this form is only for files that no older version reads.
fn no_shell_hook() -> Value {
    json!({ "type": "command", "command": "lock", "args": ["hook", "claude"], "onFailure": "block" })
}

/// The version in what `claude --version` prints, such as `2.1.358 (Claude Code)`.
fn version_in(text: &str) -> Option<[u64; 3]> {
    let mut numbers = text.split_whitespace().next()?.split('.');
    let mut number = || numbers.next()?.parse().ok();
    let version = [number()?, number()?, number()?];
    numbers.next().is_none().then_some(version)
}

/// Whether the Claude Code on this computer blocks a call when lock is missing. `None` when it
/// does not say its version.
pub(crate) fn blocks_on_failure() -> Option<bool> {
    // npm installs a script instead of a program.
    let said = ["claude", "claude.cmd"].into_iter().find_map(|name| {
        let mut command = Command::new(name);
        let output = command.arg("--version").stdin(Stdio::null()).output();
        output.ok().filter(|output| output.status.success())
    })?;
    Some(version_in(&String::from_utf8_lossy(&said.stdout))? >= BLOCKS_ON_FAILURE)
}

fn read_json(path: &Path) -> Result<Value, String> {
    match fs::read(path) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).map_err(|error| format!("{}: {error}", path.display()))
        }
        Err(_) => Ok(json!({})),
    }
}

fn write_json(path: &Path, value: &Value) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    }
    fs::write(path, format!("{value:#}\n")).map_err(|error| error.to_string())
}

fn object(value: &mut Value) -> Result<&mut Map<String, Value>, String> {
    if value.is_null() {
        *value = json!({});
    }
    value
        .as_object_mut()
        .ok_or_else(|| "expected a JSON object".to_string())
}

/// Whether an entry of a hook file is known to run lock for every tool call and to block
/// the call when lock says so. Text around the command, a matcher for some tools, or a
/// short timeout can each keep lock from running or from blocking.
pub(crate) fn runs_lock(entry: &Value, host: &str, event: &str) -> bool {
    let known = [
        if host == "cursor" {
            cursor_command()
        } else {
            hook_command(host, event)
        },
        format!("lock hook {host}"),
    ];
    let fits = |hook: &Value, more: &[&str]| {
        hook.as_object().is_some_and(|hook| {
            hook.iter().all(|(key, value)| match key.as_str() {
                "type" => value == "command",
                "command" => value
                    .as_str()
                    .is_some_and(|command| known.iter().any(|form| form == command)),
                "timeout" => value.as_u64().is_some_and(|seconds| seconds >= 60),
                "matcher" => matches!(value.as_str(), Some("" | "*")),
                "failClosed" => value.is_boolean(),
                "onFailure" => value == "block",
                other => more.contains(&other),
            })
        })
    };
    if host == "cursor" {
        return entry.get("command").is_some() && fits(entry, &[]);
    }
    let runs = |hook: &Value| {
        let mut hook = hook.clone();
        let more = hook.as_object_mut().map(|hook| {
            let timeout = hook.remove("timeout");
            hook.remove("statusMessage");
            timeout
        });
        let slow = more
            .flatten()
            .is_none_or(|limit| limit.as_u64() >= Some(60));
        host == "claude" && slow && hook == no_shell_hook()
    };
    fits(entry, &["hooks"])
        && entry
            .get("hooks")
            .and_then(Value::as_array)
            .is_some_and(|hooks| {
                hooks.iter().any(|hook| {
                    hook.get("command").is_some() && fits(hook, &["statusMessage"]) || runs(hook)
                })
            })
}

pub(crate) fn mentions_lock(entries: &Value) -> bool {
    entries.to_string().contains("lock hook") || has_no_shell_hook(entries)
}

/// Whether lock is started without a shell somewhere in here.
pub(crate) fn has_no_shell_hook(entries: &Value) -> bool {
    match entries {
        Value::Array(items) => items.iter().any(has_no_shell_hook),
        Value::Object(map) => {
            let is_lock = |command: &str| {
                let name = command.rsplit(['/', '\\']).next().unwrap_or(command);
                matches!(name, "lock" | "lock.exe")
            };
            map.get("command")
                .and_then(Value::as_str)
                .is_some_and(is_lock)
                && map.get("args").and_then(|args| args.get(0)) == Some(&json!("hook"))
                || map.values().any(has_no_shell_hook)
        }
        _ => false,
    }
}

/// Claude Code and Codex read the same hook shape. Each entry is an event and a
/// matcher, which is `None` for events without tools.
fn agent_hooks(
    root: &Path,
    file: &str,
    entries: &[(&str, Option<&str>)],
    host: &str,
    no_shell: bool,
) -> Result<String, String> {
    let path = root.join(file);
    let mut settings = read_json(&path)?;
    let hooks = object(object(&mut settings)?.entry("hooks").or_insert(json!({})))?;
    let mut changed = false;
    for (event, matcher) in entries {
        let list = hooks
            .entry(*event)
            .or_insert(json!([]))
            .as_array_mut()
            .ok_or_else(|| format!("{event} must be a list"))?;
        let hook = match no_shell {
            true => no_shell_hook(),
            false => json!({ "type": "command", "command": hook_command(host, event) }),
        };
        let mut entry = json!({ "hooks": [hook] });
        if let Some(matcher) = matcher {
            entry["matcher"] = json!(matcher);
        }
        // An entry from an older lock is brought up to date in place.
        match list.iter_mut().find(|existing| mentions_lock(existing)) {
            Some(existing) if *existing == entry => {}
            // Someone chose this form for everyone who has the file.
            Some(existing)
                if host == "claude" && *existing == json!({ "hooks": [no_shell_hook()] }) => {}
            Some(existing) => {
                *existing = entry;
                changed = true;
            }
            None => {
                list.push(entry);
                changed = true;
            }
        }
    }
    if !changed {
        return Ok(format!("{file} already runs the lock hook."));
    }
    write_json(&path, &settings)?;
    Ok(format!("Added the lock hook to {file}."))
}

/// Every tool goes through the hook: edits are checked before they run, and any other
/// tool that can write, such as a shell or an MCP tool, is checked by what it changed.
fn agent(root: &Path, host: &str, no_shell: bool) -> Result<String, String> {
    let (host, file) = [
        ("claude", ".claude/settings.json"),
        ("codex", ".codex/hooks.json"),
    ]
    .into_iter()
    .find(|(name, _)| *name == host)
    .ok_or_else(|| format!("unknown agent: {host}"))?;
    // Claude Code reports a failed tool call as PostToolUseFailure instead of
    // PostToolUse, so lock checks those too. Codex has no such event, and its hook file
    // stays unchanged, because Codex stops running hooks that changed until a person
    // trusts them again. Its failed commands are checked at Stop.
    let events: &[(&str, Option<&str>)] = if host == "claude" {
        &[
            ("PreToolUse", None),
            ("PostToolUse", None),
            ("PostToolUseFailure", None),
            ("Stop", None),
        ]
    } else {
        &[("PreToolUse", None), ("PostToolUse", None), ("Stop", None)]
    };
    agent_hooks(root, file, events, host, no_shell)
}

/// Whether Claude Code should start lock without a shell. Only Windows gains from it. `asked`
/// is the flag `--no-shell`, with which a person says that everyone who has the file uses a
/// version that blocks when lock is missing. Without it, only a file that git ignores counts:
/// nobody else gets that one.
fn wants_no_shell(root: &Path, asked: bool) -> Result<bool, String> {
    if !cfg!(windows) && !asked {
        return Ok(false);
    }
    let [(_, file), ..] = AGENT_FILES;
    let private = || git(root, &["check-ignore", "-q", "--", file]).is_ok();
    match (asked, asked || private()) {
        (_, false) => Ok(false),
        (false, true) => Ok(blocks_on_failure() == Some(true)),
        (true, _) => match blocks_on_failure() {
            Some(true) => Ok(true),
            Some(false) => Err("--no-shell needs Claude Code 2.1.295 or later: an older one runs commands and edits unchecked when lock is missing. Update it with `claude update`".into()),
            None => Err("--no-shell needs Claude Code 2.1.295 or later, and `claude --version` does not say which one is installed".into()),
        },
    }
}

fn cursor_command() -> String {
    let deny = json!({
        "permission": "deny",
        "user_message": format!("lock is not installed, so this call is blocked. Install it: {HOME}"),
        "agent_message": format!("lock is not installed, so this call is blocked. Ask the user to install it: {HOME}"),
    });
    format!(
        "lock hook cursor `# <#` || {{ command -v lock >/dev/null 2>&1 && exit 2; echo '{deny}'; }} #>"
    )
}

fn cursor(root: &Path) -> Result<String, String> {
    let path = root.join(".cursor/hooks.json");
    let mut config = read_json(&path)?;
    let top = object(&mut config)?;
    top.entry("version").or_insert(json!(1));
    let hooks = object(top.entry("hooks").or_insert(json!({})))?;
    let mut added = false;
    // The checks before a call fail closed. The ones after a command and at the end of
    // a turn cannot stop anything, so they only repair and report.
    for (event, fail_closed) in [
        ("preToolUse", true),
        ("beforeShellExecution", true),
        ("postToolUse", false),
        ("postToolUseFailure", false),
        ("stop", false),
    ] {
        let list = hooks
            .entry(event)
            .or_insert(json!([]))
            .as_array_mut()
            .ok_or_else(|| format!("{event} must be a list"))?;
        let entry = if fail_closed {
            json!({ "command": cursor_command(), "failClosed": true })
        } else {
            json!({ "command": "lock hook cursor" })
        };
        // An entry from an older lock, such as one limited to some tools, is replaced.
        match list.iter_mut().find(|existing| mentions_lock(existing)) {
            Some(existing) if *existing == entry => {}
            Some(existing) => {
                *existing = entry;
                added = true;
            }
            None => {
                list.push(entry);
                added = true;
            }
        }
    }
    // Older installs also ran the hook on `afterShellExecution`, which `postToolUse`
    // replaces because only it can pass a message to the agent.
    if let Some(list) = hooks
        .get_mut("afterShellExecution")
        .and_then(Value::as_array_mut)
        && list.iter().any(mentions_lock)
    {
        list.retain(|entry| !mentions_lock(entry));
        if list.is_empty() {
            hooks.remove("afterShellExecution");
        }
        added = true;
    }
    if !added {
        return Ok(".cursor/hooks.json already runs the lock hook.".into());
    }
    write_json(&path, &config)?;
    Ok("Added the lock hook to .cursor/hooks.json.".into())
}

/// A path as the person reads it: from the repository root, with forward slashes.
fn shown(root: &Path, path: &Path) -> String {
    let text = slash(&path.to_string_lossy());
    let base = slash(&root.to_string_lossy());
    text.strip_prefix(&format!("{}/", base.trim_end_matches('/')))
        .map_or(text.clone(), str::to_string)
}

/// The directory that holds this clone's git hooks.
pub(crate) fn git_hooks_dir(root: &Path) -> Result<PathBuf, String> {
    Ok(
        match git_text(root, &["config", "--type=path", "core.hooksPath"]) {
            Ok(custom) if !custom.is_empty() => root.join(custom),
            _ => root.join(git_text(root, &["rev-parse", "--git-path", "hooks"])?),
        },
    )
}

/// The line that `lock install` adds to the pre-commit hook.
pub(crate) fn git_hook_line() -> String {
    format!(
        "{{ command -v lock >/dev/null 2>&1 || {{ echo 'lock is not installed: {HOME}' >&2; exit 1; }}; lock check --staged || exit 1; }} # lock"
    )
}

/// The script that git ends up running before a commit. Husky 9 fills its folder `_` with
/// generated hooks that call the script of the same name one folder up. That script is the
/// one people write and commit, and the generated files are Husky's own.
pub(crate) fn commit_script(hooks: &Path) -> PathBuf {
    husky_scripts(hooks).unwrap_or(hooks).join("pre-commit")
}

/// The folder with the scripts of Husky 9, when `hooks` is the one that it generates.
pub(crate) fn husky_scripts(hooks: &Path) -> Option<&Path> {
    let scripts = hooks.parent()?;
    let named = |path: &Path, name: &str| path.file_name().is_some_and(|found| found == name);
    (named(hooks, "_") && (hooks.join("h").is_file() || named(scripts, ".husky")))
        .then_some(scripts)
}

fn idle(line: &str) -> bool {
    line.trim().is_empty() || line.trim_start().starts_with('#')
}

/// Whether a line of a commit script is the lock check and stops the commit when it
/// fails. `stops` says that the script runs under `sh -e`, where a command that fails
/// ends it. `rest` is what comes after the line.
fn is_check(line: &str, stops: bool, rest: &str) -> bool {
    if line.trim_end() == git_hook_line() {
        return true;
    }
    let command = line.trim().split(" #").next().unwrap_or_default();
    let (check, otherwise) = match command.split_once("||") {
        Some((check, otherwise)) => (check, Some(otherwise.trim())),
        None => (command, None),
    };
    let blocks = match otherwise {
        None => stops || rest.lines().all(idle),
        Some(exit) => matches!(exit, "exit" | "exit 1" | "exit $?" | "exit \"$?\""),
    };
    // A shell passes the return of a Windows line ending on as part of the option.
    check.trim() == "lock check --staged" && blocks && !line.contains('\r')
}

/// The beginning of a commit script up to the line with the lock check, or `None` when
/// there is no such line. It says where the check is, so that agents leave it alone, and
/// not that the check runs; see `runs_check`.
pub(crate) fn up_to_check(script: &str, stops: bool) -> Option<&str> {
    let mut end = 0;
    for line in script.split_inclusive('\n') {
        end += line.len();
        if is_check(line, stops, &script[end..]) {
            return Some(&script[..end]);
        }
    }
    None
}

/// Whether a commit script is known to run the lock check. Any command before the check
/// could end the script, skip the check or give `lock` another meaning, so only comments
/// and shell options may stand there.
pub(crate) fn runs_check(script: &str, husky: bool) -> bool {
    let mut stops = husky;
    let mut end = 0;
    for line in script.split_inclusive('\n') {
        // Husky passes the script to `sh -e` itself.
        if end == 0 && !husky && line.starts_with("#!") && !is_shell(line) {
            return false;
        }
        end += line.len();
        match line.trim() {
            _ if is_check(line, stops, &script[end..]) => return true,
            "set -e" | "set -eu" | "set -ue" | "set -euo pipefail" => stops = true,
            "set -u" => {}
            _ if idle(line) => {}
            _ => return false,
        }
    }
    false
}

/// Whether the first line of a script starts a shell that runs every line.
fn is_shell(line: &str) -> bool {
    let mut words = line.trim_start_matches("#!").split_whitespace();
    let mut named = || words.next()?.rsplit('/').next();
    let mut shell = named();
    if shell == Some("env") {
        shell = named();
    }
    matches!(shell, Some("sh" | "bash" | "dash" | "zsh" | "ksh"))
        && words.all(|option| matches!(option, "-e" | "-u" | "-eu"))
}

/// Whether git can start a hook. On Unix it skips one that is not executable.
pub(crate) fn can_start(hook: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(hook).is_ok_and(|found| found.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    hook.is_file()
}

/// Fingerprints of the file `h` that each version of Husky 9 generates, without comments
/// and empty lines: 9.0.1, 9.0.2, 9.0.6, 9.0.7, 9.0.11, 9.1.0, 9.1.2 and 9.1.3.
const HUSKY_RUNNERS: [&str; 8] = [
    "b4b605f02218e49f92d437c0a447422cf962979c9805ec0722fd73bb12fc14ca",
    "4cfec33fb6483d59ef799858e8ae5df0dfc98454ea386145c8382024076e9566",
    "0ee76fc9c7a5dbce7cede4a7c6d99683c5e817164d5d86366541f008577daaa1",
    "60898241f581d3f63d82dc61e43edbebcce35969496d446eadc3fba0854963ad",
    "38db74aaa760471c57f52d64b89894a2a66098045068776c01fdde3518cdf8fb",
    "035106e41eb342267fe34024d2aaebf81588523b28d46714283a273f62abdfa5",
    "b4d32bb43592bfdc3a4077f47985f69777539e69ed16907148044b1d2b54f6ea",
    "237b908c80bcad80439474bb49def6559697dbabee6cb2d6f6c969f354886d81",
];

/// Whether the files that Husky generated in `hooks` run the script that people write.
pub(crate) fn husky_runs(hooks: &Path) -> bool {
    let code = |name: &str| -> Option<String> {
        let text = fs::read_to_string(hooks.join(name)).ok()?;
        let lines = text.split('\n').filter(|line| !idle(line));
        let lines: Vec<&str> = lines.map(|line| line.trim_matches([' ', '\t'])).collect();
        text.starts_with("#!/usr/bin/env sh\n")
            .then(|| lines.join("\n"))
    };
    let calls = [". \"$(dirname \"$0\")/h\"", ". \"${0%/*}/h\""];
    can_start(&hooks.join("pre-commit"))
        && code("pre-commit").is_some_and(|code| calls.contains(&code.as_str()))
        && code("h").is_some_and(|code| HUSKY_RUNNERS.contains(&hash(code.as_bytes()).as_str()))
}

/// Whether Husky may be turned off on this machine: by the environment, or by the file
/// that it runs before each hook.
pub(crate) fn husky_off() -> bool {
    std::env::var("HUSKY").is_ok_and(|value| value == "0")
        || crate::guard::husky_settings()
            .and_then(|file| fs::read(file).ok())
            .is_some_and(|bytes| {
                String::from_utf8_lossy(&bytes)
                    .lines()
                    .filter(|line| !idle(line))
                    .any(|line| line.contains("HUSKY") || line.contains("exit"))
            })
}

/// Whether a change to a Husky script leaves the lock check as it is. Agents may edit
/// these scripts like other files of the repository, but not the check or what runs
/// before it.
pub(crate) fn keeps_check(before: Option<&str>, after: Option<&str>) -> bool {
    let checked =
        |script: Option<&str>| up_to_check(script.unwrap_or_default(), true).map(str::to_string);
    checked(before).is_none() || checked(before) == checked(after)
}

/// Adds the lock check when the commit script has none. For a repair after an agent
/// command, which leaves a script that a person arranged as it is.
pub(crate) fn keep_git_hook(root: &Path) -> Result<(), String> {
    let dir = git_hooks_dir(root)?;
    let husky = husky_scripts(&dir).is_some();
    let script = read_disk(&commit_script(&dir))?.unwrap_or_default();
    if up_to_check(&String::from_utf8_lossy(&script), husky).is_none() {
        ensure_git_hook(root)?;
    }
    Ok(())
}

pub(crate) fn ensure_git_hook(root: &Path) -> Result<String, String> {
    let dir = git_hooks_dir(root)?;
    let husky = husky_scripts(&dir).is_some();
    let hook = commit_script(&dir);
    if husky {
        remove_lock_lines(&dir.join("pre-commit"))?;
    }
    let line = git_hook_line();
    let start = if husky { "" } else { "#!/bin/sh\n" };
    let current = match read_disk(&hook)? {
        None => start.to_string(),
        Some(bytes) => String::from_utf8(bytes).unwrap_or_else(|_| "#!not text".into()),
    };
    if !husky && current.starts_with("#!") && !is_shell(current.lines().next().unwrap_or_default())
    {
        return Ok(format!(
            "{} is not a shell script that lock knows, so lock did not change it, and the commit check is not verified. Make it run `lock check --staged` first, and stop the commit when that fails.",
            shown(root, &hook)
        ));
    }
    let executable = |hook: &Path| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(hook, fs::Permissions::from_mode(0o755));
        }
        #[cfg(not(unix))]
        let _ = hook;
    };
    if runs_check(&current, husky) {
        if !husky && !can_start(&hook) {
            executable(&hook);
        }
        return Ok("The pre-commit hook already runs the lock check.".into());
    }
    // The check goes before every command, because one of them could end the script. An
    // older lock line is replaced, so the hook always runs the current check.
    let kept: Vec<&str> = current
        .lines()
        .filter(|existing| !existing.ends_with("# lock"))
        .collect();
    let first = kept.iter().take_while(|row| row.starts_with('#')).count();
    let text = [&kept[..first], &[line.as_str()], &kept[first..]]
        .concat()
        .join("\n");
    fs::create_dir_all(hook.parent().unwrap_or(&dir)).map_err(|error| error.to_string())?;
    fs::write(&hook, format!("{}\n", text.trim_end())).map_err(|error| error.to_string())?;
    executable(&hook);
    Ok(format!(
        "Added the lock check to {}.{}",
        shown(root, &hook),
        if husky {
            " Commit this file, and every clone that runs Husky gets the check."
        } else {
            ""
        }
    ))
}

fn remove_lock_lines(hook: &Path) -> Result<bool, String> {
    let Ok(current) = fs::read_to_string(hook) else {
        return Ok(false);
    };
    let kept: Vec<&str> = current
        .lines()
        .filter(|line| !line.ends_with("# lock"))
        .collect();
    if kept.len() == current.lines().count() {
        return Ok(false);
    }
    if kept
        .iter()
        .all(|line| line.trim().is_empty() || line.starts_with("#!"))
    {
        fs::remove_file(hook)
    } else {
        fs::write(hook, format!("{}\n", kept.join("\n")))
    }
    .map_err(|error| error.to_string())?;
    Ok(true)
}

/// Takes the lock entries out of one agent's hook settings. A file that held nothing
/// else is removed.
fn remove_agent_hooks(root: &Path, file: &str) -> Result<Option<String>, String> {
    let path = root.join(file);
    if !path.exists() {
        return Ok(None);
    }
    let mut settings = read_json(&path)?;
    let Some(hooks) = settings.get_mut("hooks").and_then(Value::as_object_mut) else {
        return Ok(None);
    };
    let before = hooks.clone();
    for list in hooks.values_mut() {
        if let Some(entries) = list.as_array_mut() {
            entries.retain(|entry| !mentions_lock(entry));
        }
    }
    hooks.retain(|_, list| list.as_array().is_none_or(|entries| !entries.is_empty()));
    if *hooks == before {
        return Ok(None);
    }
    let empty = hooks.is_empty();
    let top = object(&mut settings)?;
    if empty {
        top.remove("hooks");
    }
    let only_version = top.keys().all(|key| key == "version");
    if only_version {
        fs::remove_file(&path).map_err(|error| error.to_string())?;
        // The folder was made for this file; a folder with other files stays.
        if let Some(dir) = path.parent() {
            let _ = fs::remove_dir(dir);
        }
        return Ok(Some(format!(
            "Removed {file}, which held only the lock hook."
        )));
    }
    write_json(&path, &settings)?;
    Ok(Some(format!("Removed the lock hook from {file}.")))
}

fn remove_git_hook(root: &Path) -> Result<Vec<String>, String> {
    let dir = git_hooks_dir(root)?;
    let mut done = Vec::new();
    let mut hooks = vec![commit_script(&dir), dir.join("pre-commit")];
    hooks.dedup();
    for hook in hooks {
        if remove_lock_lines(&hook)? {
            done.push(if hook.exists() {
                format!("Removed the lock check from {}.", shown(root, &hook))
            } else {
                format!("Removed {}.", shown(root, &hook))
            });
        }
    }
    Ok(done)
}

/// `lock uninstall`: takes every hook that `lock install` added out of this clone. Lock
/// markers and `.locks/` stay, so `lock install` brings the protection back. Only a
/// person at a terminal can run it, like `lock approve`.
pub fn uninstall() -> Result<i32, String> {
    crate::approve::require_person("lock uninstall")?;
    let root = git_text(
        &std::env::current_dir().map_err(|e| e.to_string())?,
        &["rev-parse", "--show-toplevel"],
    )
    .map_err(|_| "run lock uninstall inside a git repository".to_string())?;
    let root = Path::new(&root);
    let mut done = Vec::new();
    for file in [
        ".claude/settings.json",
        ".codex/hooks.json",
        ".cursor/hooks.json",
    ] {
        done.extend(remove_agent_hooks(root, file)?);
    }
    done.extend(remove_git_hook(root)?);
    if done.is_empty() {
        println!("lock: this clone has no lock hooks.");
    }
    for line in done {
        println!("lock: {line}");
    }
    println!(
        "lock: the lock markers and .locks/ stay in the repository. Run `lock install` to protect them again."
    );
    Ok(0)
}

pub fn run(flags: &[String]) -> Result<i32, String> {
    let Ok(root) = git_text(
        &std::env::current_dir().map_err(|e| e.to_string())?,
        &["rev-parse", "--show-toplevel"],
    ) else {
        // Package installs also run outside a clone, for example in a deploy build.
        println!("lock: not inside a git repository, so there is nothing to install.");
        return Ok(0);
    };
    let root = Path::new(&root);
    let asked = flags.iter().any(|flag| flag == "--no-shell");
    let all = flags.iter().all(|flag| flag == "--no-shell");
    let wants = |flag: &str| all || flags.iter().any(|f| f == flag);
    let no_shell = wants("--claude") && wants_no_shell(root, asked)?;
    type Step = Box<dyn Fn(&Path) -> Result<String, String>>;
    let mut steps: Vec<Step> = Vec::new();
    if wants("--git") {
        steps.push(Box::new(ensure_git_hook));
    }
    if wants("--claude") {
        steps.push(Box::new(move |root| agent(root, "claude", no_shell)));
    }
    if wants("--codex") {
        steps.push(Box::new(|root| agent(root, "codex", false)));
    }
    if wants("--cursor") {
        steps.push(Box::new(cursor));
    }
    for step in steps {
        println!("lock: {}", step(root)?);
    }
    let chosen: Vec<(&str, &str)> = AGENT_FILES
        .iter()
        .zip(["--claude", "--codex", "--cursor"])
        .filter(|(_, flag)| wants(flag))
        .map(|(agent, _)| *agent)
        .collect();
    let files: Vec<&str> = chosen.iter().map(|(_, file)| *file).collect();
    let ignored = crate::doctor::git_ignored(root, &files);
    if !ignored.is_empty() {
        println!("{}", ignored_warning(&ignored));
    }
    let agents: Vec<&str> = chosen.iter().map(|(name, _)| *name).collect();
    println!(
        "{}",
        next_steps(&agents, crate::doctor::lock_on_path().as_deref())
    );
    Ok(0)
}

/// Says that teammates will not get hook files that git ignores, and how to share them.
pub(crate) fn ignored_warning(files: &[String]) -> String {
    let mut text = String::new();
    for file in files {
        text.push_str(&format!(
            "lock: warning: {file} is git-ignored, so teammates and CI will not get it.\n"
        ));
    }
    text.push_str(
        "lock: to share the hooks, add these lines to .gitignore, then `git add` the files:\n",
    );
    for file in files {
        let folder = file.split('/').next().unwrap_or(file);
        text.push_str(&format!("lock:   !{folder}/\nlock:   !{file}\n"));
    }
    text.push_str("lock: `git check-ignore -v <file>` shows which rule ignores a file.");
    text
}

/// What the person does next, in the order that matters. Claude Code watches its
/// settings files and loads new hooks into a running session. A Codex or Cursor session
/// that started before `lock install` never ran the hooks, so only the commit check
/// guards it.
pub(crate) fn next_steps(agents: &[&str], on_path: Option<&Path>) -> String {
    let mut steps: Vec<String> = Vec::new();
    if !agents.is_empty() {
        let others: Vec<&str> = agents
            .iter()
            .copied()
            .filter(|agent| *agent != "Claude Code")
            .collect();
        if !others.is_empty() {
            steps.push(format!(
                "Restart {} if it was already running in this repository. A session that\n     started before lock install runs no hooks, so its edits are NOT guarded until you\n     restart it. Only the commit check stops them.",
                others.join(" or ")
            ));
        }
        if others.len() < agents.len() {
            steps.push(
                "Claude Code loads the hooks into a session that is already running. Restart it\n     only if it did not have lock on its PATH when it started."
                    .into(),
            );
        }
        let mut trust = String::from("Trust the hooks once:");
        for agent in agents {
            trust.push_str(match *agent {
                "Claude Code" => "\n       Claude Code: accept the folder trust prompt when it starts.",
                "Codex" => {
                    "\n       Codex: open /hooks and review the new hooks. Codex runs none until you do."
                }
                _ => "\n       Cursor: reopen the project so it reads .cursor/hooks.json.",
            });
        }
        steps.push(trust);
    }
    steps.push(match on_path {
        Some(path) => format!(
            "lock is on your PATH at {}. An agent finds lock on the PATH it had when it\n     started, so start it from a shell where `lock --version` works.",
            path.display()
        ),
        None => "WARNING: lock is not on your PATH, so an agent cannot run it and the hooks block\n     every edit. Add the folder that holds lock to your PATH, then restart the agent."
            .into(),
    });
    steps.push("Check that everything works: lock doctor".into());
    let mut text = String::from("\nlock: Next steps");
    for (number, step) in steps.iter().enumerate() {
        text.push_str(&format!("\n  {}. {step}", number + 1));
    }
    text
}
