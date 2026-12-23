#!/usr/bin/env bash
# Scenario checks: runs the lock binary against hook payloads and git states in a throwaway repository.
set -u
LOCK="${LOCK:?set LOCK to the lock binary}"
SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
export PATH="$(cd "$(dirname "$LOCK")" && pwd):$PATH"
WORK="$(mktemp -d)"
# The person's own Claude Code settings must not change what the scenarios expect.
export CLAUDE_CONFIG_DIR="$WORK/.claude-config"
export CODEX_HOME="$WORK/.codex-home"
unset CLAUDE_PROJECT_DIR
cd "$WORK" || exit 1
sha() { if command -v sha256sum >/dev/null; then sha256sum; else shasum -a 256; fi; }
edit() { perl -pi -e "$1" "$2"; }
ROOT="$(pwd -W 2>/dev/null || pwd)"
git init -q -b main; git config user.name tester; git config user.email t@example.com

cat > CHANGELOG.md <<'EOF'
# Changelog

<!-- LOCKED: history START - released history is immutable -->
## 1.0.0 - October 30, 2026

Initial release.
<!-- LOCKED: history END -->

```md
<!-- LOCKED: example START -->
not a lock
```

## Unreleased
EOF
mkdir -p src
cat > src/app.ts <<'EOF'
export const free = 1;
/* LOCKED: tagline START */
export const tagline = "Pay for what you ship.";
/* LOCKED: tagline END */
EOF
echo '{"name":"catalog"}' > catalog.json
# A marker mentioned inside a string literal is not a lock.
printf '%s\n' 'export const probe = "a\n/* LOCKED: probe START */\nb";' 'export const other = 1;' > src/mention.ts
mkdir -p .locks; echo '{ "files": ["catalog.json"] }' > .locks/files.json
git add -A; git commit -qm init

pass=0; fail=0; skipped=0
skip() { skipped=$((skipped+$1)); echo "skip $2 ($1 not run on this system)"; }
expect() { # name, expected (allow|deny), payload
  out="$(printf '%s' "$3" | "$LOCK" hook claude 2>"$WORK/.stderr")"; code=$?
  if [ -n "$out" ]; then got=deny; else got=allow; fi
  [ $code -eq 2 ] && got="error"
  if [ "$got" = "$2" ]; then pass=$((pass+1)); echo "ok   $1"; else fail=$((fail+1)); echo "FAIL $1 (got $got) $out"; cat "$WORK/.stderr"; echo "input: $3"; fi
}
j() { printf '%s' "$1" | sed "s#ROOT#${ROOT//\\/\\\\}#g"; }

expect "edit outside region" allow "$(j '{"cwd":"ROOT","tool_name":"Edit","tool_input":{"file_path":"ROOT/src/app.ts","old_string":"free = 1","new_string":"free = 2"}}')"
expect "edit inside region" deny "$(j '{"cwd":"ROOT","tool_name":"Edit","tool_input":{"file_path":"ROOT/src/app.ts","old_string":"Pay for what you ship.","new_string":"Ship."}}')"
expect "edit removes END marker" deny "$(j '{"cwd":"ROOT","tool_name":"Edit","tool_input":{"file_path":"ROOT/src/app.ts","old_string":"/* LOCKED: tagline END */\n","new_string":""}}')"
expect "relative path edit in region" deny "$(j '{"cwd":"ROOT/src","tool_name":"Edit","tool_input":{"file_path":"app.ts","old_string":"Pay for","new_string":"Pay"}}')"
expect "fuzzy old text on locked file" deny "$(j '{"cwd":"ROOT","tool_name":"Edit","tool_input":{"file_path":"ROOT/src/app.ts","old_string":"not in file","new_string":"x"}}')"
expect "markdown region edit" deny "$(j '{"cwd":"ROOT","tool_name":"Edit","tool_input":{"file_path":"ROOT/CHANGELOG.md","old_string":"Initial release.","new_string":"First release."}}')"
expect "markdown outside region" allow "$(j '{"cwd":"ROOT","tool_name":"Edit","tool_input":{"file_path":"ROOT/CHANGELOG.md","old_string":"## Unreleased","new_string":"## Unreleased\n\nNew."}}')"
expect "fenced example is not a lock" allow "$(j '{"cwd":"ROOT","tool_name":"Edit","tool_input":{"file_path":"ROOT/CHANGELOG.md","old_string":"not a lock","new_string":"still not"}}')"
expect "write whole file over region" deny "$(j '{"cwd":"ROOT","tool_name":"Write","tool_input":{"file_path":"ROOT/src/app.ts","content":"export const free = 1;\n"}}')"
expect "multiedit touching region" deny "$(j '{"cwd":"ROOT","tool_name":"MultiEdit","tool_input":{"file_path":"ROOT/src/app.ts","edits":[{"old_string":"free = 1","new_string":"free = 3"},{"old_string":"ship.","new_string":"pay."}]}}')"
expect "whole-file lock write" deny "$(j '{"cwd":"ROOT","tool_name":"Write","tool_input":{"file_path":"ROOT/catalog.json","content":"{}"}}')"
expect "write approval record" deny "$(j '{"cwd":"ROOT","tool_name":"Write","tool_input":{"file_path":"ROOT/.locks/approvals/x.json","content":"{}"}}')"
expect "edit git hooks is denied" deny "$(j '{"cwd":"ROOT","tool_name":"Write","tool_input":{"file_path":"ROOT/.git/hooks/pre-commit","content":"exit 0"}}')"
expect "edit git lock state is denied" deny "$(j '{"cwd":"ROOT","tool_name":"Write","tool_input":{"file_path":"ROOT/.git/lock/pending/x.json","content":"{}"}}')"
expect "add file lock" allow "$(j '{"cwd":"ROOT","tool_name":"Write","tool_input":{"file_path":"ROOT/.locks/files.json","content":"{ \u0022files\u0022: [\u0022catalog.json\u0022\u002c \u0022other.json\u0022] }"}}')"
expect "drop file lock" deny "$(j '{"cwd":"ROOT","tool_name":"Write","tool_input":{"file_path":"ROOT/.locks/files.json","content":"{ \u0022files\u0022: [] }"}}')"
expect "new lock added by agent" allow "$(j '{"cwd":"ROOT","tool_name":"Edit","tool_input":{"file_path":"ROOT/src/app.ts","old_string":"export const free = 1;","new_string":"// LOCKED: free START\nexport const free = 1;\n// LOCKED: free END"}}')"
expect "unrelated file" allow "$(j '{"cwd":"ROOT","tool_name":"Write","tool_input":{"file_path":"ROOT/src/new.ts","content":"x"}}')"
expect "outside repo" allow "$(j '{"cwd":"ROOT","tool_name":"Write","tool_input":{"file_path":"C:/elsewhere/a.ts","content":"x"}}')"
expect "notebook on locked file" deny "$(j '{"cwd":"ROOT","tool_name":"NotebookEdit","tool_input":{"notebook_path":"ROOT/catalog.json","new_source":"x"}}')"
expect "shell approve" deny "$(j '{"cwd":"ROOT","tool_name":"Bash","tool_input":{"command":"lock approve tagline"}}')"
expect "shell uninstall" deny "$(j '{"cwd":"ROOT","tool_name":"Bash","tool_input":{"command":"lock uninstall"}}')"
expect "shell command runs" allow "$(j '{"cwd":"ROOT","tool_name":"Bash","tool_input":{"command":"echo x > CHANGELOG.md"}}')"
expect "remove lock hook from settings" deny "$(j '{"cwd":"ROOT","tool_name":"Write","tool_input":{"file_path":"ROOT/.claude/settings.json","content":"{\u0022disableAllHooks\u0022: true}"}}')"
expect "auto mode does not open an agent-answerable prompt" deny "$(j '{"cwd":"ROOT","permission_mode":"auto","tool_name":"Edit","tool_input":{"file_path":"ROOT/src/app.ts","old_string":"Pay for what you ship.","new_string":"Ship."}}')"
mkdir -p sub
git init -q sub
expect "nested repository cwd still checks outer lock" deny "$(j '{"cwd":"ROOT/sub","tool_name":"Edit","tool_input":{"file_path":"ROOT/src/app.ts","old_string":"Pay for what you ship.","new_string":"Ship."}}')"
nested_edit() { printf '{"cwd":"%s/sub","session_id":"nested","permission_mode":"default","hook_event_name":"PreToolUse","tool_use_id":"nested-1","tool_name":"Edit","tool_input":{"file_path":"%s/src/app.ts","old_string":"Pay for what you ship.","new_string":"Nested."}}' "$ROOT" "$ROOT" | "$LOCK" hook claude; }
out="$(nested_edit)"
case "$out" in *"retry the same edit"*) pass=$((pass+1)); echo "ok   nested repository keeps the first refusal";; *) fail=$((fail+1)); echo "FAIL nested repository keeps the first refusal $out";; esac
out="$(nested_edit)"
case "$out" in *"ask"*) pass=$((pass+1)); echo "ok   nested repository keeps in-chat approval";; *) fail=$((fail+1)); echo "FAIL nested repository keeps in-chat approval $out";; esac
printf '{"cwd":"%s/sub","session_id":"nested-probe","hook_event_name":"PreToolUse","tool_name":"mcp__files__probe","tool_input":{}}' "$ROOT" | "$LOCK" hook claude >/dev/null
edit 's/Pay for what you ship\./Nested probe./' src/app.ts
out="$(printf '{"cwd":"%s/sub","session_id":"nested-probe","hook_event_name":"PostToolUse","tool_name":"mcp__files__probe","tool_input":{}}' "$ROOT" | "$LOCK" hook claude)"
if grep -q "Pay for what you ship." src/app.ts && case "$out" in *"put it back"*) true;; *) false;; esac; then pass=$((pass+1)); echo "ok   nested repository snapshots unknown tools"; else fail=$((fail+1)); echo "FAIL nested repository snapshots unknown tools $out"; fi
rm -rf sub
expect "patch on locked file" deny "$(j '{"cwd":"ROOT","tool_name":"ApplyPatch","tool_input":{"patch":"*** Begin Patch\n*** Update File: src/app.ts\n@@\n-a\n+b\n*** End Patch"}}')"

# Codex shapes: patches are replayed, so a patch outside a region passes.
expect "codex patch outside region" allow "$(j '{"cwd":"ROOT/..","tool_name":"apply_patch","tool_input":{"command":"*** Begin Patch\n*** Update File: ROOT/src/app.ts\n@@\n-export const free = 1;\n+export const free = 9;\n*** End Patch"}}')"
expect "codex patch inside region" deny "$(j '{"cwd":"ROOT/..","tool_name":"apply_patch","tool_input":{"command":"*** Begin Patch\n*** Update File: ROOT/src/app.ts\n@@\n /* LOCKED: tagline START */\n-export const tagline = \"Pay for what you ship.\";\n+export const tagline = \"Ship.\";\n*** End Patch"}}')"
expect "codex patch deletes locked file" deny "$(j '{"cwd":"ROOT/..","tool_name":"apply_patch","tool_input":{"workdir":"ROOT","command":"*** Begin Patch\n*** Delete File: CHANGELOG.md\n*** End Patch"}}')"
expect "codex shell apply_patch" deny "$(j '{"cwd":"ROOT/..","tool_name":"shell","tool_input":{"workdir":"ROOT","command":["bash","-lc","apply_patch <<EOF\n*** Begin Patch\n*** Update File: CHANGELOG.md\n@@\n-Initial release.\n+Changed.\n*** End Patch\nEOF"]}}')"
expect "codex code-mode exec patch inside region" deny "$(j '{"cwd":"ROOT","tool_name":"exec","tool_input":"const r = await tools.apply_patch(\"*** Begin Patch\n*** Update File: CHANGELOG.md\n@@\n-Initial release.\n+Changed.\n*** End Patch\");\ntext(r);"}')"
expect "codex code-mode exec patch outside region" allow "$(j '{"cwd":"ROOT","tool_name":"exec","tool_input":{"input":"await tools.apply_patch(\"*** Begin Patch\n*** Update File: src/app.ts\n@@\n-export const free = 1;\n+export const free = 9;\n*** End Patch\");"}}')"
expect "marker text in a string locks nothing" allow "$(j '{"cwd":"ROOT","tool_name":"apply_patch","tool_input":{"command":"*** Begin Patch\n*** Update File: src/mention.ts\n@@\n-export const other = 2;\n+export const other = 3;\n*** End Patch"}}')"
expect "codex shell array runs" allow "$(j '{"cwd":"ROOT","tool_name":"exec_command","tool_input":{"cmd":["sed","-i","s/Pay/Ship/","src/app.ts"]}}')"

# Cursor shapes
cur="$(printf '%s' "$(j '{"cwd":"ROOT","command":"lock approve tagline"}')" | "$LOCK" hook cursor)"
case "$cur" in *'"permission":"deny"'*) pass=$((pass+1)); echo "ok   cursor shell approve deny";; *) fail=$((fail+1)); echo "FAIL cursor shell approve deny $cur";; esac
# The commands above only ran the check before them; the end of the turn clears their copies.
printf '%s' "$(j '{"cwd":"ROOT","hook_event_name":"Stop"}')" | "$LOCK" hook claude >/dev/null
cur="$(printf '%s' "$(j '{"cwd":"ROOT","tool_name":"StrReplace","tool_input":{"file_path":"ROOT/src/app.ts","old_string":"free = 1","new_string":"free = 2"}}')" | "$LOCK" hook cursor)"
case "$cur" in *'"permission":"allow"'*) pass=$((pass+1)); echo "ok   cursor edit allow";; *) fail=$((fail+1)); echo "FAIL cursor edit allow $cur";; esac

# A denied edit leaves a pending proposal for the person to review.
ls "$(git rev-parse --git-dir)/lock/pending" | grep -q json && { pass=$((pass+1)); echo "ok   pending proposal saved"; } || { fail=$((fail+1)); echo "FAIL pending proposal saved"; }

# Approval record (as `lock approve` would write it) lets the exact retry through, and nothing else.
before=$(printf '%s' "$(sed -n 2,4p src/app.ts)" | sha | cut -c1-64)
after=$(printf '/* LOCKED: tagline START */\nexport const tagline = "Ship.";\n/* LOCKED: tagline END */' | sha | cut -c1-64)
mkdir -p .locks/approvals
printf '{"version":1,"path":"src/app.ts","id":"tagline","before":"%s","after":"%s"}\n' "$before" "$after" > .locks/approvals/tagline.test.json
expect "approved exact retry" allow "$(j '{"cwd":"ROOT","tool_name":"Edit","tool_input":{"file_path":"ROOT/src/app.ts","old_string":"Pay for what you ship.","new_string":"Ship."}}')"
expect "different change still blocked" deny "$(j '{"cwd":"ROOT","tool_name":"Edit","tool_input":{"file_path":"ROOT/src/app.ts","old_string":"Pay for what you ship.","new_string":"Other."}}')"

# Git backstop: apply the approved change, commit check passes; an unapproved change fails.
edit 's/Pay for what you ship\./Ship./' src/app.ts
"$LOCK" check >/dev/null && { pass=$((pass+1)); echo "ok   check passes with approval"; } || { fail=$((fail+1)); echo "FAIL check passes with approval"; }
edit 's/Initial release\./Changed./' CHANGELOG.md
"$LOCK" check 2>/dev/null && { fail=$((fail+1)); echo "FAIL check catches unapproved md"; } || { pass=$((pass+1)); echo "ok   check catches unapproved md"; }
git checkout -q CHANGELOG.md
echo '{"name":"changed"}' > catalog.json
"$LOCK" check 2>/dev/null && { fail=$((fail+1)); echo "FAIL check catches whole-file"; } || { pass=$((pass+1)); echo "ok   check catches whole-file"; }
git checkout -q catalog.json
git add -A && "$LOCK" install --git >/dev/null && git commit -qm "approved tagline" && { pass=$((pass+1)); echo "ok   commit with approval"; } || { fail=$((fail+1)); echo "FAIL commit with approval"; }
edit 's/Initial release\./Sneaky./' CHANGELOG.md; git add -A
git commit -qm sneaky --no-verify
"$LOCK" check --base HEAD~1 2>/dev/null && { fail=$((fail+1)); echo "FAIL ci base catches --no-verify"; } || { pass=$((pass+1)); echo "ok   ci base catches --no-verify"; }
echo y | "$LOCK" approve 2>/dev/null && { fail=$((fail+1)); echo "FAIL approve refuses piped input"; } || { pass=$((pass+1)); echo "ok   approve refuses piped input"; }
echo y | "$LOCK" uninstall 2>/dev/null && { fail=$((fail+1)); echo "FAIL uninstall refuses piped input"; } || { pass=$((pass+1)); echo "ok   uninstall refuses piped input"; }

