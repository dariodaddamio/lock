# Everything about the fast check that only Windows can answer, in one command:
#
#   powershell -ExecutionPolicy Bypass -File tests\attack\windows.ps1
#
# Run it in a clone of this repository, in an ordinary terminal. It needs git, Rust and
# Python, and no rights of an administrator. It builds 0.4.1 from the history of this branch
# next to the new build, or takes the one that `-Old <lock.exe>` names, and it works only in the temporary folder and in `target`. Each part
# has a time limit; all of it stays under ten minutes. The last line says PASSED or FAILED, and
# `target\windows-report.txt` holds the output.
param([string]$Old)
$ErrorActionPreference = "Continue"
Set-Location (Join-Path $PSScriptRoot "..\..")
$report = Join-Path (Get-Location) "target\windows-report.txt"
New-Item -ItemType Directory -Force target | Out-Null
"Windows check, $(Get-Date -Format s), $(git --version), $(git rev-parse --short HEAD)" | Set-Content $report
Get-ChildItem Env: | Where-Object { $_.Name -like "GIT_*" } | ForEach-Object { Remove-Item "Env:$($_.Name)" }
$env:PYTHONDONTWRITEBYTECODE = "1"
$env:PYTHONUTF8 = "1"
$failed = @()

function Part($name, $what) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    Write-Host "== $name"
    "== $name" | Add-Content $report
    $global:LASTEXITCODE = 0
    & $what 2>&1 | ForEach-Object { "$_" } | Tee-Object -Variable lines | Add-Content $report
    $code = $LASTEXITCODE
    $lines | Select-String "different|DIFFERENT|panicked|FAILED|NOT TESTED|test result|attacks,|wrong" |
        ForEach-Object { Write-Host "   $_" }
    Write-Host ("   {0}, {1:n0} s" -f $(if ($code) { "FAILED" } else { "ok" }), $clock.Elapsed.TotalSeconds)
    if ($code) { $script:failed += $name }
}

$source = Join-Path (Get-Location) "target\lock-0.4.1"
$oldExe = if ($Old) { (Resolve-Path $Old).Path } else { "$source\target\release\lock.exe" }
$newExe = Join-Path (Get-Location) "target\release\lock.exe"

Part "build both" {
    cargo build --release --locked
    if (-not (Test-Path $oldExe)) {
        # The commit of the release 0.4.1.
        git worktree prune
        git worktree add --detach $source 91e1c4d
        cargo build --release --locked --manifest-path "$source\Cargo.toml" --target-dir "$source\target"
    }
}
if (-not ((Test-Path $oldExe) -and (Test-Path $newExe))) { Write-Host "FAILED: no build"; exit 1 }

$env:LOCK_TEST_ROUNDS = "8"
Part "tests in the code, also those for Windows only" { cargo test --locked direct -- --nocapture --test-threads 6 }
Remove-Item Env:LOCK_TEST_ROUNDS
Push-Location tests\attack
$env:FUZZ_SECONDS = "60"
Part "ignore patterns" { python fuzz.py $oldExe $newExe 1 2000 6 ignore }
Part "random repositories" { python fuzz.py $oldExe $newExe 1 2000 6 }
Part "changed bytes" { python fuzz.py $oldExe $newExe 1 2000 6 bytes }
Part "attacks" { python attacks.py $oldExe $newExe }
Part "changes during the check" { python race.py $newExe 60 }
Pop-Location
if (Test-Path $source) { git worktree remove --force $source }

if ($failed) {
    Write-Host "FAILED: $($failed -join ', '). See $report"
    exit 1
}
Write-Host "PASSED. See $report"
