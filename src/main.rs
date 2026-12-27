//! lock: lock regions of a repository so coding agents cannot change them without a
//! person's approval.
//!
//!   lock hook claude|codex|cursor                 the agent hook; reads one tool call on stdin
//!   lock check [--staged | --base <ref>]
//!                                             verify locks against git
//!   lock approve [<id>|<path>...] [--reason <text>] [--base <ref>]
//!                                             review and approve changes (terminal only)
//!   lock list                                 print every lock in the working tree
//!   lock install [--git] [--claude] [--codex] [--cursor] [--no-shell]
//!                                             register the hooks in this clone
//!   lock uninstall                            remove them (terminal only)
//!   lock doctor                               check that the guard works (read-only)
//!   lock update [--check]                     replace this binary with the latest release

mod approve;
mod ask;
mod card;
mod direct;
mod doctor;
mod guard;
mod head;
mod history;
mod hook;
mod install;
mod owner;
mod patch;
mod paths;
mod pending;
mod process;
mod regions;
mod repo;
mod shell;
mod trace;
mod update;
mod watch;

use repo::{View, WHOLE_FILE, git_text, inventory, violations_against};
use std::path::PathBuf;

const USAGE: &str = "lock prevents coding agents from being able to change parts of your repo that must not be changed.

Usage: lock <command>

Commands:
  install [--git] [--claude] [--codex] [--cursor] [--no-shell]
                Add the agent hooks and the commit check to this clone. With --no-shell,
                Claude Code starts lock without Git Bash, which is faster on Windows. Use it
                when everyone who shares the hook file has Claude Code 2.1.295 or later
  approve [<id> or <path>...] [--reason <text>] [--base <ref>]
                Review the changes that lock blocked, and approve the ones you want.
                With --base, review the changes that were committed since that ref
  list          Show each lock in the working tree
  check [--staged | --base <ref>]
                Compare the locks with HEAD, the staged changes, or a base branch
  doctor        Check that lock guards this clone, and say how to fix what it does not
  uninstall     Remove the hooks that lock install added
  update [--check]
                Replace lock with the latest release, checked against its SHA256SUMS.
                With --check, only say whether there is one (exit code 2 if there is)
  hook claude|codex|cursor
                The agent hook, which the agent runs with one tool call on stdin

Start with `lock install` in the root of a repository.
Documentation: https://lock.dariodaddamio.com/";

fn root() -> Result<PathBuf, String> {
    let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
    git_text(&cwd, &["rev-parse", "--show-toplevel"])
        .map(PathBuf::from)
        .map_err(|_| "run lock inside a git repository".to_string())
}

