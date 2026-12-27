//! What is different on Linux and macOS: names, links, permissions, and things that are not
//! files. Lock has to find what git finds there, or leave the repository to git.

use super::config::knows_this_git;
use super::tests::{Repo, hooks};
use crate::repo::{feed, git_text};
use std::ffi::OsStr;
use std::fs::{self, Permissions};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::UnixListener;
use std::path::Path;

const LOCKED: &str = "// LOCKED: a START\nx\n// LOCKED: a END\n";

fn repo_with_a_lock() -> Option<Repo> {
    if !super::ON {
        return None;
    }
    let repo = Repo::new();
    repo.write("src/a.ts", LOCKED);
    repo.write("b.ts", "b\n");
    repo.commit();
    Some(repo)
}

fn set_mode(path: &Path, mode: u32) {
    fs::set_permissions(path, Permissions::from_mode(mode)).expect("another mode");
}

#[test]
fn links_are_passed_over_as_git_does() {
    let Some(repo) = repo_with_a_lock() else {
        return;
    };
    let other = Repo::new();
    other.write("elsewhere.ts", LOCKED);
    let to_other = other.0.to_str().expect("a path").to_string();
    for (at, to) in [
        ("to-file.ts", "src/a.ts"),
        ("to-folder", "src"),
        ("to-nothing.ts", "gone"),
        ("to-itself", "to-itself"),
        ("to-the-root", "."),
        ("to-another-repository", &to_other),
        ("src/up", ".."),
    ] {
        symlink(to, repo.0.join(at)).expect("a link");
        repo.same_as_git(at);
    }
    repo.commit();
    repo.same_as_git("links in the commit");
    for pattern in ["to-folder\n", "to-folder/\n", "to-*\n!to-file.ts\n"] {
        repo.write(".gitignore", pattern);
        repo.same_as_git(pattern);
    }
}

#[test]
fn a_lock_is_found_when_a_link_takes_its_place() {
    let Some(repo) = repo_with_a_lock() else {
        return;
    };
    fs::rename(repo.0.join("src/a.ts"), repo.0.join("moved.ts")).expect("move");
    symlink("../moved.ts", repo.0.join("src/a.ts")).expect("a link");
    repo.same_as_git("a link for a locked file");
    assert!(repo.listed().expect("a list").contains(&"src/a.ts".into()));
    fs::rename(repo.0.join("src"), repo.0.join("folder")).expect("move");
    symlink("folder", repo.0.join("src")).expect("a link");
    repo.same_as_git("a link for its folder");
    assert!(repo.listed().expect("a list").contains(&"src/a.ts".into()));
}

#[test]
fn links_in_the_place_of_files_of_git_are_left_to_git() {
    let Some(repo) = repo_with_a_lock() else {
        return;
    };
    repo.write("rules", "src\n");
    symlink("rules", repo.0.join(".gitignore")).expect("a link");
    assert!(repo.listed().is_none(), "a link for ignore patterns");
    fs::remove_file(repo.0.join(".gitignore")).expect("delete");
    repo.git(&["init", "-q", "inner"]);
    fs::rename(repo.0.join("inner/.git"), repo.0.join("real")).expect("move");
    symlink("../real", repo.0.join("inner/.git")).expect("a link");
    assert!(repo.listed().is_none(), "a link for a repository inside");
}

#[test]
fn names_that_windows_does_not_allow() {
    let Some(repo) = repo_with_a_lock() else {
        return;
    };
    for name in [
        "back\\slash.ts",
        "\\",
        "co:lon.ts",
        "C:x.ts",
        "new\nline.ts",
        "tab\t.ts",
        "quote\".ts",
        "star*.ts",
        "question?.ts",
        "[set].ts",
        "end .ts ",
        "dot.ts.",
        "-dash.ts",
        "a\\b/c:d.ts",
        "nul",
        "com1.ts",
    ] {
        repo.write(name, LOCKED);
        repo.same_as_git(name);
        repo.commit();
        repo.same_as_git(name);
    }
    repo.write(".gitignore", "*\n");
    repo.same_as_git("ignored and tracked");
}

#[test]
fn a_name_that_is_no_text_is_left_to_git() {
    let Some(repo) = repo_with_a_lock() else {
        return;
    };
    let name = OsStr::from_bytes(b"\xff.ts");
    if fs::write(repo.0.join(name), LOCKED).is_err() {
        return;
    }
    assert!(repo.listed().is_none());
}

#[test]
fn letters_with_two_unicode_forms() {
    let Some(repo) = repo_with_a_lock() else {
        return;
    };
    for setting in ["true", "false"] {
        repo.git(&["config", "core.precomposeunicode", setting]);
        for name in [
            "\u{e9}t\u{e9}.ts",
            "\u{65e5}\u{672c}.ts",
            "\u{d55c}.ts",
            "\u{44f}.ts",
        ] {
            repo.write(name, LOCKED);
            repo.same_as_git(&format!("{name} {setting}"));
            repo.commit();
            repo.same_as_git(&format!("{name} {setting} in the commit"));
        }
        let two_letters = "e\u{301}.ts";
        repo.write(two_letters, LOCKED);
        match cfg!(target_os = "macos") {
            true => assert!(repo.listed().is_none(), "{setting}"),
            false => repo.same_as_git(setting),
        }
        fs::remove_file(repo.0.join(two_letters)).expect("delete");
    }
}