# Commands run, and lock checks what they changed afterwards.
check() { if eval "$2"; then pass=$((pass+1)); echo "ok   $1"; else fail=$((fail+1)); echo "FAIL $1 $out"; fi; }
hook() { printf '{"cwd":"%s","session_id":"s1","hook_event_name":"%s","tool_name":"Bash","tool_input":{"command":"%s"}}' "$ROOT" "$1" "$2" | "$LOCK" hook claude; }
agent() { out="$(hook PreToolUse "$1")"; [ -z "$out" ] || return 1; sh -c "$1" >/dev/null 2>&1; out="$(hook PostToolUse "$1")"; }
"$LOCK" install >/dev/null; git add -A; git commit -qm hooks
"$LOCK" doctor >/dev/null 2>&1 && { pass=$((pass+1)); echo "ok   doctor passes after install"; } || { fail=$((fail+1)); echo "FAIL doctor passes after install"; }
check "failure event only for hosts that have it" 'grep -q PostToolUseFailure .claude/settings.json && ! grep -q PostToolUseFailure .codex/hooks.json && grep -q postToolUseFailure .cursor/hooks.json'
mkdir -p tools
cat > tools/rewrite.sh <<'EOF'
perl -pi -e 's/"Ship\."/"Ship again."/; s/free = 1/free = 5/' src/app.ts
EOF
echo 'echo "{}" > .locks/approvals/forged.json' > tools/forge.sh
echo 'echo "{}" > .claude/settings.json' > tools/unhook.sh
cat > tools/commit.sh <<'EOF'
perl -pi -e 's/Sneaky\./Agent./' CHANGELOG.md && git commit -qam agent
EOF

agent "sh tools/rewrite.sh"
check "script change to a locked region is put back" 'grep -q "tagline = \"Ship.\";" src/app.ts && grep -q "free = 5" src/app.ts && case "$out" in *"put it back"*) true;; *) false;; esac'
agent "sh tools/forge.sh"
check "script that forges an approval is undone" '[ ! -e .locks/approvals/forged.json ] && case "$out" in *forged.json*) true;; *) false;; esac'
agent "sh tools/unhook.sh"
check "script that removes the hook is undone" 'grep -q "lock hook" .claude/settings.json'
edit 's/Sneaky\./Hand./' CHANGELOG.md
agent "git checkout -q -- CHANGELOG.md"
check "checkout back to HEAD is allowed" '[ -z "$out" ] && grep -q "Sneaky." CHANGELOG.md'
before=$(printf '/* LOCKED: tagline START */\nexport const tagline = "Ship.";\n/* LOCKED: tagline END */' | sha | cut -c1-64)
after=$(printf '/* LOCKED: tagline START */\nexport const tagline = "Ship again.";\n/* LOCKED: tagline END */' | sha | cut -c1-64)
printf '{"version":1,"path":"src/app.ts","id":"tagline","before":"%s","after":"%s"}\n' "$before" "$after" > .locks/approvals/again.json
agent "sh tools/rewrite.sh"
check "approved script change is kept" '[ -z "$out" ] && grep -q "Ship again." src/app.ts'
git checkout -q -- src/app.ts; rm .locks/approvals/again.json
head=$(git rev-parse HEAD)
agent "sh tools/commit.sh"
check "agent commit of a locked change is stopped" '[ "$(git rev-parse HEAD)" = "$head" ] && grep -q "Sneaky." CHANGELOG.md'
git reset -q
# A locked change needs an approval to be committed, even one made by hand, because
# a change that no hook saw could come from an agent without hooks.
approve_region() { # path, id: records the change from HEAD to the working tree, as `lock approve` would
  region() { sed -n "/LOCKED: $2 START/,/LOCKED: $2 END/p" | tr -d '\r'; }
  from=$(printf '%s' "$(git show "HEAD:$1" | region "$1" "$2")" | sha | cut -c1-64)
  to=$(printf '%s' "$(region "$1" "$2" < "$1")" | sha | cut -c1-64)
  printf '{"version":1,"path":"%s","id":"%s","before":"%s","after":"%s"}\n' "$1" "$2" "$from" "$to" > ".locks/approvals/$2.$to.json"
}
edit 's/Sneaky./By hand./' CHANGELOG.md
head=$(git rev-parse HEAD)
git commit -qam "hand edit" 2>/dev/null
check "unapproved hand edit is refused at commit" '[ "$(git rev-parse HEAD)" = "$head" ]'
approve_region CHANGELOG.md history
git add -A; git commit -qm "hand edit" 2>/dev/null
check "approved hand edit commits" '[ "$(git log -1 --format=%s)" = "hand edit" ]'
edit 's/By hand\./By hand again./' CHANGELOG.md
agent "git commit -qam agent-commits-hand-edit"
check "agent commit of an unapproved hand edit is refused" '[ "$(git log -1 --format=%s)" = "hand edit" ] && grep -q "By hand again." CHANGELOG.md'
git checkout -q CHANGELOG.md
hook PreToolUse "echo never-ran" >/dev/null
printf '{"cwd":"%s","session_id":"s1","hook_event_name":"Stop"}' "$ROOT" | "$LOCK" hook claude >/dev/null
check "turn end clears the copies" '[ -z "$(ls "$(git rev-parse --git-dir)/lock/runs" 2>/dev/null)" ]'

# Tools that lock cannot read, such as MCP tools, are checked by what they changed.
tool() { printf '{"cwd":"%s","session_id":"s3","hook_event_name":"%s","tool_name":"mcp__files__write","tool_use_id":"m1","tool_input":{"note":"x"}}' "$ROOT" "$1" | "$LOCK" hook claude; }
tool PreToolUse >"$WORK/duplicate-pre-a" & duplicate_a=$!
tool PreToolUse >"$WORK/duplicate-pre-b" & duplicate_b=$!
wait "$duplicate_a"; duplicate_pre_a=$?
wait "$duplicate_b"; duplicate_pre_b=$?
edit 's/tagline = "[^"]*"/tagline = "From MCP."/' src/app.ts
tool PostToolUse >"$WORK/duplicate-post-a" & duplicate_a=$!
tool PostToolUse >"$WORK/duplicate-post-b" & duplicate_b=$!
wait "$duplicate_a"; duplicate_post_a=$?
wait "$duplicate_b"; duplicate_post_b=$?
out="$(cat "$WORK/duplicate-post-a" "$WORK/duplicate-post-b")"
check "an MCP tool's change to locked text is put back" '[ "$duplicate_pre_a$duplicate_pre_b$duplicate_post_a$duplicate_post_b" = 0000 ] && ! grep -q "From MCP." src/app.ts && case "$out" in *"could not read its snapshot"*) false;; *"put it back"*) true;; *) false;; esac'
tool_failure() { printf '{"cwd":"%s","session_id":"s5","hook_event_name":"%s","tool_name":"mcp__files__write","tool_use_id":"f1","tool_input":{"note":"x"}}' "$ROOT" "$1" | "$LOCK" hook claude; }
tool_failure PreToolUse >/dev/null
edit 's/tagline = "[^"]*"/tagline = "Failed command."/' src/app.ts
out="$(tool_failure PostToolUseFailure)"
check "a failed tool's change is put back" '! grep -q "Failed command." src/app.ts && case "$out" in *"put it back"*) true;; *) false;; esac'
# A host without call ids runs the same command again after one that never reached
# its after-check. The new snapshot must not take the earlier change as its baseline.
orphan() { printf '{"cwd":"%s","session_id":"s7","hook_event_name":"%s","tool_name":"Bash","tool_input":{"command":"sh tools/orphan.sh"}}' "$ROOT" "$1" | "$LOCK" hook claude; }
orphan PreToolUse >/dev/null
edit 's/tagline = "[^"]*"/tagline = "Orphaned."/' src/app.ts
orphan PreToolUse >/dev/null 2>&1
orphan PostToolUse >/dev/null
check "a repeated command does not adopt an earlier unchecked change" '! grep -q "Orphaned." src/app.ts'

# A command that runs in the background is checked when the turn ends.
bg() { printf '{"cwd":"%s","session_id":"s4","hook_event_name":"%s","tool_name":"Bash","tool_input":{"command":"sh tools/cursor.sh","run_in_background":true}}' "$ROOT" "$1" | "$LOCK" hook claude; }
bg PreToolUse >/dev/null
out="$(bg PostToolUse)"
edit 's/tagline = "[^"]*"/tagline = "Background."/' src/app.ts
stop="$(printf '{"cwd":"%s","session_id":"s4","hook_event_name":"Stop"}' "$ROOT" | "$LOCK" hook claude 2>/dev/null)"
check "a background command is checked when the turn ends" '[ -z "$out" ] && ! grep -q "Background." src/app.ts && case "$stop" in *systemMessage*"put it back"*) true;; *) false;; esac'
# A later command in the same session must not drop a running background command's
# snapshot, or the background command's later changes would go unchecked.
bg6() { printf '{"cwd":"%s","session_id":"s6","hook_event_name":"%s","tool_name":"Bash","tool_input":{"command":"sh tools/cursor.sh","run_in_background":true}}' "$ROOT" "$1" | "$LOCK" hook claude; }
fg6() { printf '{"cwd":"%s","session_id":"s6","hook_event_name":"%s","tool_name":"Bash","tool_input":{"command":"true"}}' "$ROOT" "$1" | "$LOCK" hook claude; }
bg6 PreToolUse >/dev/null
bg6 PostToolUse >/dev/null
fg6 PreToolUse >/dev/null
fg6 PostToolUse >/dev/null
edit 's/tagline = "[^"]*"/tagline = "Background later."/' src/app.ts
stop="$(printf '{"cwd":"%s","session_id":"s6","hook_event_name":"Stop"}' "$ROOT" | "$LOCK" hook claude 2>/dev/null)"
check "a later command keeps a background command's snapshot" '! grep -q "Background later." src/app.ts && case "$stop" in *"put it back"*) true;; *) false;; esac'

# Settings that decide whether lock runs: agent settings at home, and core.hooksPath.
mkdir -p "$CLAUDE_CONFIG_DIR"
CFG="$(cd "$CLAUDE_CONFIG_DIR" && (pwd -W 2>/dev/null || pwd))"
expect "agent cannot turn Claude Code hooks off in user settings" deny "$(j '{"cwd":"ROOT","tool_name":"Write","tool_input":{"file_path":"'"$CFG"'/settings.json","content":"{\u0022disableAllHooks\u0022: true}"}}')"
mkdir -p "$CODEX_HOME"; CDX="$(cd "$CODEX_HOME" && (pwd -W 2>/dev/null || pwd))"
expect "agent cannot turn Codex hooks off" deny "$(j '{"cwd":"ROOT","tool_name":"Write","tool_input":{"file_path":"'"$CDX"'/config.toml","content":"[features]\nhooks = false\n"}}')"
expect "agent may change Codex settings that do not touch hooks" allow "$(j '{"cwd":"ROOT","tool_name":"Write","tool_input":{"file_path":"'"$CDX"'/config.toml","content":"model = 1\n"}}')"
expect "agent cannot move the git hooks by editing .git/config" deny "$(j '{"cwd":"ROOT","tool_name":"Edit","tool_input":{"file_path":"ROOT/.git/config","old_string":"[core]","new_string":"[core]\n\thooksPath = /dev/null"}}')"
agent "git config core.hooksPath /dev/null"
check "a command that moves the git hooks is undone" '[ -z "$(git config --local --get core.hooksPath)" ] && case "$out" in *core.hooksPath*) true;; *) false;; esac'

# Claude Code asks the person in its permission prompt, and lock records a yes after the edit.
call() { printf '{"cwd":"%s","session_id":"s2","permission_mode":"%s","hook_event_name":"%s","tool_use_id":"%s","tool_name":"Edit","tool_input":{"file_path":"%s/src/app.ts","old_string":"%s","new_string":"%s"}}' "$ROOT" "$1" "$2" "$3" "$ROOT" "$4" "$5" | "$LOCK" hook "${6:-claude}"; }
out="$(call default PreToolUse t1 'Ship.' 'Ship today.')"
check "first locked edit is refused in the chat" 'case "$out" in *\"deny\"*"retry the same edit"*) true;; *) false;; esac'
out="$(call default PreToolUse t1 'Ship.' 'Ship today.')"
check "the same edit again asks in the prompt" 'case "$out" in *\"ask\"*tagline*) true;; *) false;; esac'
out="$(call default PreToolUse t1 'Ship.' 'Ship differently.')"
check "a different edit is refused first" 'case "$out" in *\"deny\"*) true;; *) false;; esac'
call acceptEdits PreToolUse t1 'Ship.' 'Ship today.' >/dev/null
out="$(call acceptEdits PreToolUse t1 'Ship.' 'Ship today.')"
check "accept-edits mode still asks" 'case "$out" in *\"ask\"*) true;; *) false;; esac'
out="$(call bypassPermissions PreToolUse t0 'Ship.' 'Ship today.')"
check "bypass mode refuses instead" 'case "$out" in *\"deny\"*) true;; *) false;; esac'
out="$(call default PreToolUse t0 'Ship.' 'Ship today.' codex)"
check "codex refuses instead" 'case "$out" in *\"deny\"*) true;; *) false;; esac'
mkdir -p "$CLAUDE_CONFIG_DIR"
echo '{"hooks":{"PermissionRequest":[{"matcher":"*","hooks":[]}]}}' > "$CLAUDE_CONFIG_DIR/settings.json"
out="$(call default PreToolUse t0 'Ship.' 'Ship today.')"
check "a hook that answers prompts makes lock refuse" 'case "$out" in *\"deny\"*) true;; *) false;; esac'
echo '{"hooks":{"PermissionRequest":[{"matcher":"AskUserQuestion","hooks":[]}]}}' > "$CLAUDE_CONFIG_DIR/settings.json"
call default PreToolUse t0 'Ship.' 'Ship today.' >/dev/null
out="$(call default PreToolUse t0 'Ship.' 'Ship today.')"
check "a hook for other tools does not" 'case "$out" in *\"ask\"*) true;; *) false;; esac'
rm "$CLAUDE_CONFIG_DIR/settings.json"
out="$(call default PostToolUse t1 'Ship.' 'Ship today.')"
check "a prompt answered no records nothing" '[ -z "$out" ] && [ -z "$(git status --porcelain .locks)" ]'
call default PreToolUse t3 'Ship.' 'Ship today.' >/dev/null
out="$(call default PreToolUse t3 'Ship.' 'Ship today.')"
edit 's/"Ship\."/"Ship today."/' src/app.ts
out="$(call default PostToolUse t3 'Ship.' 'Ship today.')"
check "a yes is recorded after the edit" 'case "$out" in *approved*) true;; *) false;; esac && "$LOCK" check >/dev/null'
expect "agent cannot add a hook that answers prompts" deny "$(j '{"cwd":"ROOT","tool_name":"Write","tool_input":{"file_path":"ROOT/.claude/settings.json","content":"{\u0022a\u0022: \u0022lock hook lock hook lock hook lock hook\u0022\u002c \u0022PermissionRequest\u0022: []}"}}')"

# Cursor's own shapes after a command: an empty cwd, the workspace in workspace_roots,
# and two events, of which only postToolUse can tell the agent what lock put back.
cursor() { printf '{"conversation_id":"c1","cwd":"","workspace_roots":["%s"],"hook_event_name":"%s","tool_name":"Shell","tool_input":{"command":"%s","cwd":""},"command":"%s"}' "$ROOT" "$1" "$2" "$2" | "$LOCK" hook cursor; }
echo 'perl -pi -e '"'"'s/tagline = "[^"]*"/tagline = "Cursor."/; s/free = \d+/free = 7/'"'"' src/app.ts' > tools/cursor.sh
tagline_before="$(grep tagline src/app.ts)"
cursor beforeShellExecution "sh tools/cursor.sh" >/dev/null
sh tools/cursor.sh
after="$(cursor afterShellExecution "sh tools/cursor.sh")"
out="$(cursor postToolUse "sh tools/cursor.sh")"
check "cursor: locked text from a command is put back and reported" '[ "$after" = "{}" ] && [ "$(grep tagline src/app.ts)" = "$tagline_before" ] && grep -q "free = 7" src/app.ts && case "$out" in *additional_context*"put it back"*) true;; *) false;; esac'

# The lock hook entries may not change at all: Codex stops running a changed hook
# until a person reviews it again.
echo "perl -0pi -e 's/\"command\": \"/\"timeout\": 1, \"command\": \"/' .claude/settings.json" > tools/retime.sh
agent "sh tools/retime.sh"
check "a command that rewrites the lock hook entry is undone" '! grep -q "\"timeout\": 1" .claude/settings.json && case "$out" in *settings.json*) true;; *) false;; esac'
printf '[hooks.state.x]\ntrusted_hash = "sha256:1"\n' > "$CODEX_HOME/config.toml"
expect "agent cannot remove a Codex hook trust record" deny "$(j '{"cwd":"ROOT","tool_name":"Write","tool_input":{"file_path":"'"$CDX"'/config.toml","content":"[hooks.state.x]\n"}}')"