fn check(args: &[String]) -> Result<i32, String> {
    let root = root()?;
    let base_ref = args
        .iter()
        .position(|arg| arg == "--base")
        .map(|at| args.get(at + 1).cloned());
    let reference = base_ref.clone().flatten();
    let (view, base, label) = match base_ref {
        Some(None) => return Err("--base needs a ref".into()),
        Some(Some(reference)) => {
            let base = repo::split_from(&root, &reference)?;
            let label = format!("merge base {}", &base[..base.len().min(12)]);
            (View::Commit("HEAD".into()), base, label)
        }
        None if args.iter().any(|arg| arg == "--staged") => {
            (View::Index, "HEAD".into(), "HEAD".into())
        }
        None => (View::Worktree, "HEAD".into(), "HEAD".into()),
    };
    let problems = violations_against(&root, &view, &base, reference.as_deref())?;
    if let Ok(paths) = repo::unsupported_markers(&root)
        && !paths.is_empty()
    {
        eprintln!(
            "lock: warning: LOCKED: in unsupported file type{} (locks nothing): {}. Use a supported comment syntax, or lock the whole file in .locks/files.json.",
            if paths.len() == 1 { "" } else { "s" },
            paths.join(", ")
        );
    }
    // Every locked change needs an approval from a person, including your own edits:
    // a change that no hook saw could also come from an agent without hooks or from a
    // process that an agent left running. `lock approve` shows the change and records
    // it, and it runs only for a person at a terminal.
    if !problems.is_empty() {
        eprintln!(
            "Lock: {} locked change{} no approval:",
            problems.len(),
            if problems.len() == 1 {
                " has"
            } else {
                "s have"
            }
        );
        let mut targets: Vec<&str> = Vec::new();
        for problem in &problems {
            let (path, id) = (&problem.before.path, &problem.before.id);
            let change = card::Change {
                path,
                id,
                before: &problem.before.text,
                after: problem
                    .after
                    .as_ref()
                    .filter(|entry| entry.hash.is_some())
                    .map(|entry| entry.text.as_str()),
                stays: problem.stays.as_deref(),
                lines: None,
                note: None,
                asked_by: None,
                agent_says: None,
            };
            let commit = problem.commit.as_deref();
            eprintln!(
                "  {}  {}  {}{}",
                card::shown_path(path),
                card::lock_name(id, None),
                card::summary(&change),
                commit.map_or(String::new(), |commit| format!(" (commit {commit})"))
            );
            let target = if id == WHOLE_FILE { path } else { id };
            if !targets.contains(&target.as_str()) {
                targets.push(target);
            }
        }
        match reference {
            Some(reference) => {
                let named = git_text(&root, &["rev-parse", "--symbolic-full-name", &reference])
                    .is_ok_and(|name| name.starts_with("refs/"));
                let reference = if named { &reference } else { &base };
                let (command, names) = card::approve_command(Some(reference), &targets, cfg!(unix));
                eprintln!(
                    "The change is committed already. Approve it in your own terminal with\n`{command}`, then commit the new approval.{names}"
                );
                if problems.iter().any(|problem| problem.taken_back) {
                    eprintln!(
                        "A later commit took a change back, but the commit with it is still in the history. If you do not want to approve it, combine the commits, for example with `git rebase -i`."
                    );
                }
            }
            None => {
                let (command, names) = card::approve_command(None, &targets, cfg!(unix));
                eprintln!(
                    "Approve in your own terminal with `{command}`, then commit again.{names}"
                );
            }
        }
        return Ok(1);
    }
    println!("lock: no locked text changed since {label} without an approval.");
    Ok(0)
}

fn run(args: &[String]) -> Result<i32, String> {
    let rest = args.get(1..).unwrap_or_default();
    if args.first().map(String::as_str) != Some("hook") {
        update::remove_leftover();
    }
    match args.first().map(String::as_str) {
        Some("hook") => match rest.first().map(String::as_str) {
            Some("claude") => hook_run(hook::Host::Claude),
            Some("codex") => hook_run(hook::Host::Codex),
            Some("cursor") => hook_run(hook::Host::Cursor),
            _ => Err("lock hook needs a host: claude, codex, or cursor".into()),
        },
        Some("check") => check(rest),
        Some("approve") => {
            let (mut filters, mut reason, mut base) = (Vec::new(), None, None);
            let mut args = rest.iter();
            while let Some(arg) = args.next() {
                match arg.as_str() {
                    "--reason" => reason = args.next().map(String::as_str),
                    "--base" => base = Some(args.next().ok_or("--base needs a ref")?.as_str()),
                    // After this, every word is an id or a path, also with a dash.
                    "--" => filters.extend(args.by_ref().cloned()),
                    option if option.starts_with("--") => {}
                    _ => filters.push(arg.clone()),
                }
            }
            approve::run(&root()?, &filters, reason, base)
        }
        Some("list") => {
            for (path, id) in inventory(&root()?, &View::Worktree)?.into_keys() {
                println!("{path} :: {id}");
            }
            Ok(0)
        }
        Some("doctor") => doctor::run(),
        Some("install") => install::run(rest),
        Some("uninstall") => install::uninstall(),
        Some("update") => update::run(rest),
        Some("--version" | "-V") => {
            println!("lock {}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        None | Some("help" | "--help" | "-h") => {
            println!("{USAGE}");
            Ok(0)
        }
        Some(other) => Err(format!("unknown command `{other}`\n{USAGE}")),
    }
}

fn hook_run(host: hook::Host) -> Result<i32, String> {
    match std::panic::catch_unwind(|| hook::run(host)) {
        Ok(code) => Ok(code),
        Err(_) => {
            println!(
                "{}",
                hook::format_message(host, "deny", "lock panicked while checking this tool call")
            );
            Ok(hook::failure_code(host))
        }
    }
}

fn main() {
    trace::begin();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = run(&args).unwrap_or_else(|error| {
        eprintln!("lock: {error}");
        1
    });
    trace::step("exit");
    std::process::exit(code);
}
