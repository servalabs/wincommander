# tools/strings-grep-free.ps1
#
# =======================================================================
# CI INVARIANT -- Free binary must not contain Pro-only operations
# =======================================================================
#
# WinCommander Free does not ship operations that destroy data or reduce
# system security; those are in the separately licensed Pro component
# (wincommander-pro.exe). This script scans the Free release binary for the
# Windows commands listed in tools/pro-only-operations.txt. A hit means Pro
# code was built into Free. CI runs it with -HardGate (blocking) in the
# strings-grep-free job.
#
# Each entry matches as a whole word, ignoring case: "Clear-EventLog" does not
# match the command ID "Clear-EventLogs", which Free may forward to Pro.
#
# Usage:
#   pwsh -ExecutionPolicy Bypass -File tools/strings-grep-free.ps1
#   pwsh ... -Binary "src-tauri\target\release\wincommander-free.exe"
#   pwsh ... -HardGate   # exit 1 on any hit (CI mode)
#
# Exit codes:
#   0 = clean (no listed command found)
#   1 = at least one listed command found AND -HardGate is set
#   2 = binary not found (warning, not a hard failure)
#   3 = list file not found

param(
  # commander-free's Cargo.toml declares `[[bin]] name = "wincommander-free"`
  # so cargo's output matches the shipped binary name.
  [string]$Binary   = "src-tauri/target/release/wincommander-free.exe",

  # Path to the Pro-only operation list (one entry per line; # = comment).
  [string]$ListFile = "tools/pro-only-operations.txt",

  # When set, a hit causes exit 1 (CI hard gate). Default: report-only (exit 0).
  [switch]$HardGate
)

# -- Resolve paths --------------------------------------------------------
$ScriptDir  = Split-Path -Parent $MyInvocation.MyCommand.Path
$RepoRoot   = Split-Path -Parent $ScriptDir

$BinaryPath = if ([System.IO.Path]::IsPathRooted($Binary)) {
  $Binary
} else {
  Join-Path -Path $RepoRoot -ChildPath $Binary
}

$ListPath = if ([System.IO.Path]::IsPathRooted($ListFile)) {
  $ListFile
} else {
  Join-Path -Path $RepoRoot -ChildPath $ListFile
}

# -- Check prerequisites --------------------------------------------------
if (-not (Test-Path -Path $ListPath)) {
  Write-Warning "[strings-grep-free] list not found: $ListPath"
  exit 3
}

if (-not (Test-Path -Path $BinaryPath)) {
  Write-Warning "[strings-grep-free] binary not found: $BinaryPath"
  Write-Warning "  Build first: cd src-tauri && cargo build --release -p commander-free"
  Write-Warning "  Or pass an explicit path: -Binary <path-to-exe>"
  exit 2
}

# -- Load entries (skip blank lines and # comments) -----------------------
$Entries = Get-Content -Path $ListPath |
  Where-Object { $_ -and ($_ -notmatch '^\s*#') } |
  ForEach-Object { $_.Trim() } |
  Where-Object { $_ -ne '' }

if ($Entries.Count -eq 0) {
  Write-Warning "[strings-grep-free] list is empty: $ListPath"
  exit 0
}

# -- Read binary as latin-1 so ASCII strings survive null bytes -----------
$bytes = [System.IO.File]::ReadAllBytes($BinaryPath)
$text  = [System.Text.Encoding]::GetEncoding("latin1").GetString($bytes)

$found = @()
foreach ($entry in $Entries) {
  # Whole-word, case-insensitive match (Windows commands ignore case). Spaces
  # in an entry match any run of whitespace, and the program name may carry
  # ".exe" ("vssadmin.exe delete shadows"). No identifier character may sit
  # directly before or after the match.
  $words = @($entry -split '\s+' | Where-Object { $_ -ne '' } | ForEach-Object { [regex]::Escape($_) })
  $words[0] = $words[0] + '(?:\.exe)?'
  $pattern = '(?<![A-Za-z0-9_-])' + ($words -join '\s+') + '(?![A-Za-z0-9_])'
  $options = [System.Text.RegularExpressions.RegexOptions]::CultureInvariant -bor [System.Text.RegularExpressions.RegexOptions]::IgnoreCase
  $match = [regex]::Match($text, $pattern, $options)
  if ($match.Success) {
    $found += [PSCustomObject]@{ Entry = $entry; Offset = $match.Index }
  }
}

if ($found.Count -eq 0) {
  Write-Host "[strings-grep-free] OK -- none of $($Entries.Count) Pro-only operations found in $BinaryPath" -ForegroundColor Green
  exit 0
}

$mode = if ($HardGate) { "FAIL (hard gate)" } else { "WARN (report only)" }
Write-Host "[strings-grep-free] $mode -- $($found.Count) Pro-only operation(s) found in $BinaryPath" -ForegroundColor $(if ($HardGate) { "Red" } else { "Yellow" })
foreach ($hit in $found) {
  Write-Host ("  - {0,-40} @ offset 0x{1:X8}" -f $hit.Entry, $hit.Offset) -ForegroundColor $(if ($HardGate) { "Red" } else { "Yellow" })
}
Write-Host ""
Write-Host "These operations belong in WinCommander Pro only. If you added a new"
Write-Host "paid command, register it in get_command_tier and keep its"
Write-Host "implementation in the Pro component, not in commander-free/."

if ($HardGate) { exit 1 } else { exit 0 }