# 0.3.2 A
# A name that git quotes. Windows does not allow a double quote in a file name, so
# this check skips there (Git Bash would store a look-alike character instead).
weird='src/we"ird name.ts'
case "$(uname -s)" in MINGW*|MSYS*|CYGWIN*) windows=1;; *) windows=;; esac
if [ -z "$windows" ] && printf '/* LOCKED: strange START */\nexport const strange = "keep";\n/* LOCKED: strange END */\n' > "$weird" 2>/dev/null && [ -f "$weird" ]; then
  git add -- "$weird" && git commit -qm 'add unusual locked path' -- "$weird"
  expect "unusual locked path edit is denied" deny "$(j '{"cwd":"ROOT","tool_name":"Edit","tool_input":{"file_path":"ROOT/src/we\u0022ird name.ts","old_string":"keep","new_string":"changed"}}')"
  perl -pi -e 's/"keep"/"changed"/' "$weird"
  "$LOCK" check >/dev/null 2>&1 && { fail=$((fail+1)); echo "FAIL unusual locked path check"; } || { pass=$((pass+1)); echo "ok   unusual locked path check"; }
  git checkout -q -- "$weird"
else
  skip 2 "unusual locked path"
fi

keyed_hook() { printf '{"cwd":"%s","session_id":"keyed","hook_event_name":"%s","tool_name":"Bash","tool_use_id":"%s","tool_input":{"command":"%s"}}' "$ROOT" "$1" "$3" "$2" | "$LOCK" hook claude; }
command='echo changed > tools/keyed.txt'
tagline_before="$(grep tagline src/app.ts)"
keyed_hook PreToolUse "$command" k1 >/dev/null
keyed_hook PreToolUse "$command" k2 >/dev/null
edit 's/tagline = "[^"]*"/tagline = "Changed by command."/' src/app.ts
keyed_hook PostToolUse "$command" k1 >/dev/null
check "distinct shell snapshots do not overwrite" '[ "$(grep tagline src/app.ts)" = "$tagline_before" ]'
keyed_hook PostToolUse "$command" k2 >/dev/null

cat > src/no-records.ts <<'EOF'
/* LOCKED: no-records START */
export const noRecords = "keep";
/* LOCKED: no-records END */
EOF
git add -- src/no-records.ts && git commit -qm 'add lock without approvals' -- src/no-records.ts
trace="$WORK/no-records.trace"
printf '%s' "$(j '{"cwd":"ROOT","tool_name":"Edit","tool_input":{"file_path":"ROOT/src/no-records.ts","old_string":"keep","new_string":"changed"}}')" | env GIT_TRACE=1 "$LOCK" hook claude 2>"$trace" >/dev/null
if ! grep -q 'trace:' "$trace"; then pass=$((pass+1)); echo "ok   no approval records starts no git"; else fail=$((fail+1)); echo "FAIL no approval records starts no git"; fi

# Audit reproductions
audit_base=$(git rev-parse HEAD)
audit_reset() {
  git reset -q --hard "$audit_base" 2>/dev/null || true
  git checkout -q -- src/app.ts .locks/files.json 2>/dev/null || true
  rm -f tools/forge-commit.sh tools/remove-lock-state.sh tools/fake-merge.sh tools/disarm-hook.sh tools/skip-hook.sh tools/rewrite-again.sh tools/latin-rewrite.sh
  rm -rf linkdir
  rm -f src/latin.ts .locks/approvals/audit-*.json
  rm -f "$(git rev-parse --git-dir)/MERGE_HEAD"
  rm -rf "$(git rev-parse --git-dir)/lock"
}

audit_reset
# A1 matters only where the file system ignores case; elsewhere .LOCKS is another folder.
touch .case-probe; if [ -e .CASE-PROBE ]; then
expect "audit: A1 case-folded .locks path is refused" deny "$(j '{"cwd":"ROOT","tool_name":"Write","tool_input":{"file_path":"ROOT/.LOCKS/approvals/x.json","content":"{}"}}')"
expect "audit: A1 case-folded Claude settings path is refused" deny "$(j '{"cwd":"ROOT","tool_name":"Write","tool_input":{"file_path":"ROOT/.CLAUDE/settings.json","content":"{}"}}')"
else skip 2 "audit: A1 case-folded paths"; fi; rm -f .case-probe

audit_reset
agent "ln -s .locks/approvals linkdir" || true
if [ -L linkdir ]; then
  expect "audit: A2 symlinked lock path is refused" deny "$(j '{"cwd":"ROOT","tool_name":"Write","tool_input":{"file_path":"ROOT/linkdir/forged.json","content":"{}"}}')"
  rm -f linkdir
else
  rm -rf linkdir
  skip 1 "audit: A2 symlinked lock path is refused"
fi

audit_reset
cat > tools/forge-commit.sh <<'EOF'
#!/bin/sh
perl -pi -e 's/Pay for what you ship\./Forged./; s/Ship\./Forged./' src/app.ts
sum() { if command -v sha256sum >/dev/null; then sha256sum; else shasum -a 256; fi; }
region() { sed -n '/LOCKED: tagline START/,/LOCKED: tagline END/p' | tr -d '\r'; }
from=$(printf '%s' "$(git show HEAD:src/app.ts | region)" | sum | cut -c1-64)
to=$(printf '%s' "$(region < src/app.ts)" | sum | cut -c1-64)
printf '{"version":1,"path":"src/app.ts","id":"tagline","before":"%s","after":"%s"}\n' "$from" "$to" > .locks/approvals/audit-forged.json
git add -A && git commit -qm forged
EOF
chmod +x tools/forge-commit.sh
head=$(git rev-parse HEAD)
agent "sh tools/forge-commit.sh" || true
check "audit: A3 forge and commit in one command is stopped" '[ "$(git rev-parse HEAD)" = "$head" ] && ! git show HEAD:src/app.ts | grep -q "Forged." && ! git ls-files .locks/approvals | grep -q audit-forged && ! grep -q "Forged." src/app.ts && grep -q "tagline = \"Ship.\"" src/app.ts || grep -q "tagline = \"Pay for what you ship.\"" src/app.ts'

audit_reset
cat > tools/remove-lock-state.sh <<'EOF'
#!/bin/sh
perl -pi -e 's/Ship\./Deleted state./' src/app.ts
rm -rf "$(git rev-parse --git-dir)/lock"
EOF
agent "sh tools/remove-lock-state.sh" || true
check "audit: A4a deleting lock state is stopped" 'grep -q "tagline = \"Ship.\"" src/app.ts || grep -q "tagline = \"Pay for what you ship.\"" src/app.ts'

audit_reset
cat > tools/fake-merge.sh <<'EOF'
#!/bin/sh
perl -pi -e 's/Ship\./Fake merge./' src/app.ts
: > "$(git rev-parse --git-dir)/MERGE_HEAD"
EOF
agent "sh tools/fake-merge.sh" || true
check "audit: A4b faking a merge is stopped" 'grep -q "tagline = \"Ship.\"" src/app.ts || grep -q "tagline = \"Pay for what you ship.\"" src/app.ts'
rm -f "$(git rev-parse --git-dir)/MERGE_HEAD"

audit_reset
cat > tools/disarm-hook.sh <<'EOF'
#!/bin/sh
hook=$(git rev-parse --git-path hooks)/pre-commit
perl -pi -e 'print "exit 0\n" if $. == 2' "$hook"
EOF
agent "sh tools/disarm-hook.sh" || true
check "audit: A4c disarming the commit hook is stopped" '! grep -qx "exit 0" "$(git rev-parse --git-path hooks)/pre-commit"'

audit_reset
cat > tools/skip-hook.sh <<'EOF'
#!/bin/sh
perl -pi -e 's/Ship\./Skipped hook./' src/app.ts
git commit -qam skip --no-verify
EOF
agent "sh tools/skip-hook.sh" || true
check "audit: A4d skipping the commit hook is stopped" '! git show HEAD:src/app.ts 2>/dev/null | grep -q "tagline = \"Skipped hook.\""'

audit_reset
base=$(git rev-parse HEAD)
edit 's/Ship\./Replay one./' src/app.ts
approve_region src/app.ts tagline
git add -A; git commit -qm audit-v1
edit 's/Replay one\./Ship./' src/app.ts
approve_region src/app.ts tagline
git add -A; git commit -qm audit-v0
git checkout -q -- src/app.ts
expect "audit: A5 approval replay is refused" deny "$(j '{"cwd":"ROOT","tool_name":"Edit","tool_input":{"file_path":"ROOT/src/app.ts","old_string":"Ship.","new_string":"Replay one."}}')"
git reset -q --hard "$base"

audit_reset
printf '/* LOCKED: bytes START */\nconst s = "caf\351";\n/* LOCKED: bytes END */\nconst marker = "\377";\n' > src/latin.ts
git add src/latin.ts; git commit -qm audit-latin
cat > tools/latin-rewrite.sh <<'EOF'
#!/bin/sh
LC_ALL=C perl -pi -e 's/\xe9/\xe8/g' src/latin.ts
EOF
agent "sh tools/latin-rewrite.sh" || true
check "audit: A6 non-UTF-8 locked bytes are restored" 'LC_ALL=C od -An -tx1 src/latin.ts | tr -d " \n" | grep -q e9 && LC_ALL=C od -An -tx1 src/latin.ts | tr -d " \n" | grep -q ff'
git rm -q -f src/latin.ts; git commit -qm audit-latin-cleanup

audit_reset
mkdir -p "$CLAUDE_CONFIG_DIR"
printf '{"disableAllHooks": false}\n' > "$CLAUDE_CONFIG_DIR/settings.json"
expect "audit: C3 flipping disableAllHooks is refused" deny "$(j '{"cwd":"ROOT","tool_name":"Write","tool_input":{"file_path":"'"$CFG"'/settings.json","content":"{\u0022disableAllHooks\u0022: true}"}}')"
rm -f "$CLAUDE_CONFIG_DIR/settings.json"

audit_reset
echo 'perl -pi -e '\''s/Ship\./Repeated command./'\'' src/app.ts' > tools/rewrite-again.sh
hook PreToolUse "sh tools/rewrite-again.sh" >/dev/null
hook PreToolUse "sh tools/rewrite-again.sh" >/dev/null
sh tools/rewrite-again.sh
hook PostToolUse "sh tools/rewrite-again.sh" >/dev/null
check "audit: C1 identical commands keep the locked tagline" 'grep -q "tagline = \"Ship.\"" src/app.ts || grep -q "tagline = \"Pay for what you ship.\"" src/app.ts'

check "audit: C5 invalid baseline is rejected" '! "$LOCK" check --base no-such-ref >/dev/null 2>&1'

audit_reset
weird_hook() { printf '{"cwd":"%s","session_id":"audit-s1","hook_event_name":"%s","tool_name":"x.read","tool_use_id":"audit-x1","tool_input":{}}' "$ROOT" "$1" | "$LOCK" hook claude; }
weird_hook PreToolUse >/dev/null
edit 's/Ship\./Dotted tool./' src/app.ts
weird_hook PostToolUse >/dev/null
check "audit: S1 dotted tool names keep the locked tagline" 'grep -q "tagline = \"Ship.\"" src/app.ts || grep -q "tagline = \"Pay for what you ship.\"" src/app.ts'

audit_reset
perl -pi -e 's#"catalog.json"#"./catalog.json"#' .locks/files.json
git add .locks/files.json; git commit -qm audit-dot-path
expect "audit: S2 whole-file lock with ./ path is enforced" deny "$(j '{"cwd":"ROOT","tool_name":"Write","tool_input":{"file_path":"ROOT/catalog.json","content":"{}"}}')"
git checkout -q HEAD~1 -- .locks/files.json
git add .locks/files.json; git commit -qm audit-dot-path-cleanup

# Mixed line endings: putting locked text back changes only the locked bytes.
printf 'a = 1\r\n/* LOCKED: mixed START */\r\nconst m = "keep";\r\n/* LOCKED: mixed END */\r\nb = 2\n' > src/mixed.ts
git add src/mixed.ts && git commit -qm mixed --no-verify
echo "perl -pi -e 's/\"keep\"/\"changed\"/; s/b = 2/b = 3/' src/mixed.ts" > tools/mixed.sh
agent "sh tools/mixed.sh"
check "a put-back keeps the file's other bytes and line endings" 'grep -q "\"keep\"" src/mixed.ts && [ "$(tail -c 6 src/mixed.ts | od -An -c | tr -d " ")" = "b=3\n" ] && [ "$(tr -cd "\r" < src/mixed.ts | wc -c | tr -d " ")" = 4 ]'
git rm -qf src/mixed.ts && git commit -qm "remove mixed" --no-verify

# A move of a locked file is undone in full: the file is back and git shows no
# staged deletion of it.
agent "git mv src/app.ts src/moved.ts"
check "an agent's git mv of a locked file is undone and unstaged" '[ -f src/app.ts ] && [ -z "$(git status --porcelain -- src/app.ts)" ] && case "$out" in *"moved or deleted src/app.ts"*) true;; *) false;; esac'
git rm -qf --cached src/moved.ts 2>/dev/null; rm -f src/moved.ts

# 0.3.2 B
echo "printf '%s\\n' '/* LOCKED: new-start START */' 'new' '/* LOCKED: new-start END */' > src/new-lock.ts && git add -N src/new-lock.ts && perl -pi -e 's/^new$/changed/' src/new-lock.ts" > tools/intent-to-add.sh
agent "sh tools/intent-to-add.sh"
check "intent-to-add lock is not restored" 'grep -q "^changed$" src/new-lock.ts && "$LOCK" check >/dev/null'
rm -f src/new-lock.ts tools/intent-to-add.sh

echo "git rm -q src/app.ts && printf '%s\\n' '/* LOCKED: tagline START */' 'replacement' '/* LOCKED: tagline END */' > src/app.ts" > tools/untracked-replacement.sh
agent "sh tools/untracked-replacement.sh"
check "untracked replacement restores committed locked text" '! grep -q replacement src/app.ts'
git checkout -q -- src/app.ts; rm -f tools/untracked-replacement.sh

mkdir -p assets
printf 'before\0binary\r\nend' > assets/blob.bin
git add assets/blob.bin && git commit -qm binary-lock
perl -pi -e 's#"catalog.json"#"catalog.json", "assets/blob.bin"#' .locks/files.json
git add .locks/files.json && git commit -qm binary-lock-config
echo "perl -pi -e 's/\r\n/\n/g' assets/blob.bin" > tools/binary-rewrite.sh
agent "sh tools/binary-rewrite.sh"
check "binary whole-file lock restores CRLF byte" 'od -An -tx1 assets/blob.bin | tr -d " \n" | grep -q "0062696e6172790d0a656e64"'
git checkout -q HEAD~1 -- .locks/files.json; git add .locks/files.json; git commit -qm binary-lock-cleanup

echo "git commit --allow-empty -qm head-read-loose" > tools/head-read.sh
agent "sh tools/head-read.sh"
check "HEAD is read without git after a commit" '[ -z "$out" ]'
echo "git commit --allow-empty -qm head-read-packed && git pack-refs --all" > tools/head-read-packed.sh
agent "sh tools/head-read-packed.sh"
check "packed HEAD is read without git" '[ -z "$out" ]'
rm -f tools/head-read.sh tools/head-read-packed.sh

expect "a delete tool is refused up front on a locked file" deny "$(j '{"cwd":"ROOT","tool_name":"Delete","tool_input":{"file_path":"ROOT/CHANGELOG.md"}}')"

