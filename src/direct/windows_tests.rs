//! What only Windows can answer: attributes, short names, names that differ in case, other
//! ways to write a path, streams, and files that another program holds open.

use super::tests::{Repo, look};
use super::windows::owned;
use crate::head;
use crate::paths::plain;
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const LOCKED: &str = "// LOCKED: a START\nx\n// LOCKED: a END\n";

fn windows_path(path: &Path) -> String {
    plain(path).replace('/', "\\")
}

/// Runs a program of Windows. `false` when this computer or user may not do it.
fn run(program: &str, args: &[&str]) -> bool {
    let done = Command::new(program).args(args).output();
    let worked = done.as_ref().is_ok_and(|done| done.status.success());
    if !worked {
        eprintln!("NOT TESTED HERE: {program} {args:?}: {done:?}");
    }
    worked
}

fn start() -> Repo {
    let repo = Repo::new();
    repo.write("a.ts", LOCKED);
    repo.write("src/a.ts", LOCKED);
    repo.commit();
    repo
}

/// What lock finds itself, or nothing when it asks git. Never a list without a locked file.
fn sees_both(repo: &Repo, root: &Path, how: &str) {
    let head = head::head(&repo.0).expect("HEAD");
    if let Some(found) = look(root, head.as_deref()) {
        for path in ["a.ts", "src/a.ts"] {
            assert!(found.at_head(path).is_some(), "{how}");
            assert!(found.worktree.iter().any(|one| one == path), "{how}");
        }
    }
}

#[test]
fn attributes_and_compression_hide_nothing() {
    if !super::ON {
        return;
    }
    let repo = start();
    repo.write("src/new.ts", LOCKED);
    let folder = windows_path(&repo.0.join("src"));
    let file = windows_path(&repo.0.join("src").join("new.ts"));
    run("attrib", &["+h", "+s", "+r", &file]);
    run("attrib", &["+h", "+s", &folder]);
    repo.same_as_git("hidden, system and read-only");
    run("attrib", &["-h", "-s", &folder]);
    run("attrib", &["-h", "-s", "-r", &file]);
    run("compact", &["/c", "/exe:lzx", &file]);
    repo.same_as_git("compressed by Windows, which is a kind of link inside");
    let linked = repo.0.join("hard.ts");
    fs::hard_link(repo.0.join("src/new.ts"), linked).expect("a hard link");
    repo.same_as_git("a hard link");
}

#[test]
fn a_junction_in_the_place_of_a_folder_hides_nothing() {
    let repo = start();
    let away = Repo::new();
    fs::rename(repo.0.join("src"), away.0.join("src")).expect("move");
    let (link, to) = (repo.0.join("src"), away.0.join("src"));
    let args = [
        "/c",
        "mklink",
        "/J",
        &windows_path(&link),
        &windows_path(&to),
    ];
    assert!(run("cmd", &args), "a junction needs no rights");
    assert!(repo.listed().is_none(), "git has to say what it does here");
    // Around a repository, in the way to the root.
    let outside = away.0.join("way");
    let args = [
        "/c",
        "mklink",
        "/J",
        &windows_path(&outside),
        &windows_path(&repo.0),
    ];
    assert!(run("cmd", &args));
    fs::remove_dir(&link).expect("remove the junction");
    repo.write("src/a.ts", LOCKED);
    sees_both(&repo, &outside, "through a junction");
    fs::remove_dir(outside).expect("remove the junction");
}

#[test]
fn short_names_and_other_ways_to_write_the_root() {
    if !super::ON {
        return;
    }
    let repo = start();
    let long = windows_path(&repo.0);
    let ask = format!("for %I in (\"{long}\") do @echo %~sI");
    let short = Command::new("cmd").args(["/d", "/c"]).arg(ask).output();
    let short = String::from_utf8_lossy(&short.expect("cmd").stdout)
        .trim()
        .to_string();
    sees_both(&repo, Path::new(&short), "a short name");
    sees_both(&repo, Path::new(&long), "a plain path");
    sees_both(
        &repo,
        Path::new(&long.replace('\\', "/")),
        "forward slashes",
    );
    sees_both(&repo, Path::new(&long.to_uppercase()), "large letters");
    let share = format!("\\\\localhost\\{}", long.replacen(':', "$", 1));
    if Path::new(&share).is_dir() {
        sees_both(&repo, Path::new(&share), "a share");
        if let Ok(real) = fs::canonicalize(&share) {
            sees_both(&repo, &real, "the real path of a share");
        }
    } else {
        eprintln!("NOT TESTED HERE: {share}");
    }
    // These look like the short names of `.git` and `.gitignore`.
    repo.write("in/GIT~1/new.ts", LOCKED);
    repo.write("in/GITIGN~1", "new.ts\n");
    repo.write("in/new.ts", LOCKED);
    repo.same_as_git("names that look like short ones");
}

