use super::*;

fn region(after: Option<&'static str>) -> Change<'static> {
    Change {
        path: "src/pricing.ts",
        id: "pricing-copy",
        before: "/* LOCKED: pricing-copy START */\nexport const tagline = \"Pay for what you ship.\";\n/* LOCKED: pricing-copy END */",
        after,
        stays: None,
        lines: Some((12, 14)),
        note: Some("Approved launch copy."),
        asked_by: Some("Claude Code, Edit tool"),
        agent_says: Some("Shorten the hero tagline"),
    }
}

/// Why: the card is what a person reads before saying yes, so its exact words are the
/// product. Every host shows this same text.
#[test]
fn a_region_change_reads_as_one_plain_card() {
    let after = "/* LOCKED: pricing-copy START */\nexport const tagline = \"Ship faster.\";\n/* LOCKED: pricing-copy END */";
    assert_eq!(
        fields(&region(Some(after)), CHAT_LINES),
        "  File         src/pricing.ts
  Lock         \"pricing-copy\", lines 12-14
  Note         Approved launch copy.
  Change       1 line changed
               - export const tagline = \"Pay for what you ship.\";
               + export const tagline = \"Ship faster.\";
  Asked by     Claude Code, Edit tool
  Agent says   \"Shorten the hero tagline\"
  If approved  this exact new text is allowed once. The lock stays on.
"
    );
}

#[test]
fn a_removal_says_the_lock_goes_away_and_shows_no_diff() {
    let card = fields(&region(None), CHAT_LINES);
    assert!(
        card.contains("removes the lock and the text inside it"),
        "{card}"
    );
    assert!(
        card.contains("the lock and the text inside it are removed"),
        "{card}"
    );
    assert!(!card.contains("- export"), "{card}");
}

#[test]
fn a_long_diff_stops_and_says_how_much_is_left() {
    let before = (0..30)
        .map(|n| format!("old {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    let after = (0..30)
        .map(|n| format!("new {n}"))
        .collect::<Vec<_>>()
        .join("\n");
    let change = Change {
        path: "data.json",
        id: WHOLE_FILE,
        before: &before,
        after: Some(&after),
        stays: None,
        lines: None,
        note: None,
        asked_by: None,
        agent_says: None,
    };
    let card = fields(&change, PROMPT_LINES);
    assert_eq!(card.matches("- old").count(), 6, "{card}");
    assert!(
        card.contains("... 54 lines not shown; `lock approve` shows all of it"),
        "{card}"
    );
    assert!(card.contains("whole file"), "{card}");
    assert!(card.contains("30 lines changed"), "{card}");
    assert!(
        card.contains("this exact new content is allowed once. The file stays locked."),
        "{card}"
    );
    assert!(!card.contains("Asked by"), "{card}");
    assert!(!card.contains("Note"), "{card}");
}

#[test]
fn only_the_lines_that_differ_are_shown() {
    let (removed, added) = changed_lines("a\nb\nc\nd", Some("a\nB\nX\nd"));
    assert_eq!(removed, ["b", "c"]);
    assert_eq!(added, ["B", "X"]);
    let (removed, added) = changed_lines("a\nd", Some("a\nb\nd"));
    assert!(removed.is_empty());
    assert_eq!(added, ["b"]);
}

#[test]
fn line_endings_alone_are_named_as_such() {
    let change = Change {
        before: "a\r\nb",
        after: Some("a\nb"),
        ..region(None)
    };
    assert_eq!(summary(&change), "only line endings change");
}

#[test]
fn a_shell_command_is_named_by_its_first_line() {
    assert_eq!(
        describe("Codex", "shell", Some("sed -i s/a/b/ x.ts\nrm y")),
        "Codex, shell command `sed -i s/a/b/ x.ts ...`"
    );
    assert_eq!(describe("Cursor", "Write", None), "Cursor, Write tool");

    // The command that a person pastes is one argument per name, or leaves names out.
    let main = Some("main");
    assert_eq!(
        approve_command(main, &["tag", "a/b.json"], false),
        (
            "lock approve --base main tag a/b.json".into(),
            String::new()
        )
    );
    assert_eq!(
        approve_command(Some("a;b"), &["it's $x.json", "--all"], true).0,
        "lock approve --base 'a;b' -- 'it'\\''s $x.json' --all"
    );
    let (command, names) = approve_command(Some("a;b"), &["it's $x.json"], false);
    assert_eq!(command, "lock approve --base <ref>");
    assert!(names.contains("ref: a;b"), "{names}");
    assert!(names.contains("change: it's $x.json"), "{names}");
    let (command, names) = approve_command(None, &["a\u{1b}[2K\nb"], true);
    assert_eq!(command, "lock approve");
    assert!(names.contains("change: a\\u{1b}[2K\\nb"), "{names}");
    assert_eq!(visible("a\u{202e}b\r\nc\rd"), "a\\u{202e}b\r\nc\\u{d}d");
}