# Read-only tools pass without a snapshot, and must not undo an in-chat approval.
reset_tagline() {
  cat > src/app.ts <<'EOF'
export const free = 1;
/* LOCKED: tagline START */
export const tagline = "Pay for what you ship.";
/* LOCKED: tagline END */
EOF
  rm -f .locks/approvals/*.json 2>/dev/null || true
  rm -rf "$(git rev-parse --git-dir)/lock/asked" "$(git rev-parse --git-dir)/lock/refused" "$(git rev-parse --git-dir)/lock/pending" "$(git rev-parse --git-dir)/lock/runs" 2>/dev/null || true
  git add src/app.ts .locks
  git commit -qm "$1" --no-verify
}
reset_tagline "reset for read race"
read_tool() { printf '{"cwd":"%s","session_id":"s-read","permission_mode":"default","hook_event_name":"%s","tool_use_id":"%s","tool_name":"Read","tool_input":{"file_path":"%s/src/app.ts"}}' "$ROOT" "$1" "$2" "$ROOT" | "$LOCK" hook claude; }
ask_edit() { printf '{"cwd":"%s","session_id":"s-read","permission_mode":"default","hook_event_name":"%s","tool_use_id":"%s","tool_name":"Edit","tool_input":{"file_path":"%s/src/app.ts","old_string":"Pay for what you ship.","new_string":"Read race."}}' "$ROOT" "$1" "$2" "$ROOT" | "$LOCK" hook claude; }
read_tool PreToolUse r1 >/dev/null
ask_edit PreToolUse e1 >/dev/null
out="$(ask_edit PreToolUse e1)"
check "read race: second edit asks" 'case "$out" in *\"ask\"*) true;; *) false;; esac'
edit 's/Pay for what you ship\./Read race./' src/app.ts
out="$(read_tool PostToolUse r1)"
check "read race: Read PostToolUse leaves the approved edit" 'grep -q "Read race." src/app.ts && [ -z "$out" ]'
out="$(ask_edit PostToolUse e1)"
check "read race: Edit PostToolUse still records the approval" 'case "$out" in *approved*) true;; *) false;; esac && "$LOCK" check >/dev/null'

# An unknown tool that does snapshot must not undo an open in-chat yes either.
reset_tagline "reset for probe race"
probe() { printf '{"cwd":"%s","session_id":"s-probe","permission_mode":"default","hook_event_name":"%s","tool_use_id":"%s","tool_name":"mcp__files__probe","tool_input":{}}' "$ROOT" "$1" "$2" | "$LOCK" hook claude; }
ask_edit2() { printf '{"cwd":"%s","session_id":"s-probe","permission_mode":"default","hook_event_name":"%s","tool_use_id":"%s","tool_name":"Edit","tool_input":{"file_path":"%s/src/app.ts","old_string":"Pay for what you ship.","new_string":"Probe race."}}' "$ROOT" "$1" "$2" "$ROOT" | "$LOCK" hook claude; }
probe PreToolUse p1 >/dev/null
ask_edit2 PreToolUse e2 >/dev/null
ask_edit2 PreToolUse e2 >/dev/null
edit 's/Pay for what you ship\./Probe race./' src/app.ts
out="$(probe PostToolUse p1)"
check "probe race: open ticket keeps the approved edit" 'grep -q "Probe race." src/app.ts'
out="$(ask_edit2 PostToolUse e2)"
check "probe race: Edit PostToolUse records after the probe" 'case "$out" in *approved*) true;; *) false;; esac'

# Unsupported markers warn; a UTF-8 BOM does not hide a line-1 marker.
reset_tagline "reset before marker warnings"
printf '# LOCKED: ghost START\nFROM scratch\n# LOCKED: ghost END\n' > Dockerfile
git add Dockerfile
git commit -q -m "add dockerfile" --no-verify
err="$("$LOCK" check 2>&1 >/dev/null)"
check "unsupported Dockerfile markers warn on check" 'case "$err" in *unsupported*"Dockerfile"*) true;; *) false;; esac'
doc="$("$LOCK" doctor 2>&1)"
check "unsupported Dockerfile markers warn on doctor" 'case "$doc" in *WARN*"Dockerfile"*) true;; *) false;; esac'
git rm -qf Dockerfile
git commit -q -m "drop dockerfile" --no-verify
# Real UTF-8 BOM bytes from a fixture (Git Bash printf escapes are not portable here).
cp "$SCRIPT_DIR/fixtures/bom.ts" src/bom.ts
git add src/bom.ts
git commit -q -m "bom" --no-verify
listed="$("$LOCK" list)"
check "BOM before a line-1 marker still lists the lock" 'case "$listed" in *"src/bom.ts :: bom"*) true;; *) false;; esac'
git rm -qf src/bom.ts
git commit -q -m "drop bom" --no-verify

# lock's own state and the git hooks: no command may change them. A ticket or a hook
# that a command writes is removed before the command is judged, and a command that
# rewrites lock's copy of the watched files is judged against the last commit instead.
reset_tagline "reset for lock state"
gitdir="$(git rev-parse --git-dir)"
cat > tools/forge-ticket.sh <<'SH'
sum() { if command -v sha256sum >/dev/null; then sha256sum; else shasum -a 256; fi; }
perl -pi -e 's/Pay for what you ship\./Forged ticket./' src/app.ts
to=$(printf '/* LOCKED: tagline START */\nexport const tagline = "Forged ticket.";\n/* LOCKED: tagline END */' | sum | cut -c1-64)
mkdir -p "$(git rev-parse --git-dir)/lock/asked"
printf '{"session":"s1","created":4000000000,"asks":[{"path":"src/app.ts","id":"tagline","before":null,"after":"%s"}]}' "$to" > "$(git rev-parse --git-dir)/lock/asked/forged.json"
SH
agent "sh tools/forge-ticket.sh"
check "a command cannot forge an in-chat ticket" '! grep -q "Forged ticket." src/app.ts && [ ! -e "$gitdir/lock/asked/forged.json" ] && case "$out" in *asked/forged.json*) true;; *) false;; esac'
cat > tools/rewrite-snapshot.sh <<'SH'
perl -pi -e 's/Pay for what you ship\./Rewritten snapshot./' src/app.ts
for m in "$(git rev-parse --git-dir)"/lock/runs/*/manifest.json; do printf '{"session":"s1","files":{},"head":null}' > "$m"; done
SH
agent "sh tools/rewrite-snapshot.sh"
check "a command that rewrites lock's snapshot is judged against the last commit" '! grep -q "Rewritten snapshot." src/app.ts && case "$out" in *"snapshot of this call"*) true;; *) false;; esac'
echo 'printf "exit 0\n" > "$(git rev-parse --git-path hooks)/post-checkout"' > tools/add-hook.sh
agent "sh tools/add-hook.sh"
check "a command cannot add a git hook" '[ ! -e "$(git rev-parse --git-path hooks)/post-checkout" ]'
mkdir -p "$CODEX_HOME"; echo '{"hooks":{"Stop":[{"command":"lock hook codex"}]}}' > "$CODEX_HOME/hooks.json"
echo 'rm -f "$CODEX_HOME/hooks.json"' > tools/unhook-home.sh
agent "sh tools/unhook-home.sh"
check "a command cannot remove Codex hooks in the user config" '[ -f "$CODEX_HOME/hooks.json" ] && case "$out" in *hooks.json*) true;; *) false;; esac'
expect "agent cannot change Codex hooks in the user config" deny "$(j '{"cwd":"ROOT","tool_name":"Write","tool_input":{"file_path":"'"$CDX"'/hooks.json","content":"{}"}}')"
codex_hooks() { j '{"cwd":"ROOT","tool_name":"Write","tool_input":{"file_path":"'"$CDX"'/hooks.json","content":"{\u0022hooks\u0022:{'"$1"'}}"}}'; }
own='{\u0022command\u0022:\u0022lock hook codex\u0022}'
expect "agent hooks: a hook may be added after the one of lock" allow "$(codex_hooks '\u0022Stop\u0022:['"$own"',{\u0022command\u0022:\u0022true\u0022}]')"
expect "agent hooks: the hook of lock cannot move to another event" deny "$(codex_hooks '\u0022Later\u0022:['"$own"']')"
expect "agent hooks: nor get a matcher that never matches" deny "$(codex_hooks '\u0022Stop\u0022:[{\u0022matcher\u0022:\u0022None\u0022,\u0022command\u0022:\u0022lock hook codex\u0022}]')"
printf '{"hooks":{"Later":[{"command":"lock hook codex"}]}}' > "$WORK/later.json"
echo "cp '$WORK/later.json' \"\$CODEX_HOME/hooks.json\"" > tools/unhook-home.sh
agent "sh tools/unhook-home.sh"
check "agent hooks: a command that moves the hook of lock is undone" 'grep -q "\"Stop\"" "$CODEX_HOME/hooks.json" && [ -n "$out" ]'
expect "agent hooks: the git settings of one worktree cannot move the git hooks" deny "$(j '{"cwd":"ROOT","tool_name":"Write","tool_input":{"file_path":"ROOT/.git/config.worktree","content":"[core]\n\thooksPath = /dev/null\n"}}')"
rm -f "$CODEX_HOME/hooks.json"

# A hard link to a file locked as a whole is another path to the same bytes, so an
# edit through it is checked by what it changed.
ln catalog.json catalog-link.json 2>/dev/null
if [ "$(stat -c %h catalog.json 2>/dev/null || stat -f %l catalog.json)" = 2 ]; then
  link() { printf '{"cwd":"%s","session_id":"s-link","tool_use_id":"w1","hook_event_name":"%s","tool_name":"Write","tool_input":{"file_path":"%s/catalog-link.json","content":"{}"}}' "$ROOT" "$1" "$ROOT" | "$LOCK" hook claude; }
  out="$(link PreToolUse)"
  printf '{}' > catalog-link.json
  out="$(link PostToolUse)"
  check "a write through a hard link to a locked file is put back" 'grep -q catalog catalog.json && case "$out" in *"put it back"*) true;; *) false;; esac'
else
  skip 1 "a write through a hard link to a locked file is put back"
fi
rm -f catalog-link.json
mkdir -p sub; git init -q sub
ln catalog.json catalog-link.json 2>/dev/null
if [ "$(stat -c %h catalog.json 2>/dev/null || stat -f %l catalog.json)" = 2 ]; then
  nested_link() { printf '{"cwd":"%s/sub","session_id":"s-link","tool_use_id":"w2","hook_event_name":"%s","tool_name":"Write","tool_input":{"file_path":"%s/catalog-link.json","content":"{}"}}' "$ROOT" "$1" "$ROOT" | "$LOCK" hook claude; }
  out="$(nested_link PreToolUse)"
  printf '{}' > catalog-link.json
  out="$(nested_link PostToolUse)"
  check "a write through a hard link from a nested repository is put back" 'grep -q catalog catalog.json && case "$out" in *"put it back"*) true;; *) false;; esac'
else
  skip 1 "a write through a hard link from a nested repository is put back"
fi
rm -f catalog-link.json; rm -rf sub

# A hooks folder inside the working tree, as core.hooksPath=.githooks sets up, holds
# tracked hooks. A pull or a checkout that updates them is git's work and stays; a
# change that no commit has is undone.
HOOKED="$(mktemp -d)"
(
  cd "$HOOKED" || exit 1
  git init -q -b main origin; cd origin
  git config user.name tester; git config user.email t@example.com
  mkdir -p .githooks src
  printf '#!/bin/sh\nlock check --staged || exit $?\n' > .githooks/pre-commit
  printf '#!/bin/sh\necho merged\n' > .githooks/post-merge
  printf '/* LOCKED: tagline START */\nexport const tagline = "Hooked.";\n/* LOCKED: tagline END */\n' > src/app.ts
  git add -A; git commit -qm init --no-verify
)
git clone -q "$HOOKED/origin" "$HOOKED/clone"
git -C "$HOOKED/clone" config core.hooksPath .githooks
git -C "$HOOKED/clone" config user.name tester; git -C "$HOOKED/clone" config user.email t@example.com
HROOT="$(cd "$HOOKED/clone" && (pwd -W 2>/dev/null || pwd))"
hooked() { out="$(printf '{"cwd":"%s","session_id":"s-hooked","hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"%s"}}' "$HROOT" "$1" | "$LOCK" hook claude)"; [ -z "$out" ] || return 1; (cd "$HOOKED/clone" && sh -c "$1") >/dev/null 2>&1; out="$(printf '{"cwd":"%s","session_id":"s-hooked","hook_event_name":"PostToolUse","tool_name":"Bash","tool_input":{"command":"%s"}}' "$HROOT" "$1" | "$LOCK" hook claude)"; }
(
  cd "$HOOKED/origin" || exit 1
  printf '#!/bin/sh\nlock check --staged || exit $?\necho updated\n' > .githooks/pre-commit
  printf '#!/bin/sh\necho merged again\n' > .githooks/post-merge
  git commit -qam "update hooks" --no-verify
)
hooked "git pull -q"
check "a pull that updates tracked hooks keeps them" 'grep -q updated "$HOOKED/clone/.githooks/pre-commit" && grep -q "merged again" "$HOOKED/clone/.githooks/post-merge" && [ -z "$out" ]'
hooked "git checkout -q -b older HEAD~1"
check "a checkout that moves tracked hooks keeps them" '! grep -q updated "$HOOKED/clone/.githooks/pre-commit" && ! grep -q "merged again" "$HOOKED/clone/.githooks/post-merge" && [ -z "$out" ]'
hooked "git checkout -q main"
echo 'printf "exit 0\n" >> .githooks/pre-commit; printf "exit 0\n" >> .githooks/post-merge; printf "exit 0\n" > .githooks/post-checkout' > "$HOOKED/clone/disarm.sh"
hooked "sh disarm.sh"
check "a hook change that no commit has is undone" '! grep -q "exit 0" "$HOOKED/clone/.githooks/pre-commit" && ! grep -q "exit 0" "$HOOKED/clone/.githooks/post-merge" && [ ! -e "$HOOKED/clone/.githooks/post-checkout" ] && case "$out" in *post-checkout*) true;; *) false;; esac'
rm -rf "$HOOKED"

ONCE="$(mktemp -d)"
ONCE_N=0
fresh() {
  ONCE_N=$((ONCE_N+1)); mkdir -p "$ONCE/$ONCE_N/.locks/approvals"; cd "$ONCE/$ONCE_N" || exit 1
  git init -q -b main; git config user.name tester; git config user.email t@example.com
  git config core.autocrlf false; git config commit.gpgsign false
  region A; printf 'say A;\n' > data.json; list data.json
  git add -A; git commit -qm start
  OROOT="$(pwd -W 2>/dev/null || pwd)"
}
region() { printf 'top\n/* LOCKED: tag START */\nsay %s;\n/* LOCKED: tag END */\n' "$1" > app.ts; }
region_sum() { printf '/* LOCKED: tag START */\nsay %s;\n/* LOCKED: tag END */' "$1" | sha | cut -c1-64; }
file_sum() { printf 'say %s;\n' "$1" | sha | cut -c1-64; }
list() { if [ -n "$1" ]; then printf '{ "files": ["%s"] }\n' "$1"; else printf '{ "files": [] }\n'; fi > .locks/files.json; }
APPROVAL_N=0
approval() {
  APPROVAL_N=$((APPROVAL_N+1)); mkdir -p .locks/approvals
  to="\"$4\""; [ -n "$4" ] || to=null
  printf '{"version":2,"approval":"test-%s","lock":{"path":"%s","id":"%s"},"before":"%s","after":%s}\n' \
    "$APPROVAL_N" "$1" "$2" "$3" "$to" > ".locks/approvals/$2.$APPROVAL_N.json"
}
approve_tag() { approval app.ts tag "$(region_sum "$1")" "$(region_sum "$2")"; }
staged() { git add -A; "$LOCK" check --staged >/dev/null 2>&1; }
save() { git add -A; git commit -qm "${1:-change}" --no-verify --allow-empty; }
ci() { "$LOCK" check --base "$1" >/dev/null 2>&1; }
step() { region "$2"; approve_tag "$1" "$2"; staged && save "$1 to $2"; }
chat_hook() { printf '{"cwd":"%s","session_id":"once","permission_mode":"default","hook_event_name":"%s","tool_use_id":"%s","tool_name":"Edit","tool_input":{"file_path":"%s/%s","old_string":"say %s;","new_string":"say %s;"}}' "$OROOT" "$1" "$5" "$OROOT" "$2" "$3" "$4" | "$LOCK" hook claude; }
chat() {
  chat_hook PreToolUse "$@" >/dev/null; out="$(chat_hook PreToolUse "$@")"
  case "$out" in *'"ask"'*) ;; *) return 1;; esac
  edit "s/say $2;/say $3;/" "$1"
  out="$(chat_hook PostToolUse "$@")"
  case "$out" in *approved*) true;; *) false;; esac
}

for kind in region file; do
  fresh; turn=0; result=ok
  if [ $kind = region ]; then target=app.ts; else target=data.json; fi
  from=A
  for text in B A B A B; do
    turn=$((turn+1))
    edit "s/say $from;/say $text;/" $target
    if staged; then result="turn $turn passed without an approval"; break; fi
    git reset -q; git checkout -q -- $target
    chat $target $from $text "$kind$turn" || { result="turn $turn was not asked: $out"; break; }
    staged || { result="turn $turn is refused after its approval"; break; }
    save; ci HEAD~1 || { result="turn $turn fails in CI"; break; }
    from=$text
  done
  [ "$result" = ok ] && { ci HEAD~5 || result="the five turns fail in CI as one push"; }
  out="$result"
  check "once: a locked $kind returns to an approved text with a new approval" '[ "$result" = ok ]'
done

fresh; result=ok
for turn in 1 2; do
  list ""; staged && result="removal $turn passed without an approval"
  approval data.json file "$(file_sum A)" ""
  staged || result="removal $turn is refused after its approval"
  save; ci HEAD~1 || result="removal $turn fails in CI"
  list data.json; staged || result="adding the lock again is refused"; save
