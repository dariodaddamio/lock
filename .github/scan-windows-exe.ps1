# Scans a finished lock.exe with Microsoft Defender on a GitHub Windows runner, and fails
# when Defender reports a threat or cannot scan.
#
# The runner image has Defender installed and running, but with real-time and cloud
# protection off, old signatures, and C:\ and D:\ excluded. So this script updates the
# signatures, turns cloud protection on, and scans with -DisableRemediation, which also
# scans excluded paths and leaves the file where it is.
#
# A clean result is no promise for every computer: Defender can judge a file differently
# elsewhere or later.
param([Parameter(Mandatory)][string]$Path)
$ErrorActionPreference = 'Stop'

# MpCmdRun reports an error for a relative path.
$exe = (Resolve-Path $Path).Path
$details = (Get-Item $exe).VersionInfo
if (-not $details.ProductVersion) { throw "$exe has no version information. See build.rs." }
Write-Host "$($details.ProductName) $($details.ProductVersion), SHA-256 $((Get-FileHash $exe).Hash)"

$defender = "$env:ProgramFiles\Windows Defender\MpCmdRun.exe"
& $defender -SignatureUpdate
if ($LASTEXITCODE -ne 0) { throw "Defender could not update its signatures (exit code $LASTEXITCODE)." }

# Cloud protection needs some seconds before it connects.
Set-MpPreference -MAPSReporting Advanced
$cloud = $false
for ($try = 0; $try -lt 6 -and -not $cloud; $try++) {
    Start-Sleep 10
    & $defender -ValidateMapsConnection | Out-Null
    $cloud = $LASTEXITCODE -eq 0
}
if (-not $cloud) { Write-Host '::warning::Defender has no cloud connection, so this scan uses only its signatures.' }

$status = Get-MpComputerStatus
Write-Host "Engine $($status.AMEngineVersion), signatures $($status.AntivirusSignatureVersion)"
& $defender -Scan -ScanType 3 -File $exe -DisableRemediation
# Exit code 2 can mean a threat or a scan that failed. Neither may be released.
if ($LASTEXITCODE -ne 0) { throw "Defender reported a threat in $exe or could not scan it (exit code $LASTEXITCODE)." }