#[test]
fn names_that_differ_only_in_case() {
    if !super::ON {
        return;
    }
    let repo = start();
    fs::rename(repo.0.join("src"), repo.0.join("other")).expect("move");
    fs::rename(repo.0.join("other"), repo.0.join("SRC")).expect("move");
    fs::rename(repo.0.join("a.ts"), repo.0.join("b.ts")).expect("move");
    fs::rename(repo.0.join("b.ts"), repo.0.join("A.TS")).expect("move");
    repo.same_as_git("other case on the disk than in HEAD");
    repo.write("new.ts", LOCKED);
    repo.write(".GITIGNORE", "NEW.TS\n");
    repo.same_as_git("ignore file in large letters");
    repo.git(&["config", "core.ignorecase", "false"]);
    repo.same_as_git("ignore file in large letters, without core.ignorecase");
    let folder = repo.0.join("exact");
    fs::create_dir(&folder).expect("a folder");
    let args = [
        "file",
        "setCaseSensitiveInfo",
        &windows_path(&folder),
        "enable",
    ];
    if run("fsutil", &args) {
        repo.write("exact/n.ts", LOCKED);
        repo.write("exact/N.ts", "plain\n");
        repo.write("exact/.GITIGNORE", "n.ts\n");
        for fold in ["true", "false"] {
            repo.git(&["config", "core.ignorecase", fold]);
            repo.same_as_git("a folder that tells large letters from small ones");
        }
    }
}

#[test]
fn a_stream_is_no_file_and_does_not_replace_one() {
    if !super::ON {
        return;
    }
    let repo = start();
    fs::write(repo.0.join("plain.ts"), "x\n").expect("write");
    fs::write(repo.0.join("plain.ts:hidden"), LOCKED).expect("a stream");
    fs::write(repo.0.join("src:hidden"), LOCKED).expect("a stream");
    repo.same_as_git("streams");
    fs::write(repo.0.join(".git/HEAD:hidden"), "x").expect("a stream");
    repo.same_as_git("a stream on HEAD");
}

#[test]
fn a_file_that_another_program_holds_open_is_left_to_git() {
    if !super::ON {
        return;
    }
    let repo = start();
    repo.write("new.ts", LOCKED);
    let hold = |path: &str| {
        OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(repo.0.join(path))
            .expect("open alone")
    };
    for path in ["new.ts", "src/a.ts", ".git/index", ".git/config"] {
        let held = hold(path);
        let result = look(&repo.0, None);
        drop(held);
        assert!(result.is_none(), "{path}");
        assert!(repo.listed().is_some(), "{path} is free again");
    }
    // Another program that only writes, as an editor or a virus scanner does.
    let shared = OpenOptions::new()
        .write(true)
        .share_mode(7)
        .open(repo.0.join("new.ts"))
        .expect("open");
    repo.same_as_git("open in another program that shares it");
    drop(shared);
}

#[test]
fn odd_names_are_left_to_git() {
    if !super::ON {
        return;
    }
    let repo = start();
    for odd in [
        "aux.ts",
        "CON .ts",
        "com\u{b9}.ts",
        "nul",
        "conout$",
        "end.",
        "end ",
    ] {
        let path = repo.0.join(odd);
        fs::write(&path, LOCKED).expect("the real path allows this name");
        assert!(repo.listed().is_none(), "{odd:?}");
        fs::remove_file(path).expect("delete");
    }
    let half = OsString::from_wide(&[0xd800, u16::from(b'.'), u16::from(b't'), u16::from(b's')]);
    let path = repo.0.join(half);
    fs::write(&path, LOCKED).expect("half a letter");
    assert!(repo.listed().is_none(), "a name that is no text");
    fs::remove_file(path).expect("delete");
    assert!(repo.listed().is_some());
}

#[test]
fn a_time_and_a_size_prove_nothing() {
    if !super::ON {
        return;
    }
    let repo = start();
    let file = repo.0.join("src/a.ts");
    let before = fs::metadata(&file).expect("the file");
    let other = LOCKED.replace("LOCKED", "UNLOCK");
    fs::write(&file, &other).expect("write");
    let open = OpenOptions::new().write(true).open(&file).expect("open");
    let times = fs::FileTimes::new()
        .set_modified(before.modified().expect("a time"))
        .set_accessed(before.accessed().expect("a time"));
    let times =
        std::os::windows::fs::FileTimesExt::set_created(times, before.created().expect("a time"));
    open.set_times(times).expect("set the times");
    drop(open);
    repo.same_as_git("the same size and times, other content");
    let head = head::head(&repo.0).expect("HEAD");
    let found = look(&repo.0, head.as_deref()).expect("lock reads this itself");
    assert!(!found.worktree.contains(&"src/a.ts".to_string()));
    assert!(found.committed.contains(&"src/a.ts".to_string()));
}

#[test]
fn only_an_own_folder_counts_as_own() {
    let repo = start();
    assert!(owned(&repo.0));
    assert!(owned(&repo.0.join(".git")));
    let windows = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .expect("Windows");
    assert!(!owned(&windows), "it belongs to TrustedInstaller");
    assert!(!owned(&repo.0.join("gone")));
}