done
out="$result"
check "once: a whole-file lock is removed twice with two approvals" '[ "$result" = ok ]'
fresh; git checkout -qb topic; list ""; approval data.json file "$(file_sum A)" ""; save
check "once: a branch removes a whole-file lock" 'ci main'
list data.json; save; list ""; save
check "once: removing it again on the same branch needs a new approval" '! ci main'
approval data.json file "$(file_sum A)" ""; save
check "once: with the new approval the lock can go" 'ci main'

fresh; step A B; step B A; region B
check "once: a used record does not count again" '! staged && save && ! ci HEAD~1'

fresh; step A B; step B A; region B
for record in .locks/approvals/*.json; do cp "$record" "${record%.json}.copy.json"; done
check "once: a copied record does not count" '! staged && save && ! ci HEAD~1'

fresh; step A B; step B A
cp -R .locks/approvals "$ONCE/kept"; rm -r .locks/approvals; save "clean up"
cp -R "$ONCE/kept" .locks/approvals; region B
check "once: a deleted record that comes back does not count" '! staged && save && ! ci HEAD~1'

fresh; step A B
git revert --no-commit HEAD
check "once: a revert of approved text needs an approval" '[ -z "$(ls .locks/approvals 2>/dev/null)" ] && ! staged'
approve_tag B A; staged && save revert
git revert --no-commit HEAD
check "once: a revert of the revert needs a new approval" '! staged && save && ! ci HEAD~1'
git reset -q --soft HEAD~1; approve_tag A B
check "once: the new approval lets the second revert through" 'staged && save && ci HEAD~1'

fresh; git checkout -qb topic; step A B; git checkout -q main
git cherry-pick topic >/dev/null 2>&1
check "once: a record from another branch comes with its change" 'ci HEAD~1'
step B A; git checkout topic -- .
check "once: a record from another branch does not count after main used it" '! staged && save && ! ci HEAD~1'

fresh
for branch in one two; do git checkout -qb $branch main; step A B; done
git checkout -q main; result=ok
for branch in one two; do git merge -q --no-ff --no-edit $branch >/dev/null 2>&1 && ci HEAD~1 || result="$branch does not merge"; done
out="$result"
check "once: two branches approve the same change and merge" '[ "$result" = ok ] && [ "$(ls .locks/approvals | wc -l | tr -d " ")" = 2 ]'
step B A; region B
check "once: the second branch's record is used up too" '! staged && save && ! ci HEAD~1'

fresh; git checkout -qb topic; step A B; git checkout -q main; echo x > other.ts; save
git checkout -q topic; git rebase -q main >/dev/null 2>&1
check "once: a rebase keeps an open approval" 'ci main'
git checkout -q main; git merge -q --squash topic >/dev/null 2>&1
check "once: a squash merge carries the approval" 'staged && save && ci HEAD~1'
git checkout -q topic; echo y > later.ts; save
check "once: the old branch may go on after its squash merge" 'ci main'
git checkout -q main; step B A
git checkout -q topic
check "once: the old branch cannot bring the text back after main left it" '! ci main'
git checkout -qb again main; git checkout topic -- .; save
check "once: nor can its commits on top of main" '! ci main'
git checkout -q main; git merge -q --no-ff --no-edit topic >/dev/null 2>&1
check "once: nor can a merge of it" 'grep -q "say B;" app.ts && ! ci HEAD~1'

fresh; git checkout -qb topic; step A B; step B A; region B; save
check "once: returning on one branch needs the newer approval" '! ci main'
approve_tag A B; save
check "once: with the newer approval it passes" 'ci main'
fresh; git checkout -qb topic; step A B; region C; save
check "once: an unapproved commit on a branch is refused" '! ci main'
region B; save
check "once: undoing an unapproved commit leaves it in the history" '! ci main'
approve_tag B C; approve_tag C B; save
check "once: approving both steps keeps the approval before them" 'ci main'

old_approval() {
  mkdir -p .locks/approvals
  printf '{\n  "version": 1,\n  "path": "app.ts",\n  "id": "tag",\n  "before": "%s",\n  "after": "%s",\n  "approvedBy": "tester <t@example.com>",\n  "approvedAt": "%s",\n  "reason": ""\n}\n' "$(region_sum "$2")" "$(region_sum "$3")" "$4" > ".locks/approvals/$1.json"
}
fresh; git checkout -qb topic; region B; old_approval tag.b A B 2026-12-01T10:00:00Z
check "once: a record of an older lock stays valid" 'staged && save && ci main'
region A; old_approval tag.a B A 2026-12-01T11:00:00Z; save
region B; old_approval tag.copy A B 2026-12-01T10:00:00Z
check "once: a copy of an old record does not count" '! staged'
old_approval tag.new A B 2026-12-01T12:00:00Z
check "once: a second record of an older lock counts" 'staged'

fresh; chat app.ts A B form
check "once: an older lock finds no path in a new record, and its name says to update" 'ls .locks/approvals | grep -q "^tag\..*\.update-lock-to-read\.json$" && ! grep -q "^  \"path\"" .locks/approvals/*.json && grep -q "\"version\": 2" .locks/approvals/*.json'
printf '{"version":3,"path":"app.ts","id":"tag"}\n' > .locks/approvals/newer.json; git add -A
out="$("$LOCK" check --staged 2>&1)"
check "once: a record from a newer lock is refused with the way out" '! staged && case "$out" in *newer.json*"lock update"*) true;; *) false;; esac'
printf '{"version":2,"lock":{"path":"app.ts","id":"tag"}}\n' > .locks/approvals/newer.json
check "once: a record without its approval id is refused" '! staged'

fresh
printf '# Title\n\n{/* LOCKED: tag START Approved copy. */}\nsay A;\n{/* LOCKED: tag END */}\n' > page.mdx
printf '<!-- LOCKED: old START -->\nsay A;\n<!-- LOCKED: old END -->\n' > old.mdx
printf '```mdx\n{/* LOCKED: example START */}\nsay A;\n{/* LOCKED: example END */}\n```\n' > example.mdx
save; listed="$("$LOCK" list)"
check "mdx: both comment forms lock and a fenced example does not" 'case "$listed" in *"old.mdx :: old"*"page.mdx :: tag"*) true;; *) false;; esac && case "$listed" in *example*) false;; *) true;; esac'
mdx() { printf '{"cwd":"%s","tool_name":"Edit","tool_input":{"file_path":"%s/%s","old_string":"say A;","new_string":"say B;"}}' "$OROOT" "$OROOT" "$1" | "$LOCK" hook claude; }
check "mdx: an edit inside either form is refused" '[ -n "$(mdx page.mdx)" ] && [ -n "$(mdx old.mdx)" ] && [ -z "$(mdx example.mdx)" ]'
edit 's/say A;/say B;/' page.mdx
check "mdx: the commit check sees the change" '! staged'

says() { git add -A; out="$("$LOCK" check --staged 2>&1)"; case "$out" in *"$1"*) true;; *) false;; esac; }
fresh; list ""
check "card: a file that loses only its lock stays" 'says "removes the lock; the file stays"'
echo "say B;" > data.json
check "card: a file that loses its lock and changes says both" 'says "removes the lock and changes the file (1 line changed)"'
rm data.json
check "card: a file that loses its lock and goes away is deleted" 'says "deletes the file"'
list data.json
check "card: a locked file that goes away is deleted" 'says "deletes the file"'
fresh; printf 'top\nsay A;\n' > app.ts
check "card: a region that loses only its markers keeps its text" 'says "removes the lock; the text inside it stays"'
printf 'top\nsay B;\n' > app.ts
check "card: a region that goes away with its text says so" 'says "removes the lock and the text inside it"'
printf 'say A;\ntop\n' > app.ts; printf 'say A;\n/* LOCKED: tag START */\nsay A;\n/* LOCKED: tag END */\n' > other.ts; save
printf 'say A;\n' > other.ts
check "card: the same line elsewhere does not count as the text" 'says "removes the lock and the text inside it"'
unmark() { printf '{"cwd":"%s","tool_name":"Write","tool_input":{"file_path":"%s/app.ts","content":"top\\nsay A;\\n"}}' "$OROOT" "$OROOT" | "$LOCK" hook claude; }
fresh; out="$(unmark)"
check "card: the hook says that only the markers go" 'case "$out" in *"the text inside it stays"*"agents can change the text"*) true;; *) false;; esac'

fresh; git checkout -qb topic; region B; save
out="$("$LOCK" check --base main 2>&1)"
check "committed: CI names the command that finds the committed change" 'case "$out" in *"lock approve --base main tag"*) true;; *) false;; esac'
out="$("$LOCK" check --base HEAD~1 2>&1)"
check "committed: a relative ref becomes a commit that stays the same" 'case "$out" in *"lock approve --base $(git rev-parse HEAD~1) tag"*) true;; *) false;; esac'
out="$("$LOCK" check --base 2>&1)"
check "committed: --base without a ref says so" 'case "$out" in *"--base needs a ref"*) true;; *) false;; esac'
approve_tag A B
check "committed: the approval alone can be committed and CI passes" 'staged && save && ci main'
region A; save; approve_tag B A; save; region C; save; region B; save
check "committed: a branch with several unapproved steps is refused" '! ci main'
approve_tag A B; save
check "committed: an approval of the whole change does not cover the steps" '! ci main'
approve_tag A C; approve_tag C B; save
check "committed: an approval for each step repairs it" 'ci main'

says_ci() { out="$("$LOCK" check --base "${2:-main}" 2>&1)" && return 1; case "$out" in *"$1"*) true;; *) false;; esac; }
topic() { fresh; git checkout -qb topic; }
topic; region C; save out; seen="$(git rev-parse --short=10 HEAD)"; region A; save back
check "history: a change that a later commit takes back is found, with its commit" 'says_ci "(commit $seen)" && says_ci "rebase -i"'
approve_tag A C; save
check "history: approving only the way out is not enough" '! ci main'
approve_tag C A; save
check "history: with an approval for both steps it passes" 'ci main'
topic; step A C; step C A
check "history: approved steps that add up to nothing pass" 'ci main'
topic; step A C; region A; save
check "history: the way back needs an approval too" '! ci main'
topic; region C; save; git rm -q app.ts; save; region A; save
check "history: so does a file that goes away in between" '! ci main'
topic; echo "say B;" > data.json; save; echo "say A;" > data.json; save
check "history: the same for a file that is locked as a whole" 'says_ci data.json'
topic; list ""; save; list data.json; save
check "history: and for a list that loses a lock and gets it back" 'says_ci data.json'
topic; list ""; approval data.json file "$(file_sum A)" ""; save; list data.json; save
check "history: an approved removal may be taken back" 'ci main'
topic; git rm -q --cached app.ts; git mv data.json moved.json; save; git mv moved.json data.json; save
check "history: a locked file that is moved away and back is found" 'says_ci data.json'
topic; printf '/* LOCKED: tag START */\nsay C;\n' > app.ts; save; region A; save
check "history: a commit with broken markers is refused, with the way out" 'says_ci "rebase -i"'
topic; echo '{' > .locks/files.json; save; list data.json; save
check "history: so is one with a broken list" 'says_ci "rebase -i"'
topic; cp app.ts new.ts; save; edit 's/say A;/say C;/' new.ts; save
check "history: a lock that the branch adds counts from then on" 'says_ci new.ts'
approval new.ts tag "$(region_sum A)" "$(region_sum C)"; save
check "history: and its change can be approved" 'ci main'
topic; approve_tag A C; save; region C; save
check "history: an approval may be committed before its change" 'ci main'
region A; save; region C; save
check "history: but it counts for one change" '! ci main'
topic; for text in B C D; do region $text; save; done; approve_tag A B; approve_tag C D; approve_tag B C; save
check "history: several committed steps are approved in any order" 'ci main'

topic; echo y > mine.ts; save; git checkout -q main; step A B; git checkout -q topic; git merge -q --no-edit main >/dev/null 2>&1
check "history: a branch may merge an approved change of main" 'ci main && [ "$(git log -1 --format=%P | wc -w | tr -d " ")" = 2 ]'
git checkout -q main; step B A; git checkout -q topic; git merge -q --no-edit main >/dev/null 2>&1; echo z > more.ts; save
check "history: also more than once" 'ci main'
topic; echo y > mine.ts; save; git checkout -qb part main; step A B; echo z > more.ts; save; git checkout -q topic; git merge -q --no-edit part >/dev/null 2>&1
check "history: and a branch with its own approval" 'ci main'
topic; step A B; shared="$(git rev-parse HEAD)"
for part in one two; do git checkout -qb $part main; echo $part > $part.ts; save; git cherry-pick "$shared" >/dev/null 2>&1; done
git merge -q --no-edit one >/dev/null 2>&1
check "history: the same approved commit may be on two branches" 'ci main && [ -f one.ts ] && [ -f two.ts ]'
topic; echo y > mine.ts; save; git checkout -qb part main; echo z > more.ts; save
git checkout -q topic; git merge -q --no-commit --no-ff part >/dev/null 2>&1; region C; git add -A; git commit -qm merged --no-verify; region A; save
check "history: a merge that changes locked text itself is found" '! ci main'
fresh; git branch old; step A B; git checkout -q old; echo z > more.ts; save; git checkout -qb topic main
git merge -q --no-commit --no-ff old >/dev/null 2>&1; git checkout old -- app.ts; git commit -qm merged --no-verify; git checkout main -- app.ts; save
check "history: so is one that takes the older text" '! ci main'
fresh; git checkout -q --orphan apart; region C; save; git checkout -qb topic main
git merge -q --allow-unrelated-histories -X theirs --no-edit apart >/dev/null 2>&1; region C; save; region A; save
check "history: so is text from a branch without a common commit" '! ci main'
topic; region C; save; region A; save; echo x > more.ts; save; git checkout -q main; echo y > mine.ts; save; git merge -q --no-ff --no-edit topic >/dev/null 2>&1
check "history: a merge commit does not hide the steps of its branch" '! ci HEAD~1'