#[test]
fn large_and_small_letters() {
    let Some(repo) = repo_with_a_lock() else {
        return;
    };
    for setting in ["true", "false"] {
        repo.git(&["config", "core.ignorecase", setting]);
        repo.write("Folder/One.ts", LOCKED);
        repo.write("folder/one.ts", LOCKED);
        repo.write("SRC/a.ts", LOCKED);
        repo.same_as_git(setting);
        repo.write(".gitignore", "folder\nsrc/A.ts\n");
        repo.same_as_git(&format!("ignored, {setting}"));
        repo.commit();
        repo.same_as_git(&format!("in the commit, {setting}"));
        fs::remove_file(repo.0.join(".gitignore")).expect("delete");
    }
}

#[test]
fn the_executable_bit_changes_nothing() {
    let Some(repo) = repo_with_a_lock() else {
        return;
    };
    for setting in ["true", "false"] {
        repo.git(&["config", "core.fileMode", setting]);
        for mode in [0o755, 0o644, 0o600, 0o777] {
            set_mode(&repo.0.join("src/a.ts"), mode);
            repo.same_as_git(&format!("{setting} {mode:o}"));
            repo.commit();
            repo.same_as_git(&format!("{setting} {mode:o} in the commit"));
        }
    }
}

#[test]
fn a_repository_that_is_reached_through_a_link() {
    let Some(repo) = repo_with_a_lock() else {
        return;
    };
    repo.git(&["worktree", "add", "-q", "tree", "-b", "other"]);
    let away = Repo::new();
    for (name, place) in [("one", repo.0.clone()), ("two", repo.0.join("tree"))] {
        let link = away.0.join(name);
        symlink(&place, &link).expect("a link");
        let through = Repo(link.clone());
        through.same_as_git(name);
        let shown = git_text(&link, &["rev-parse", "--git-path", "hooks"]).expect("hooks");
        if knows_this_git() {
            assert_eq!(hooks(&link), Some(shown), "{name}");
        }
        std::mem::forget(through);
    }
}

#[test]
fn what_nobody_may_read_is_left_to_git() {
    let Some(repo) = repo_with_a_lock() else {
        return;
    };
    repo.write("shut/new.ts", LOCKED);
    for (path, usual) in [("b.ts", 0o644), ("shut", 0o755), (".git/index", 0o644)] {
        let full = repo.0.join(path);
        set_mode(&full, 0);
        let is_root = fs::File::open(&full).is_ok();
        let listed = repo.listed();
        set_mode(&full, usual);
        assert!(is_root || listed.is_none(), "{path}");
    }
    repo.same_as_git("readable again");
}

#[test]
fn pipes_sockets_and_devices_are_left_to_git() {
    let Some(repo) = repo_with_a_lock() else {
        return;
    };
    let made = std::process::Command::new("mkfifo")
        .arg(repo.0.join("pipe.ts"))
        .status();
    assert!(made.is_ok_and(|made| made.success()));
    assert!(repo.listed().is_none(), "a pipe");
    repo.write(".gitignore", "pipe.ts\npipe.ts/\n");
    repo.same_as_git("an ignored pipe");
    fs::remove_file(repo.0.join("pipe.ts")).expect("delete");
    if let Ok(_socket) = UnixListener::bind(repo.0.join("s.ts")) {
        assert!(repo.listed().is_none(), "a socket");
        fs::remove_file(repo.0.join("s.ts")).expect("delete");
    }
    symlink("/dev/zero", repo.0.join("zero.ts")).expect("a link");
    repo.same_as_git("a link to a device");
}

#[test]
fn a_locked_file_that_only_gets_other_letters() {
    let Some(repo) = repo_with_a_lock() else {
        return;
    };
    for setting in ["true", "false"] {
        repo.git(&["config", "core.ignorecase", setting]);
        fs::rename(repo.0.join("src/a.ts"), repo.0.join("src/A.ts")).expect("rename");
        repo.same_as_git(&format!("a file, {setting}"));
        assert!(repo.listed().expect("a list").contains(&"src/a.ts".into()));
        fs::rename(repo.0.join("src/A.ts"), repo.0.join("src/a.ts")).expect("rename");
        fs::rename(repo.0.join("src"), repo.0.join("SRC")).expect("rename");
        repo.same_as_git(&format!("a folder, {setting}"));
        assert!(repo.listed().expect("a list").contains(&"src/a.ts".into()));
        fs::rename(repo.0.join("SRC"), repo.0.join("src")).expect("rename");
    }
}

#[test]
fn an_index_with_the_other_unicode_form_of_a_name() {
    let Some(repo) = repo_with_a_lock() else {
        return;
    };
    let (one_letter, two_letters) = ("\u{e9}.ts", "e\u{301}.ts");
    repo.write(one_letter, LOCKED);
    let object = git_text(&repo.0, &["rev-parse", "HEAD:src/a.ts"]).expect("an object");
    let entry = format!("100644 {object}\t{two_letters}\n");
    feed(&repo.0, &["update-index", "--index-info"], entry).expect("an entry");
    repo.git(&["commit", "-qm", "the other form"]);
    for setting in ["true", "false"] {
        repo.git(&["config", "core.precomposeunicode", setting]);
        repo.same_as_git(setting);
        let listed = repo.listed().expect("a list");
        assert!(listed.contains(&one_letter.into()), "{setting}");
        assert!(listed.contains(&two_letters.into()), "{setting}");
    }
}
