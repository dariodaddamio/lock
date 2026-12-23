use super::*;
use std::io::Cursor;
use std::path::PathBuf;

#[test]
fn candidates_drop_pending_text_whose_hash_does_not_match() {
    let root = std::env::temp_dir().join(format!("lock-pending-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join(".git/lock/pending")).unwrap();
    crate::repo::git(&root, &["init", "-q"]).unwrap();
    let bad = serde_json::json!({
        "path": "a.ts", "id": "tagline", "before": hash(b"old"),
        "after": hash(b"new"), "beforeText": "old", "afterText": "forged"
    });
    std::fs::write(
        root.join(".git/lock/pending/bad.json"),
        format!("{bad:#}\n"),
    )
    .unwrap();
    assert!(candidates(&root).unwrap().is_empty());
    assert!(!root.join(".git/lock/pending/bad.json").exists());
    let _ = std::fs::remove_dir_all(root);
}

fn item(path: &str, id: &str, pending: bool, after: Option<&str>) -> Candidate {
    Candidate {
        path: path.into(),
        id: id.into(),
        before: Some("b".into()),
        after: after.map(str::to_string),
        before_text: "old".into(),
        after_text: "new".into(),
        stays: None,
        pending: pending.then(|| Pending {
            file: PathBuf::from("p.json"),
            path: path.into(),
            id: id.into(),
            before: None,
            after: None,
            before_text: String::new(),
            after_text: String::new(),
            stays: None,
            asked_by: Some("Codex, shell command `sed -i s/a/b/ a.ts`".into()),
            agent_says: Some("Shorten the tagline".into()),
            at: Some(crate::repo::epoch_seconds() - 300),
        }),
        lines: (id != WHOLE_FILE).then_some((12, 14)),
        setting: None,
        note: "Approved launch copy".into(),
        place: WORKTREE,
        commit: None,
    }
}

struct Fake {
    saved: std::cell::RefCell<Vec<String>>,
}

impl Review for Fake {
    fn diff(&self, _: &Candidate) -> Diff {
        Diff {
            added: 2,
            removed: 1,
            shown: "@@ diff @@\n".into(),
        }
    }
    fn approve(&self, change: &Candidate) -> Result<String, String> {
        self.saved.borrow_mut().push(change.path.clone());
        Ok(format!(".locks/approvals/{}.json", change.path))
    }
}

fn go(items: &[Candidate], typed: &str) -> (Summary, String, Vec<String>) {
    let fake = Fake {
        saved: Default::default(),
    };
    let mut out = Vec::new();
    let summary = review(items, &mut Cursor::new(typed.to_string()), &mut out, &fake).unwrap();
    let saved = fake.saved.borrow().clone();
    (summary, String::from_utf8(out).unwrap(), saved)
}

fn three() -> Vec<Candidate> {
    vec![
        item("a.ts", "x", false, Some("h")),
        item("b.ts", "y", false, Some("h")),
        item("c.ts", "z", false, Some("h")),
    ]
}

#[test]
fn answers_parse_without_regard_to_case_or_spaces() {
    for yes in [
        "y",
        "Y",
        "yes",
        "YES",
        "approve",
        "  APPROVE 
",
        "Approve",
    ] {
        assert_eq!(parse_answer(yes), Answer::Yes, "{yes:?}");
    }
    for skip in [
        "n", "N", "no", "", "
",
    ] {
        assert_eq!(parse_answer(skip), Answer::Skip, "{skip:?}");
    }
    assert_eq!(parse_answer("a"), Answer::All);
    assert_eq!(parse_answer("A"), Answer::All);
    assert_eq!(parse_answer("q"), Answer::Quit);
    assert_eq!(parse_answer("Q"), Answer::Quit);
}

#[test]
fn the_id_is_never_part_of_the_answer() {
    assert_eq!(parse_answer("APPROVE file"), Answer::Unknown);
    assert_eq!(parse_answer("approve pricing-copy"), Answer::Unknown);
    assert_eq!(parse_answer("maybe"), Answer::Unknown);
    assert_eq!(parse_answer("1"), Answer::Unknown);
}

#[test]
fn approve_all_needs_a_yes() {
    assert!(confirms_all("y"));
    assert!(confirms_all(" YES "));
    assert!(!confirms_all(""));
    assert!(!confirms_all("n"));
    assert!(!confirms_all("a"));
}

#[test]
fn a_wrong_answer_says_what_to_type_and_asks_again() {
    let items = [item("a.ts", "x", false, Some("h"))];
    let (summary, out, saved) = go(
        &items,
        "APPROVE file
maybe
APPROVE
",
    );
    assert_eq!(out.matches("Not valid.").count(), 2);
    assert_eq!(saved, ["a.ts"]);
    assert_eq!((summary.approved, summary.skipped), (1, 0));
}

#[test]
fn the_last_change_does_not_offer_all() {
    let items = [item("a.ts", "x", false, Some("h"))];
    let (_, out, _) = go(&items, "wat\n\n");
    assert!(
        out.contains("Not valid. Press y, n, or q, then Enter."),
        "{out}"
    );
    assert!(!out.contains("[a]"), "{out}");
}

#[test]
fn a_wrong_answer_mentions_all_while_changes_remain() {
    let (_, out, _) = go(&three(), "wat\n\nq\n");
    assert!(
        out.contains("Not valid. Press y, n, a, or q, then Enter."),
        "{out}"
    );
    assert!(
        out.contains(
            "Approve this change?  [y] yes   [n] skip   [a] approve all remaining   [q] quit"
        ),
        "{out}"
    );
}

#[test]
fn enter_skips_and_the_summary_counts() {
    let items = [
        item("a.ts", "x", false, Some("h")),
        item("b.ts", "y", false, Some("h")),
        item("c.ts", "z", true, None),
    ];
    let (summary, out, saved) = go(&items, "approve\n\nApprove\n");
    assert_eq!(saved, ["a.ts", "c.ts"]);
    assert!(out.contains("Done: 2 approved, 1 skipped."), "{out}");
    assert!(
        out.contains("the 2 new approval records in .locks/approvals/"),
        "{out}"
    );
    assert!(out.contains("tell the agent to retry"), "{out}");
    assert!(
        !out.contains("a.ts.json"),
        "record file names stay hidden: {out}"
    );
    assert_eq!(summary.files.len(), 2);
}

#[test]
fn quit_skips_the_rest() {
    let (summary, out, saved) = go(&three(), "approve\nq\n");
    assert_eq!(saved, ["a.ts"]);
    assert_eq!((summary.approved, summary.skipped), (1, 2));
    assert!(out.contains("Done: 1 approved, 2 skipped."), "{out}");
}

#[test]
fn closed_input_stops_instead_of_looping() {
    let items = [item("a.ts", "x", false, Some("h"))];
    let (summary, _, saved) = go(&items, "");
    assert!(saved.is_empty());
    assert_eq!((summary.approved, summary.skipped), (0, 1));
}

#[test]
fn all_lists_the_count_and_needs_a_second_confirmation() {
    let (summary, out, saved) = go(
        &three(),
        "a
y
",
    );
    assert!(
        out.contains("Approve all 3 remaining changes? [y/n]"),
        "{out}"
    );
    for file in ["a.ts", "b.ts", "c.ts"] {
        assert!(out.contains(&format!("  {file} (")), "{out}");
    }
    assert_eq!(saved, ["a.ts", "b.ts", "c.ts"]);
    assert!(out.contains("Done: 3 approved, 0 skipped."), "{out}");
    assert_eq!(summary.approved, 3);
}

#[test]
fn declining_the_confirmation_goes_back_to_this_change() {
    let items = [
        item("a.ts", "x", false, Some("h")),
        item("b.ts", "y", false, Some("h")),
    ];
    let (summary, out, saved) = go(&items, "all\n\n\nq\n");
    assert!(saved.is_empty());
    assert!(out.contains("Cancelled."), "{out}");
    assert_eq!((summary.approved, summary.skipped), (0, 2));
}

#[test]
fn all_counts_only_the_changes_from_here_on() {
    let (summary, _, saved) = go(
        &three(),
        "
a
y
",
    );
    assert_eq!(saved, ["b.ts", "c.ts"]);
    assert_eq!((summary.approved, summary.skipped), (2, 1));
}

#[test]
fn the_card_says_what_where_who_and_why() {
    let whole = header(2, 5, &item("src/p.ts", WHOLE_FILE, true, Some("h")));
    assert!(whole.contains("Change 2 of 5"), "{whole}");
    assert!(whole.contains("src/p.ts"), "{whole}");
    assert!(whole.contains("whole file"), "{whole}");
    assert!(
        whole.contains("Codex, shell command `sed -i s/a/b/ a.ts`, 5 min ago"),
        "{whole}"
    );
    assert!(whole.contains("\"Shorten the tagline\""), "{whole}");
    let region = header(1, 1, &item("src/p.ts", "pricing-copy", false, Some("h")));
    assert!(region.contains("\"pricing-copy\", lines 12-14"), "{region}");
    assert!(region.contains("Approved launch copy"), "{region}");
    assert!(region.contains("changed in your working tree"), "{region}");
    let gone = header(1, 1, &item("src/p.ts", "pricing-copy", false, None));
    assert!(gone.contains("removes the lock"), "{gone}");
}

#[test]
fn the_overview_lists_every_change_before_the_first() {
    let (_, out, _) = go(&three(), "q\n");
    let overview = out.split("---- Change 1").next().unwrap();
    assert!(
        overview.contains("Lock: 3 changes wait for your approval"),
        "{out}"
    );
    for file in ["a.ts", "b.ts", "c.ts"] {
        assert!(overview.contains(file), "{out}");
    }
}

#[test]
fn every_change_says_what_a_yes_allows() {
    let items = [
        item("a.ts", "x", false, Some("h")),
        item("b.ts", "y", true, None),
    ];
    let (_, out, _) = go(&items, "n\nn\n");
    assert_eq!(out.matches("If approved").count(), 2, "{out}");
    assert!(
        out.contains("the lock and the text inside it are removed"),
        "{out}"
    );
}

#[test]
fn line_stats_ignore_file_headers() {
    let diff = "--- a/x\n+++ b/y\n@@ -1,2 +1,2 @@\n-old\n+new\n+more\n same\n";
    assert_eq!(count_lines(diff), (2, 1));
    assert_eq!(count_lines(""), (0, 0));
}

#[test]
fn color_follows_no_color_and_dumb_terminals() {
    use std::ffi::OsStr;
    assert!(wants_color(None, Some("xterm")));
    assert!(wants_color(None, None));
    assert!(!wants_color(Some(OsStr::new("1")), Some("xterm")));
    assert!(!wants_color(Some(OsStr::new("")), Some("dumb")));
    assert!(!wants_color(None, Some("dumb")));
}

#[test]
fn the_screen_is_plain_ascii() {
    let items = [
        item("a.ts", "x", true, Some("h")),
        item("b.ts", "file", false, None),
    ];
    let (_, out, _) = go(&items, "approve\nq\n");
    assert!(out.is_ascii(), "{out}");
}

/// Why: a settings change that lock put back must reach the person in `lock approve`,
/// and a yes must write the person's version back.
#[test]
fn a_kept_settings_change_is_offered_and_a_yes_writes_it_back() {
    let root = std::env::temp_dir().join(format!("lock-settings-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let ok = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(&root)
        .status()
        .unwrap();
    assert!(ok.success());
    let config = root.join("home.gitconfig");
    let before = "[core]\n\tautocrlf = true\n";
    let after = "[core]\n\thooksPath = .githooks\n";
    std::fs::write(&config, before).unwrap();
    let path = config.to_string_lossy().into_owned();
    pending::save_setting(
        &root,
        &path,
        Some(before.as_bytes()),
        Some(after.as_bytes()),
        (Some("Codex, shell command `x`"), None),
    );
    let found = candidates(&root).unwrap();
    let setting = found
        .iter()
        .find(|item| item.setting.is_some())
        .expect("offered");
    assert!(header(1, 1, setting).contains("agent settings outside this repository"));
    assert!(
        setting
            .asked_by()
            .contains("cannot tell whether you or the agent")
    );
    apply_setting(&root, setting.setting.as_ref().unwrap()).unwrap();
    assert_eq!(std::fs::read_to_string(&config).unwrap(), after);
    assert!(pending::settings(&root).is_empty());

    let git = |args: &[&str]| crate::repo::git_text(&root, args).unwrap();
    let region = |text: &str| {
        let body = format!("/* LOCKED: tag START */\n{text}\n/* LOCKED: tag END */\n");
        std::fs::write(root.join("app.ts"), body).unwrap();
    };
    git(&["config", "user.name", "tester"]);
    git(&["config", "user.email", "t@example.com"]);
    git(&["config", "commit.gpgsign", "false"]);
    region("A");
    git(&["add", "app.ts"]);
    git(&["commit", "-qm", "start", "--no-verify"]);
    region("B");
    git(&["add", "app.ts"]);
    region("A");
    let staged = candidates(&root).unwrap();
    assert_eq!(staged.len(), 1, "a staged change is offered");
    assert!(staged[0].asked_by().contains("staged files"));
    git(&["commit", "-qm", "skipped", "--no-verify"]);
    git(&["checkout", "-q", "--", "app.ts"]);
    assert!(candidates(&root).unwrap().is_empty());
    let found = committed(&root, "HEAD~1").unwrap();
    assert_eq!(found.len(), 1, "a committed change is offered with --base");
    let real = Real {
        root: &root,
        reason: "",
        color: false,
    };
    assert_eq!(
        (real.diff(&found[0]).added, real.diff(&found[0]).removed),
        (1, 1)
    );
    let mut out = Vec::new();
    review(&found, &mut Cursor::new("y\n"), &mut out, &real).unwrap();
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.contains("Next: commit its new approval record"),
        "{out}"
    );
    git(&["add", "app.ts", APPROVALS]);
    git(&["commit", "-qm", "record", "--no-verify"]);
    assert!(committed(&root, "HEAD~2").unwrap().is_empty());

    for text in ["C", "B"] {
        region(text);
        git(&["commit", "-qam", text, "--no-verify"]);
    }
    let steps = committed(&root, "HEAD~2").unwrap();
    assert_eq!(
        steps.len(),
        2,
        "both steps of a change taken back are offered"
    );
    let out_of = git(&["rev-parse", "HEAD~1"]);
    assert!(steps[0].asked_by().contains(&out_of[..10]));
    let mut out = Vec::new();
    review(&steps, &mut Cursor::new("a\ny\n"), &mut out, &real).unwrap();
    git(&["add", APPROVALS]);
    git(&["commit", "-qm", "records", "--no-verify"]);
    assert!(committed(&root, "HEAD~3").unwrap().is_empty());
    let _ = std::fs::remove_dir_all(root);
}