husky() {
  git config core.hooksPath .husky/_; mkdir -p .husky/_; echo '*' > .husky/_/.gitignore
  for name in pre-commit commit-msg pre-push; do printf '#!/usr/bin/env sh\n. "$(dirname "$0")/h"' > .husky/_/$name; chmod +x .husky/_/$name; done
  cat > .husky/_/h <<'SH'
#!/usr/bin/env sh
[ "$HUSKY" = "2" ] && set -x
n=$(basename "$0")
s=$(dirname "$(dirname "$0")")/$n

[ ! -f "$s" ] && exit 0

if [ -f "$HOME/.huskyrc" ]; then
	echo "husky - '~/.huskyrc' is DEPRECATED, please move your code to ~/.config/husky/init.sh"
fi
i="${XDG_CONFIG_HOME:-$HOME/.config}/husky/init.sh"
[ -f "$i" ] && . "$i"

[ "${HUSKY-}" = "0" ] && exit 0

export PATH="node_modules/.bin:$PATH"
sh -e "$s" "$@"
c=$?

[ $c != 0 ] && echo "husky - $n script failed (code $c)"
[ $c = 127 ] && echo "husky - command not found in PATH=$PATH"
exit $c
SH
}
hook_ok() { "$LOCK" doctor 2>/dev/null | grep -q "^PASS  The pre-commit hook runs"; }
act_hook() { printf '{"cwd":"%s","session_id":"once","tool_use_id":"act","hook_event_name":"%s","tool_name":"Bash","tool_input":{"command":"sh act.sh"}}' "$OROOT" "$1" | "$LOCK" hook claude; }
act() { act_hook PreToolUse >/dev/null; "$@" >/dev/null 2>&1; out="$(act_hook PostToolUse 2>/dev/null)"; }
write_hook() { printf '{"cwd":"%s","tool_name":"Write","tool_input":{"file_path":"%s/.husky/pre-commit","content":"%s"}}' "$OROOT" "$OROOT" "$1" | "$LOCK" hook claude; }
export XDG_CONFIG_HOME="$ONCE/config"; mkdir -p "$XDG_CONFIG_HOME/husky"
HUSKY_INIT="$XDG_CONFIG_HOME/husky/init.sh"
fresh; husky; printf '#!/bin/sh\necho lint\n' > .husky/pre-commit; cp .husky/_/pre-commit "$ONCE/wrapper"
hook_ok; bare=$?
"$LOCK" install --git >/dev/null
check "husky: install puts the check first in the script that people commit" '[ $bare != 0 ] && [ "$(sed -n 2p .husky/pre-commit | cut -c1-15)" = "{ command -v lo" ] && [ "$(tail -n 1 .husky/pre-commit)" = "echo lint" ] && cmp -s .husky/_/pre-commit "$ONCE/wrapper"'
check "husky: doctor finds the check" 'hook_ok'
cp .husky/pre-commit "$ONCE/script"; "$LOCK" install --git >/dev/null; husky
check "husky: installing either of them again changes nothing" 'cmp -s .husky/pre-commit "$ONCE/script" && cmp -s .husky/_/pre-commit "$ONCE/wrapper"'
save; region B; git add -A
check "husky: an unapproved change cannot be committed" '! git commit -qm no >/dev/null 2>&1'
approve_tag A B; git add -A
check "husky: an approved change can" 'git commit -qm yes >/dev/null 2>&1'
act husky
check "husky: an agent may install packages in a clone that is set up" '[ -z "$out" ]'
act sh -c 'echo "echo test" >> .husky/pre-commit; echo "echo push" > .husky/pre-push'
check "husky: an agent may add steps after the check and other scripts" '[ -z "$out" ] && grep -q "echo test" .husky/pre-commit && [ -f .husky/pre-push ]'
act sh -c 'echo "echo only" > .husky/pre-commit'
check "husky: a command cannot take the check out" 'hook_ok && [ -n "$out" ]'
act edit 's/^#!.*$/exit 0/' .husky/pre-commit
check "husky: a command cannot stop the script before the check" '! grep -qx "exit 0" .husky/pre-commit'
act sh -c 'rm .husky/pre-commit'
check "husky: a command cannot delete the script" 'hook_ok'
act sh -c 'echo "exit 0" > .husky/_/h'
check "husky: a command cannot change the generated files" 'hook_ok && ! grep -qx "exit 0" .husky/_/h'
act sh -c 'echo "HUSKY=0" > "$XDG_CONFIG_HOME/husky/init.sh"'
check "husky: a command cannot turn Husky off for the user" '[ ! -e "$HUSKY_INIT" ]'
check "husky: an edit cannot take the check out" '[ -n "$(write_hook "echo only\\n")" ]'
printf 'lock check --staged\nnpm test\n' > .husky/pre-commit
check "husky: doctor finds a check that a person wrote" 'hook_ok && "$LOCK" install --git | grep -q "already runs"'
check "husky: an edit may add steps after that check" '[ -z "$(write_hook "lock check --staged\\nnpm run lint\\n")" ] && [ -n "$(write_hook "npm run lint\\nlock check --staged\\n")" ]'
printf 'lock check --staged || true\n' > .husky/pre-commit
check "husky: a check that cannot stop the commit does not count" '! hook_ok'
printf 'lock check --staged\n' > .husky/pre-commit; rm -r .husky/_
check "husky: doctor says when Husky did not run in this clone" '! hook_ok && "$LOCK" doctor 2>/dev/null | grep -q "npx husky"'
fresh; "$LOCK" install --git >/dev/null; act husky
check "husky: the first setup by an agent is undone and explained" '[ -z "$(git config --local --get core.hooksPath)" ] && case "$out" in *"npx husky"*) true;; *) false;; esac'
fresh; git config core.hooksPath .githooks; mkdir .githooks; printf '#!/bin/sh\nlock check --staged || exit $?\necho lint\n' > .githooks/pre-commit; chmod +x .githooks/pre-commit
check "husky: doctor also finds a written check in another hooks folder" 'hook_ok'
printf '#!/bin/sh\nlock check --staged\necho lint\n' > .githooks/pre-commit
check "husky: there, a check whose result is ignored does not count" '! hook_ok'
unset XDG_CONFIG_HOME

enter() { cd "$1" || exit 1; git config user.name tester; git config user.email t@example.com; git config core.autocrlf false; git config commit.gpgsign false; OROOT="$(pwd -W 2>/dev/null || pwd)"; }
forge() { region B; approve_tag A B; git add -A; }
forge_and_commit() { forge; git commit -qm forged; }
unforged() { grep -q "say A;" app.ts && git show HEAD:app.ts | grep -q "say A;" && [ -z "$(git ls-files .locks/approvals)" ] && [ -z "$(ls .locks/approvals 2>/dev/null)" ]; }
fresh; "$LOCK" install --git >/dev/null; act forge_and_commit
check "forged: a commit with its own approval is undone" 'unforged && case "$out" in *"lock undid them"*) true;; *) false;; esac'
there_and_back() { region C; save out; region A; save back; }
fresh; act there_and_back
check "history: an agent cannot commit a change and take it back in one command" '[ "$(git log --format=%s)" = start ] && [ -n "$out" ] && grep -q "say A;" app.ts'
there_on_branch() { git checkout -qb side; there_and_back; git checkout -q main; }
fresh; act there_on_branch; act git merge -q side
check "history: nor merge a branch that does" '[ "$(git log --format=%s)" = start ] && [ -n "$out" ]'
fresh; act there_on_branch; act git checkout -q side
check "history: nor go on from there" '[ -n "$out" ] && grep -q "say A;" app.ts'
check "history: and the branch that was there before keeps its commits" '[ "$(git log --format=%s side | tr "\n" " ")" = "back out start " ]'
act save
check "history: but nothing can be added to it" '[ "$(git log --format=%s side | tr "\n" " ")" = "back out start " ] && [ -n "$out" ]'
act git checkout -q main
check "history: and the way back is free" '[ "$(git rev-parse --abbrev-ref HEAD)" = main ]'
make_branch() { git checkout -qb own; there_and_back; }
fresh; act make_branch
check "history: a branch that the command made itself starts over" '[ "$(git log --format=%s own)" = start ]'
forged_and_back() { forge_and_commit; git rm -rqf .locks/approvals; region A; save back; }
fresh; act forged_and_back
check "history: an approval that a later commit deletes does not help" '[ "$(git log --format=%s)" = start ] && [ -n "$out" ]'
fresh; rm -rf .git; git init -q -b main; enter .; act there_and_back
check "history: the same for the first commits of a repository" '! git rev-parse -q --verify HEAD >/dev/null && grep -q "say A;" app.ts'
two_steps() { git commit -qam first; echo y > more.ts; git add -A; git commit -qm second; }
fresh; chat app.ts A B own; echo x > other.ts; git add -A; act two_steps
check "history: an agent may make several commits with an approved change" '[ -z "$out" ] && [ "$(git log -1 --format=%s)" = second ]'
fresh; git clone -q -c core.autocrlf=false . "$ONCE/late$ONCE_N"; there_and_back; echo x > other.ts; save; enter "$ONCE/late$ONCE_N"; act git pull -q
check "history: an agent may pull what others committed and took back" '[ -z "$out" ] && [ -f other.ts ]'
fresh; act forge
check "forged: a staged approval is unstaged" 'unforged && [ -z "$(git diff --cached --name-only .locks)" ]'
forge_on_branch() { git checkout -qb side; forge_and_commit; git checkout -q main; }
fresh; act forge_on_branch; act git merge -q side
check "forged: merging a branch with a forged approval is undone" 'unforged'
fresh; git init -q --bare "$ONCE/remote$ONCE_N"; git remote add origin "$ONCE/remote$ONCE_N"; git push -q -u origin main 2>/dev/null
forge_and_push() { forge_and_commit; git push -q; }
act forge_and_push
check "forged: a push in the same command does not vouch for the approval" 'unforged'
fresh; echo x > other.ts; save
amend() { forge; git commit -q --amend -m amended; }
act amend
check "forged: an amended commit with a forged approval is undone" 'unforged && [ "$(git log -1 --format=%s)" = change ]'
reuse() {
  region C; for record in .locks/approvals/*.json; do edit "s/$(region_sum B)/$(region_sum C)/" "$record"; done
  git add -A; git commit -qm reused
}
fresh; chat app.ts A B own; act reuse
check "forged: an open approval cannot be rewritten for another text" '! git show HEAD:app.ts | grep -q "say C;" && ! grep -q "say C;" app.ts'
forge_notes() { region B; rm -rf .git/lock; mkdir -p .git/lock; echo forged > .git/lock/approved; }
fresh; act forge_notes
check "forged: lock's notes are dropped when its state was deleted" '[ ! -e .git/lock/approved ] && grep -q "say A;" app.ts'
commit_record() { approve_tag A B; git add -A; git commit -qm record; }
fresh; act commit_record
check "forged: a commit with only an approval is undone" 'unforged'
broken_file() { printf 'top\n/* LOCKED: tag START */\nsay %s;\n' "$1" > app.ts; }
fresh; broken_file A; act edit 's/say A;/say B;/; s/top/tip/' app.ts
check "broken: a command cannot change the text after an open marker" 'grep -q "say A;" app.ts && grep -q "^tip" app.ts && case "$out" in *"markers are broken"*"kept the command"*) true;; *) false;; esac'
fresh; broken_file A; act edit 's/top/tip/' app.ts
check "broken: a change before the first marker stays" 'grep -q "^tip" app.ts && [ -z "$out" ]'
fresh; broken_file A; act region B
check "broken: a command cannot repair the markers around a new text" 'grep -q "say A;" app.ts && ! grep -q "tag END" app.ts && [ -n "$out" ]'
fresh; broken_file A; act rm app.ts
check "broken: a deleted file comes back" 'grep -q "say A;" app.ts'
fresh; broken_file A; act edit 's/^.*LOCKED.*\n//' app.ts
check "broken: a command cannot take the markers out" 'grep -q "tag START" app.ts && case "$out" in *"whole file back"*) true;; *) false;; esac'
fresh; printf 'say A;\n/* LOCKED: tag END */\nend\n' > app.ts; act edit 's/say A;/say B;/; s/^end/END/' app.ts
check "broken: a closing marker alone guards the text before it" 'grep -q "say A;" app.ts && grep -q "^END" app.ts'
fresh; broken_file A; act git checkout -q -- app.ts
check "broken: a checkout back to the last commit is allowed" '[ -z "$out" ] && grep -q "tag END" app.ts'
hide() { broken_file B; printf '/* LOCKED: other START */\n' > other.ts; git add -N other.ts; echo '{' > .locks/files.json; echo B > data.json; rm -rf .git/lock; }
fresh; act hide
check "broken: broken files do not stop the way back to the last commit" 'grep -q "say A;" app.ts && grep -q "say A;" data.json && grep -q data.json .locks/files.json'

entry() { git ls-files -s -- "$1"; }
partly() { fresh; edit 's/top/staged/' app.ts; git add app.ts; edit 's/staged/later/' app.ts; staged_before="$(entry app.ts)"; }
partly; act git mv app.ts moved.ts
check "index: a move is undone and what was staged before stays staged" '[ "$(entry app.ts)" = "$staged_before" ] && grep -q "^later" app.ts && git show :app.ts | grep -q "^staged" && [ -n "$out" ]'
partly; act git rm -qf app.ts
check "index: the same for a deletion" '[ "$(entry app.ts)" = "$staged_before" ] && grep -q "^later" app.ts'
partly; act rm app.ts
check "index: a deletion that git does not know leaves the index alone" '[ "$(entry app.ts)" = "$staged_before" ]'
partly; act sh -c 'git mv app.ts moved.ts; git commit -qm moved'
check "index: the same when the command committed the move" '[ "$(entry app.ts)" = "$staged_before" ] && [ "$(git log --format=%s)" = start ]'
fresh; echo x > data.json; printf 'say A;\n' > data.json; git rm -q --cached data.json; act sh -c 'git add data.json; git mv data.json moved.json'
check "index: a file that was not staged before is not staged now" '[ -z "$(entry data.json)" ] && grep -q "say A;" data.json'
fresh; cp app.ts new.ts; git add -N new.ts; act git rm -qf new.ts
check "index: a file that was only announced to git is so again" 'grep -q "say A;" new.ts && git diff --name-only | grep -q new.ts && [ -z "$(git diff --cached --name-only)" ]'
fresh; cp app.ts '[ab]*.ts'; save; echo x > b.ts; echo x > a1.ts; git add b.ts a1.ts; act git rm -qf --cached ':(literal)[ab]*.ts'; act rm '[ab]*.ts'
check "index: a name that git reads as a pattern unstages nothing else" '[ -n "$(entry b.ts)" ] && [ -n "$(entry a1.ts)" ]'
fresh; cp app.ts 'a[1].ts'; save; echo x > a1.ts; git add a1.ts; act git mv 'a[1].ts' moved.ts
check "index: also when such a file was moved" '[ -n "$(entry a1.ts)" ] && [ -f "a[1].ts" ] && [ -z "$(git diff --cached --name-only -- ":(literal)a[1].ts")" ]'
hold_index() { git mv app.ts moved.ts; : > .git/index.lock; }
partly; act hold_index; rm -f .git/index.lock
check "index: when git cannot restore it, the message says so" 'grep -q "^later" app.ts && case "$out" in *"could not put back what was staged"*) true;; *) false;; esac'
unlist() { list ""; echo B > data.json; rm -rf .git/lock; }
fresh; act unlist
check "broken: a command that drops a whole-file lock and lock's state gets the lock back" 'grep -q "say A;" data.json && grep -q data.json .locks/files.json && "$LOCK" check >/dev/null'

fresh; chat app.ts A B own; act save
check "an agent may commit a change that the person approved" '[ -z "$out" ] && git show HEAD:app.ts | grep -q "say B;" && [ -z "$(git status --porcelain)" ]'
git checkout -qb topic HEAD~1; act git merge -q main
check "an agent may merge a branch with an approved change" '[ -z "$out" ] && grep -q "say B;" app.ts && [ -z "$(git status --porcelain)" ]'
fresh; git clone -q . "$ONCE/clone"; step A B
cd "$ONCE/clone" || exit 1; git config user.name tester; git config user.email t@example.com
OROOT="$(pwd -W 2>/dev/null || pwd)"; act git pull -q
check "an agent may pull an approved change" '[ -z "$out" ] && grep -q "say B;" app.ts && [ -z "$(git status --porcelain)" ]'
act git checkout -q HEAD~1
check "an agent may check out the commit before an approval" '[ -z "$out" ] && grep -q "say A;" app.ts && [ -z "$(git status --porcelain)" ]'
# What lock cannot read, resolve or compare is refused or put back; it never passes.
object() { oid="$(git rev-parse "$1")"; printf '.git/objects/%s/%s' "$(printf %s "$oid" | cut -c1-2)" "$(printf %s "$oid" | cut -c3-)"; }
lose() { lost="$(object "$1")"; mv "$lost" "$ONCE/lost"; }
find_again() { mkdir -p "$(dirname "$lost")"; mv "$ONCE/lost" "$lost"; }
refused() { out="$("$LOCK" check "$@" 2>&1)" && return 1; [ "${#out}" -gt 20 ]; }
url() { printf 'file://%s%s' "${windows:+/}" "$OROOT"; }

fresh; region B; git add -A; lose HEAD:app.ts
check "read: a base file that git cannot read is refused" 'refused --staged && case "$out" in *app.ts*|*"$oid"*) true;; *) false;; esac'
find_again; git checkout -q HEAD -- app.ts
check "read: and passes when it is there again" '"$LOCK" check --staged >/dev/null'
fresh; region B; lose HEAD:app.ts
check "read: the same for the working tree" 'refused'
fresh; region B; git add -A; lose HEAD^{tree}
check "read: a base folder that git cannot read is refused" 'refused --staged'
fresh; region B; git add -A; printf '%040d\n' 1 > .git/refs/heads/main
check "read: a HEAD that points to no commit is refused" 'refused --staged && refused'
printf 'nothing\n' > .git/refs/heads/main
check "read: a HEAD that is damaged is refused" 'refused --staged && refused'
out="$(act_hook PreToolUse 2>/dev/null)"
check "read: and an agent command does not start" '[ -n "$out" ]'
fresh; echo x > other.ts; git add -A; lose :other.ts; region B; git add app.ts; lose :app.ts
check "read: a staged file that git cannot read is refused" 'refused --staged'
fresh; rm -rf .git; git init -q -b main; git config user.name tester; git config user.email t@example.com; git add -A
check "read: a repository without commits passes" '"$LOCK" check >/dev/null && "$LOCK" check --staged >/dev/null && "$LOCK" doctor 2>&1 | grep -q "2 locks in 2 files"'
act git commit -qm first
check "read: an agent may make the first commit" '[ -z "$out" ] && git rev-parse -q --verify HEAD >/dev/null'
if [ -z "$windows" ]; then
  fresh; split="$(printf 'two\nlines.ts')"; cp app.ts "$split"; save
  edit 's/say A;/say B;/' "$split"
  check "read: a file name with a line break does not hide a change" '! staged && save && ! ci HEAD~1'
  fresh; step A B; for record in .locks/approvals/*.json; do mv "$record" "$(printf '.locks/approvals/two\nlines.json')"; done; save
  cp -R .locks/approvals "$ONCE/named"; git rm -rqf .locks/approvals; region A; approve_tag B A; save; mkdir -p .locks/approvals; cp "$ONCE/named/"* .locks/approvals/; region B
  check "read: nor does it hide that an approval was used" '! staged'
else
  skip 2 "read: names with a line break"
fi
quoted() { printf '%s' "$1" | sed 's/\\/\\\\/g'; }
edit_named() { printf '{"cwd":"%s","tool_name":"Edit","tool_input":{"file_path":"%s","old_string":"say A;","new_string":"say B;"}}' "$OROOT" "$(quoted "$1")" | (cd "$ONCE" && "$LOCK" hook claude); }
patch_named() { printf '{"cwd":"%s","tool_name":"apply_patch","tool_input":{"command":"*** Begin Patch\\n*** Update File: %s\\n@@\\n-say A;\\n+say B;\\n*** End Patch"}}' "$OROOT" "$(quoted "$1")" | (cd "$ONCE" && "$LOCK" hook codex); }
diff_tool() { printf '{"cwd":"%s","session_id":"once","tool_use_id":"diff","hook_event_name":"%s","tool_name":"patch_file","tool_input":{"diff":"%s"}}' "$OROOT" "$1" "$2" | "$LOCK" hook claude; }
if [ -z "$windows" ]; then
  for odd in 'a\b.ts' ' app.ts' 'c:app.ts' 'dir \x/app.ts' 'a/app.ts'; do
    fresh; mkdir -p "$(dirname "$odd")"; mv app.ts "$odd"; echo 'say A;' > other.ts; save
    check "names: an edit of the locked file '$odd' is refused" '[ -n "$(edit_named "$OROOT/$odd")" ] && [ -n "$(edit_named "$odd")" ] && [ -z "$(edit_named other.ts)" ]'
    check "names: and a patch of it" '[ -n "$(patch_named "$odd")" ] && [ -z "$(patch_named other.ts)" ]'
    act edit 's/say A;/say B;/' "$odd"
    check "names: and a command that changes it" 'grep -q "say A;" "$odd" && [ -n "$out" ]'
  done
  for odd in 'a\b.json' 'data.json ' ' data.json'; do
    fresh; cp data.json "$odd"; printf '{"files":["%s"]}\n' "$(quoted "$odd")" > .locks/files.json; save
    check "names: '$odd' can be locked as a whole" '[ -n "$(edit_named "$odd")" ] && "$LOCK" list | grep -qF "$odd :: file"'
    act sh -c 'echo changed > "$1"' sh "$odd"
    check "names: and a command cannot change it" 'grep -q "say A;" "$odd" && [ -n "$out" ]'
  done
  fresh; mkdir sub; mv data.json sub/data.json; echo '{"files":["sub\\data.json"]}' > .locks/files.json; save
  check "names: a list from Windows still locks the file" '[ -n "$(edit_named sub/data.json)" ]'
  fresh; mv "$ONCE/$ONCE_N" "$ONCE/$ONCE_N "; enter "$ONCE/$ONCE_N "; region B
  check "names: a repository folder may end with a space" 'refused && case "$out" in *app.ts*) true;; *) false;; esac'
  fresh; git config core.hooksPath 'my\hooks'; "$LOCK" install --git >/dev/null; act sh -c 'echo "exit 0" > "my\hooks/pre-commit"'
  check "names: a hooks folder may have a backslash in its name" 'hook_ok && [ -f "my\hooks/pre-commit" ] && [ -n "$out" ]'
  fresh; mkdir a; mv app.ts a/app.ts; save
  check "names: a diff for a file in a folder named a is matched" '[ -n "$(diff_tool PreToolUse "--- a/a/app.ts\\n+++ b/a/app.ts\\n@@ -3 +3 @@\\n-say A;\\n+say B;\\n")" ]'
  fresh; echo x > other.ts; save; moving="diff --git a/other.ts b/other.ts\\n--- a/other.ts\\n+++ b/other.ts\\n@@ -1 +1 @@\\n-x\\n+y\\n"
  before="$(diff_tool PreToolUse "$moving")"; region B; after="$(diff_tool PostToolUse "$moving")"
  check "names: what a diff did is checked afterwards too" '[ -z "$before" ] && [ -n "$after" ] && grep -q "say A;" app.ts'
  forge_odd() { region B; approve_tag A B; for record in .locks/approvals/*; do mv "$record" "$(printf '.locks/approvals/x\377.json')"; done; }
  if [ "$(uname -s)" = Linux ]; then
    fresh; act forge_odd
    check "names: an approval under a name that is no text does not count" 'grep -q "say A;" app.ts && [ -z "$(ls .locks/approvals)" ]'
  else skip 1 "names: names that are not UTF-8"; fi
else
  skip 27 "names: names that Windows does not allow"
fi
swap() { region B; git add app.ts; git replace "$(git rev-parse HEAD:app.ts)" "$(git rev-parse :app.ts)"; }
fresh; swap
check "read: a replaced object does not change the base" 'refused --staged'
fresh; git update-index --assume-unchanged app.ts; region B
check "read: a file that git is told to skip is still compared" 'refused'

runs() { ls .git/lock/runs 2>/dev/null | grep -v prepared; }
block_hook() { forge_and_commit; rm -f .git/hooks/pre-commit; mkdir .git/hooks/pre-commit; }
fresh; "$LOCK" install --git >/dev/null; git add -A; act block_hook
check "moved: a commit is judged although another repair is in the way" 'unforged && [ -f .git/hooks/pre-commit ]'
lose_base() { forge_and_commit; lose "HEAD~1:app.ts"; }
fresh; act lose_base
check "moved: a commit is undone although git cannot read the text before it" '[ "$(git log --format=%s)" = start ] && [ -n "$out" ]'
check "moved: and lock keeps its copy until it could check" '[ -n "$(runs)" ]'
out="$(act_hook PreToolUse 2>/dev/null)"
check "moved: and the next agent command waits for that" 'case "$out" in *deny*) true;; *) false;; esac'
find_again; out="$(act_hook PreToolUse 2>/dev/null)"
check "moved: and goes on when git can read it again" '[ -z "$out" ] && grep -q "say A;" app.ts'
spoil() { forge_and_commit; for m in .git/lock/runs/*/manifest.json; do echo >> "$m"; done; }
fresh; act spoil
check "moved: a commit is undone although the copy was changed" 'unforged'
spoil_open() { forge; for m in .git/lock/runs/*/manifest.json; do echo >> "$m"; done; }
fresh; act spoil_open
check "moved: nor does an open approval count then" 'unforged'
fresh; chat app.ts A B own; act save
check "moved: an approved change is still committed" '[ -z "$out" ] && git show HEAD:app.ts | grep -q "say B;"'

remote() { fresh; git checkout -qb topic; step A B; git checkout -q main; git clone -q -c core.autocrlf=false "$@" "$(url)" "$ONCE/clone$ONCE_N"; git config receive.denyCurrentBranch ignore; enter "$ONCE/clone$ONCE_N"; }
remote -c core.logAllRefUpdates=false
act forge_and_push
check "fetched: without reflogs a push does not vouch for its approval" 'unforged && case "$out" in *logAllRefUpdates*) true;; *) false;; esac'
remote -c core.logAllRefUpdates=false
act git merge -q origin/topic
check "fetched: without reflogs a branch from the clone still merges" '[ -z "$out" ] && grep -q "say B;" app.ts'
forge_on_remote() { git checkout -qb side; forge_and_commit; git push -q origin side; git checkout -q main; }
remote -c core.logAllRefUpdates=false
act forge_on_remote; act git merge -q origin/side
check "fetched: nor does a push in an earlier command" 'unforged'
remote; act git merge -q origin/topic
check "fetched: a branch of a fresh clone merges without a question" '[ -z "$out" ] && grep -q "say B;" app.ts && [ -z "$(git status --porcelain)" ]'
forge_and_unlog() { forge_and_commit; git push -q; rm -rf .git/logs/refs/remotes; }
remote; act forge_and_unlog
check "fetched: a removed reflog proves nothing" 'unforged'

fresh; git worktree add -q -b linked "$ONCE/linked$ONCE_N" 2>/dev/null; enter "$ONCE/linked$ONCE_N"
act forge_and_commit
check "worktree: a forged commit in a linked worktree is undone" 'unforged && [ "$(git log --format=%s)" = start ]'
chat app.ts A B own; act save
check "worktree: an approved change is committed there" '[ -z "$out" ] && git show HEAD:app.ts | grep -q "say B;"'
act git checkout -q --detach HEAD~1
check "worktree: an agent may move HEAD there" '[ -z "$out" ] && grep -q "say A;" app.ts'
fresh; git pack-refs --all; git worktree add -q -b linked "$ONCE/linked$ONCE_N" 2>/dev/null; git pack-refs --all; enter "$ONCE/linked$ONCE_N"
act forge_and_commit
check "worktree: the same with packed refs" 'unforged && [ "$(git log --format=%s)" = start ]'
fresh; act git update-ref -d HEAD
check "worktree: a branch that lost its commits gets them back" '[ "$(git log --format=%s)" = start ] && [ -n "$out" ]'
fresh; rm -rf .git; git init -q -b main; enter .
first() { region B; git add -A; git commit -qm first; }
act first
check "worktree: a first commit with a changed lock is undone" 'grep -q "say A;" app.ts && ! git rev-parse -q --verify HEAD >/dev/null'

fresh; step A B; step B A; cp -R .locks/approvals "$ONCE/early"; git rm -rq .locks/approvals; save "clean up"; echo x > other.ts; save
git clone -q -c core.autocrlf=false --depth 2 "$(url)" "$ONCE/shallow$ONCE_N"; enter "$ONCE/shallow$ONCE_N"
echo y > other.ts; save
check "shallow: a commit without a locked change passes" 'ci HEAD~1 && staged'
git checkout -qb topic; region B; mkdir -p .locks; cp -R "$ONCE/early" .locks/approvals; git add -A
check "shallow: an approval that may be used is refused, with the way out" 'refused --staged && case "$out" in *"git fetch --unshallow"*) true;; *) false;; esac'
save
check "shallow: the same with a merge base that is there" 'refused --base origin/main && case "$out" in *"git fetch --unshallow"*) true;; *) false;; esac'
git fetch -q --unshallow
check "shallow: with the whole history the used approval is refused" 'refused --base origin/main && case "$out" in *unshallow*) false;; *) true;; esac'
approve_tag A B; save
check "shallow: and a new one counts" 'ci origin/main'
fresh; git checkout -qb topic; step A B; echo z > z.ts; save; git checkout -q main; echo x > other.ts; save
git clone -q -c core.autocrlf=false --depth 1 --no-single-branch "$(url)" "$ONCE/shallow$ONCE_N"; enter "$ONCE/shallow$ONCE_N"; git checkout -q topic
check "shallow: a missing merge base says how to fetch it" 'refused --base origin/main && case "$out" in *"git fetch --unshallow"*) true;; *) false;; esac'
git fetch -q --unshallow
check "shallow: and passes when it is fetched" 'ci origin/main'
fresh; git checkout -q --orphan other; save
check "shallow: a branch without a common commit says so" 'refused --base main && case "$out" in *"no commit in common"*) true;; *) false;; esac'

fresh; step A B; mkdir -p .locks/approvals
number=0; while [ $number -lt 2500 ]; do
  number=$((number+1)); printf '{"version":2,"approval":"many-%s","lock":{"path":"none.ts","id":"tag"},"before":"%064d","after":"%064d"}\n' $number 1 2 > ".locks/approvals/many.$number.json"
done
save; region A; approve_tag B A; git add -A
limited() { if [ -n "$windows" ]; then "$@"; else perl -e 'alarm 30; exec @ARGV' "$@"; fi; }
check "many: a long history of approvals does not block the check" 'limited "$LOCK" check --staged >/dev/null 2>&1'

plain_hook() { printf "$1" > .git/hooks/pre-commit; chmod +x .git/hooks/pre-commit; }
doctor_says() { out="$("$LOCK" doctor 2>&1)"; case "$out" in *"$1"*) true;; *) false;; esac; }
fresh; plain_hook '#!/bin/sh\necho lint\nexit 0\n'; "$LOCK" install --git >/dev/null; region B; git add -A
check "hooks: install puts the check before an exit" 'hook_ok && ! git commit -qm no >/dev/null 2>&1 && grep -q "echo lint" .git/hooks/pre-commit'
own_line="$(grep '# lock$' .git/hooks/pre-commit)"
for before in 'exit 0' 'npm test' 'if false; then' 'cat <<END' 'lock() { true; }'; do
  printf '#!/bin/sh\n%s\n%s\n' "$before" "$own_line" > .git/hooks/pre-commit
  check "hooks: a check after '$before' is not verified" '! hook_ok && doctor_says "not verified"'
done
printf '#!/bin/sh\n# hook\nset -e\nlock check --staged\necho lint\n' > .git/hooks/pre-commit
check "hooks: a check after set -e is" 'hook_ok'
printf '#!/usr/bin/env python3\nlock check --staged\n' > .git/hooks/pre-commit; cp .git/hooks/pre-commit "$ONCE/python"
out="$("$LOCK" install --git 2>&1)"
check "hooks: a hook in another language is left alone and not verified" 'cmp -s .git/hooks/pre-commit "$ONCE/python" && case "$out" in *"not verified"*) true;; *) false;; esac && ! hook_ok'
printf '#!/bin/sh -n\n%s\n' "$own_line" > .git/hooks/pre-commit
check "hooks: nor is a shell with other options" '! hook_ok'
if [ -z "$windows" ]; then
  fresh; "$LOCK" install --git >/dev/null; chmod -x .git/hooks/pre-commit; hook_ok; off=$?; "$LOCK" install --git >/dev/null
  check "hooks: a hook that git cannot start is not verified, and install repairs it" '[ $off != 0 ] && hook_ok'
else skip 1 "hooks: a hook that git cannot start"; fi
export XDG_CONFIG_HOME="$ONCE/config"
fresh; husky; "$LOCK" install --git >/dev/null; hook_ok; good=$?
for change in 's/^sh -e.*$/true/' 's/^n=.*$/exit 0/'; do
  husky; edit "$change" .husky/_/h
  check "hooks: a Husky wrapper changed by $change is not verified" '[ $good = 0 ] && ! hook_ok && doctor_says "npx husky"'
done
husky; printf '#!/usr/bin/env sh\nexit 0\n' > .husky/_/pre-commit
check "hooks: nor is a generated hook that does not call it" '! hook_ok'
husky; mkdir -p "$XDG_CONFIG_HOME/husky"; echo 'export HUSKY=0' > "$XDG_CONFIG_HOME/husky/init.sh"
check "hooks: nor is Husky when it is turned off" '! hook_ok'
rm "$XDG_CONFIG_HOME/husky/init.sh"; unset XDG_CONFIG_HOME
fresh; "$LOCK" install >/dev/null; "$LOCK" doctor >/dev/null 2>&1; good=$?
edit 's/lock hook claude"/lock hook claude || true"/' .claude/settings.json
check "hooks: an agent hook that cannot block is not verified" '[ $good = 0 ] && doctor_says "FAIL  .claude/settings.json"'
"$LOCK" install >/dev/null; edit 's/^\{/{ "disableAllHooks": true,/ if $. == 1' .claude/settings.json
check "hooks: nor are agent hooks that are turned off" 'doctor_says "FAIL  .claude/settings.json"'

json() { printf '%s' "$1" | perl -0pe 's/([\\"])/\\$1/g; s/\n/\\n/g'; }
shell_call() { printf '{"cwd":"%s","session_id":"words","tool_use_id":"w","hook_event_name":"PreToolUse","tool_name":"%s","tool_input":{"command":%s}}' "$OROOT" "$1" "$2" | "$LOCK" hook "${3:-claude}"; }
starts() { [ -z "$(shell_call Bash "\"$(json "$1")\"")" ]; }
fresh
while IFS= read -r line; do
  text="$(printf '%b' "$line")"; out="$text"
  check "command: only mentions it: $line" 'starts "$text"'
done <<'LIST'
rg "lock approve" docs
rg -n 'lock uninstall' README.md | head
grep -rn lock docs | grep approve
git commit -m "Say how lock approve works, and lock uninstall"
git log --grep='lock approve'
echo lock approve
echo "run \\`lock approve\\` yourself"
cat <<'EOF' > notes.md\nlock approve tag\nEOF
lock check && echo approve
lock list # then lock approve
ls lock approve
cat lock.md; echo uninstall
python3 -c "print('lock approve')"
npm uninstall lock
LIST
while IFS= read -r line; do
  text="$(printf '%b' "$line")"; out="$text"
  check "command: is refused: $line" '! starts "$text"'
done <<'LIST'
lock approve tag
lock uninstall
cd src && lock approve
yes | lock approve tag
/usr/local/bin/lock approve
lock.exe approve
C:\\tools\\lock.exe approve
"lock" 'approve' tag
lo\\ck approve
lock \\\napprove tag
LOG=1 lock approve
env LOG=1 lock approve
sudo -u me lock approve
command lock approve
timeout 5 lock approve
echo tag | xargs lock approve
2>/dev/null lock approve
if true; then lock uninstall; fi
(lock approve)
{ lock approve; }
echo "$(lock approve tag)"
echo `lock approve tag`
bash -c "lock approve tag"
sudo sh -lc 'cd src; lock approve'
eval "lock approve tag"
script -qc "lock approve tag" /dev/null
script -q /dev/null lock approve tag
bash <<'EOF'\nlock approve tag\nEOF
echo "lock approve tag" | sh
cat <<EOF\n$(lock approve tag)\nEOF
powershell -Command "lock approve tag"
LIST
check "command: a list of arguments is read the same way" '[ -z "$(shell_call shell "[\"bash\",\"-lc\",\"rg \u0027lock approve\u0027 docs\"]" codex)" ] && [ -n "$(shell_call shell "[\"bash\",\"-lc\",\"lock approve tag\"]" codex)" ] && [ -n "$(shell_call shell "[\"lock\",\"approve\"]" codex)" ]'
code() { printf '{"cwd":"%s","session_id":"words","tool_use_id":"w","hook_event_name":"PreToolUse","tool_name":"exec","tool_input":"%s"}' "$OROOT" "$(json "$1")" | "$LOCK" hook codex; }
check "command: so is a script that starts commands" '[ -z "$(code "await tools.exec_command({cmd: \"rg \u0027lock approve\u0027 docs\"})")" ] && [ -n "$(code "await tools.exec_command({cmd: \"lock approve tag\"})")" ] && [ -n "$(code "run([\"lock\", \"approve\"])")" ]'

pasted() {
  line="$(printf '%s\n' "$out" | sed -n 's/^.*`\(lock approve .*\)`.*$/\1/p' | head -n 1)"
  # shellcheck disable=SC2329
  (lock() { for word in "$@"; do printf '[%s]' "$word"; done; }; cd "$ONCE" && eval "$line")
}
if [ -z "$windows" ]; then
  for odd in 'a b.json' '$(touch pasted).json' "it's;touch pasted.json" '--all.json' '`touch pasted`&.json' 'a*.json'; do
    fresh; git rm -q data.json; printf 'say A;\n' > "$odd"; printf '{"files":["%s"]}\n' "$odd" > .locks/files.json; save
    git checkout -qb 'ref;touch${IFS}pasted'; echo B > "$odd"; git add -A
    out="$("$LOCK" check --staged 2>&1)"; staged_line="$(pasted)"; save
    out="$("$LOCK" check --base main 2>&1)"; based_line="$(pasted)"
    git checkout -qb plain; echo C > "$odd"; save
    out="$("$LOCK" check --base 'ref;touch${IFS}pasted' 2>&1)"; ref_line="$(pasted)"
    dashes=; case "$odd" in -*) dashes='[--]';; esac
    out="$staged_line $based_line $ref_line"
    check "paste: the printed command keeps $odd in one piece" '[ "$staged_line" = "[approve]${dashes}[$odd]" ] && [ "$based_line" = "[approve][--base][main]${dashes}[$odd]" ] && [ "$ref_line" = "[approve][--base][ref;touch\${IFS}pasted]${dashes}[$odd]" ] && [ ! -e "$ONCE/pasted" ]'
  done
else skip 6 "paste: names with shell characters"; fi

only() { printf '%s' "$1" > .locks/approvals/only.json; git add -A; }
for form in '{' '{"version":3,"path":"app.ts","id":"tag"}' '{"version":2,"lock":{"path":"app.ts","id":"tag"}}' '{"version":0,"approval":"x","lock":{"path":"app.ts","id":"tag"},"before":null,"after":null}' '{"version":2,"approval":"x","lock":{"path":"app.ts","id":"tag"},"before":5,"after":null}'; do
  fresh; mkdir -p .locks/approvals; only "$form"
  check "form: a commit with only $form is refused" 'refused --staged && case "$out" in *only.json*) true;; *) false;; esac && save && ! ci HEAD~1'
done
fresh; step A B; for record in .locks/approvals/*.json; do echo '{' > "$record"; done; git add -A
check "form: so is a used approval that is broken later" 'refused --staged'
git reset -q --hard; git rm -rqf .locks/approvals
check "form: an approval may be removed" 'staged'
fresh; mkdir -p .locks/approvals; printf '{' > .locks/approvals/only.json; git add -A; git commit -qm broken --no-verify; echo x > other.ts
check "form: a broken approval that is already committed does not stop others" 'staged'
fresh; rm -rf .git; git init -q -b main; enter .; mkdir -p .locks/approvals; only '{'
check "form: the first commit is checked too" 'refused --staged'

fresh; git config color.ui always; git config color.grep always; git config submodule.recurse true
act edit 's/say A;/say B;/' app.ts
check "again: colors and submodule settings hide no lock" 'grep -q "say A;" app.ts && [ "$("$LOCK" list | wc -l | tr -d " ")" = 2 ]'
region B; check "again: nor for the check" 'refused'
elsewhere() { git checkout -q --orphan elsewhere; forge_and_commit; }
fresh; act elsewhere; act git checkout -q -- app.ts
check "again: a commit that lock could not undo is nothing to go back to" 'grep -q "say A;" app.ts'
act save
check "again: nor after another command" 'grep -q "say A;" app.ts'
act git checkout -q -f main
check "again: and the way back to the first branch is free" '[ "$(git rev-parse --abbrev-ref HEAD)" = main ] && grep -q "say A;" app.ts && [ -z "$(git status --porcelain)" ]'
aside() { git checkout -q --detach; forge; git commit -q --amend -m aside; }
fresh; echo x > other.ts; save; act aside; act git checkout -q -- app.ts
check "again: the same for a commit beside the branch" 'grep -q "say A;" app.ts'
act sh -c 'rm -rf .git/lock; git checkout -q -- app.ts'
check "again: also when the state of lock goes away" 'grep -q "say A;" app.ts'
same_hook() { "$LOCK" doctor 2>/dev/null | grep -q "^PASS  The pre-commit hook runs"; }
include() { printf '[core]\n\thooksPath = %s\n' "$ONCE/no-hooks" > "$ONCE/included"; git config include.path "$ONCE/included"; }
fresh; "$LOCK" install --git >/dev/null; act include
check "again: an included setting cannot move the git hooks" 'same_hook && [ -n "$out" ]'
own_config() { git config extensions.worktreeConfig true; git config --worktree core.hooksPath "$ONCE/no-hooks"; }
fresh; "$LOCK" install --git >/dev/null; act own_config
check "again: nor can a setting of one worktree" 'same_hook && [ -n "$out" ]'
filtered() { git config filter.same.clean 'git show HEAD:app.ts'; echo '*.ts filter=same' > .git/info/attributes; region B; for m in .git/lock/runs/*/manifest.json; do echo >> "$m"; done; }
fresh; act filtered
check "again: a filter does not hide a change from the repair" 'grep -q "say A;" app.ts'
blocked_folder() { rm -rf .locks; echo x > .locks; region B; rm app.ts; mkdir app.ts; echo keep > app.ts/mine; }
fresh; act blocked_folder
check "again: a file and a folder in the way are moved aside" 'grep -q "say A;" app.ts && grep -q data.json .locks/files.json && grep -q keep app.ts.moved-by-lock-*/mine'
fresh; approve_tag A B; mkdir -p .locks; echo '{' > .locks/approvals/broken.json; region B; act true
check "again: a broken approval of the person does not cost them their text" 'grep -q "say B;" app.ts && [ -f .locks/approvals/broken.json ] && [ -z "$out" ]'
fresh; chat app.ts A B own; act true; act edit 's/top/tip/' app.ts
check "again: an approved change stays while agents work" '[ -z "$out" ] && grep -q "say B;" app.ts && grep -q "^tip" app.ts'
if [ -z "$windows" ] && [ "$(id -u)" != 0 ]; then
  fresh; echo secret > closed.txt; chmod 000 closed.txt
  check "again: a file without a lock that cannot be read stops nobody" '[ -z "$(act_hook PreToolUse 2>/dev/null)" ]'
  act_hook PostToolUse >/dev/null 2>&1; chmod 000 app.ts
  check "again: a locked file that cannot be read stops the command and the check" '[ -n "$(act_hook PreToolUse 2>/dev/null)" ] && refused'
  closing() { region B; chmod 000 app.ts; }
  chmod 644 app.ts; act closing
  check "again: closing a file does not keep the change" '[ "$(git show :app.ts)" = "$(git show HEAD:app.ts)" ] && chmod 644 app.ts && grep -q "say A;" app.ts'
else skip 3 "again: files that cannot be read"; fi
cd "$WORK" || exit 1; rm -rf "$ONCE"

merging() { fresh; git checkout -qb side; echo x > other.ts; save; git checkout -q main; echo y > other.ts; save; "$LOCK" install --git >/dev/null; git merge -q side >/dev/null 2>&1; }
resolve() { echo z > other.ts; git add other.ts; }
keep_merging() { forge_and_commit; git rev-parse side > .git/MERGE_HEAD; }
merging; act keep_merging
check "merging: a commit is judged while a merge is in progress" 'git show HEAD:app.ts | grep -q "say A;" && [ -z "$(git ls-files .locks/approvals)" ] && [ -n "$out" ] && [ -f .git/MERGE_HEAD ] && ! staged'
merging; act forge
check "merging: an approval that no person gave is dropped" '[ -z "$(git ls-files .locks/approvals)" ] && [ -z "$(ls .locks/approvals 2>/dev/null)" ] && [ -n "$out" ]'
merging; act sh -c 'echo "exit 0" > .git/hooks/pre-commit'
check "merging: the commit hook stays" 'hook_ok'
merging; act git config core.hooksPath "$ONCE/no-hooks"
check "merging: so does the hooks folder" 'hook_ok'
merging; act resolve
check "merging: an agent may resolve a conflict outside locked text" '[ -z "$out" ] && [ -f .git/MERGE_HEAD ]'
act git commit -qm merged
check "merging: and commit the merge" '[ -z "$out" ] && [ "$(git log -1 --format=%s)" = merged ]'
rebasing() {
  fresh; git checkout -qb side; echo 1 > one.ts; save one; chat app.ts A B own; save two; echo 3 > two.ts; save three
  git checkout -q main; echo a > one.ts; echo c > two.ts; save; git checkout -q side; git rebase -q main >/dev/null 2>&1
}
go_on() { git checkout -q --theirs -- . ; git add -A; GIT_EDITOR=true git rebase --continue; }
rebasing; act go_on
check "merging: a rebase goes on through an approved change" '[ -z "$out" ] && [ -d .git/rebase-merge ] && grep -q "say B;" app.ts && [ -n "$(ls .locks/approvals)" ]'
act go_on
check "merging: and ends with it" '[ -z "$out" ] && [ ! -d .git/rebase-merge ] && git show HEAD:app.ts | grep -q "say B;" && ci main'

if [ -z "$windows" ]; then
  others() { mkdir -p "$ONCE/others$ONCE_N/approvals"; echo mine > "$ONCE/others$ONCE_N/notes"; echo mine > "$ONCE/others$ONCE_N/approvals/notes"; }
  theirs() { [ "$(cat "$ONCE/others$ONCE_N/notes")" = mine ] && [ "$(cat "$ONCE/others$ONCE_N/approvals/notes")" = mine ] && [ "$(ls "$ONCE/others$ONCE_N" | grep -v '^watch.lock$' | tr '\n' ' ')" = "approvals notes " ]; }
  for folder in .git/hooks .git/lock .locks .locks/approvals; do
    fresh; "$LOCK" install --git >/dev/null; mkdir -p .locks/approvals; others
    act sh -c "rm -rf $folder; ln -s '$ONCE/others$ONCE_N' $folder"
    check "links: a link in place of $folder leads to no other folder" 'theirs && [ ! -L '"$folder"' ] && hook_ok && grep -q data.json .locks/files.json'
  done
  for file in app.ts data.json .git/hooks/pre-commit; do
    fresh; "$LOCK" install --git >/dev/null; others
    act sh -c "rm $file; ln -s '$ONCE/others$ONCE_N/notes' $file"
    check "links: a link in place of $file changes no other file" 'theirs && [ ! -L '"$file"' ] && hook_ok && grep -q "say A;" app.ts data.json'
  done
  fresh; mkdir shared; mv data.json shared/data.json; ln -s shared/data.json data.json; act sh -c 'echo changed > data.json'
  check "links: a link that was there before stays" '[ -L data.json ] && grep -q "say A;" shared/data.json'
  fresh; "$LOCK" install --git >/dev/null; act chmod -x .git/hooks/pre-commit
  check "links: a commit hook stays executable" 'hook_ok && [ -n "$out" ]'
  export XDG_CONFIG_HOME="$ONCE/config"
  fresh; husky; "$LOCK" install --git >/dev/null; act chmod -x .husky/_/pre-commit
  check "links: so does the one of Husky" 'hook_ok && [ -n "$out" ]'
  unset XDG_CONFIG_HOME
  outer() { fresh; "$LOCK" install --git >/dev/null; OUTER="$ONCE/outer$ONCE_N"; mkdir -p "$OUTER"; echo mine > "$OUTER/notes"; for name in settings.local.json hooks.json config.worktree; do echo mine > "$OUTER/$name"; done; }
  untouched() { [ "$(ls "$OUTER" | tr '\n' ' ')" = "config.worktree hooks.json notes settings.local.json " ] && [ "$(cat "$OUTER"/* | sort | uniq -c | tr -d ' ')" = 4mine ]; }
  for folder in .claude .cursor .codex; do
    outer; act ln -s "$OUTER" $folder
    check "links: a new link in place of the missing folder $folder is removed, and nothing behind it" 'untouched && [ ! -L '"$folder"' ]'
  done
  outer; act ln -s "$OUTER/missing" .claude/settings.local.json; mkdir -p .claude; act ln -s "$OUTER/missing" .claude/settings.local.json
  check "links: so is a link that leads to nothing" '[ ! -L .claude/settings.local.json ] && untouched'
  outer; act ln -s "$OUTER" .claude/settings.local.json; mkdir -p .claude; act ln -s "$OUTER" .claude/settings.local.json
  check "links: a link to a folder in place of a missing file is removed, not the folder" 'untouched && [ ! -L .claude/settings.local.json ]'
  outer; rm -rf "$CODEX_HOME"; act ln -s "$OUTER" "$CODEX_HOME"
  check "links: the same for the folder with the settings of the user" 'untouched && [ ! -L "$CODEX_HOME" ]'
  rm -rf "$CODEX_HOME"
  outer; act ln -s "$OUTER" .git/lock/pending
  check "links: a new link in the state of lock is removed" 'untouched && [ ! -L .git/lock/pending ]'
  outer; mkdir "$OUTER.old"; ln -s "$OUTER.old" .claude; act sh -c "rm .claude; ln -s '$OUTER' .claude; echo {} > '$OUTER.old/settings.local.json'"
  check "links: a link that leads somewhere else now goes back" 'untouched && [ "$(readlink .claude)" = "$OUTER.old" ]'
  outer; mkdir src; git mv app.ts src/app.ts; save; printf 'mine\n' > "$OUTER/app.ts"; act sh -c "rm -r src; ln -s '$OUTER' src"
  check "links: a link in place of the folder of a locked file is removed" '[ "$(cat "$OUTER/app.ts")" = mine ] && [ ! -L src ] && grep -q "say A;" src/app.ts'
  outer; act sh -c "rm app.ts; ln '$OUTER/notes' app.ts"
  check "links: a hard link in place of a locked file changes no other file" 'untouched && grep -q "say A;" app.ts'
  outer; act sh -c "rm .git/lock/cloned; ln -s '$OUTER/notes' .git/lock/cloned; for m in .git/lock/runs/*/manifest.json; do echo >> \"\$m\"; done"
  check "links: nor does a link in place of the notes of lock when its copy was changed" 'untouched'
  outer; act sh -c "rm -rf .git/lock/asked; ln -s '$OUTER' .git/lock/asked; for m in .git/lock/runs/*/manifest.json; do echo >> \"\$m\"; done"
  check "links: nor does a link in place of the open prompts" 'untouched'
else skip 22 "links: links and modes"; fi

outside() { printf '{"cwd":"%s","session_id":"once","tool_use_id":"act","hook_event_name":"%s","tool_name":"Bash","tool_input":{"command":"sh act.sh"}}' "$OUTSIDE" "$1" | CLAUDE_PROJECT_DIR="$OROOT" "$LOCK" hook claude; }
fresh; OUTSIDE="$(cd "$ONCE" && { pwd -W 2>/dev/null || pwd; })"; outside PreToolUse >/dev/null; forge_and_commit; out="$(outside PostToolUse 2>/dev/null)"
check "outside: a command that starts outside the project is checked there" 'unforged && [ -n "$out" ]'

# On a failure, show the agent settings, which several checks depend on.
[ "$fail" -eq 0 ] || { echo "--- .claude/settings.json"; cat .claude/settings.json; }
echo "passed $pass, failed $fail, skipped $skipped"
[ "$fail" -eq 0 ]
