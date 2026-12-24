import { expect, test } from "bun:test";
import { spawnSync } from "node:child_process";

// The elevated installer cleans legacy per-user payloads inside other
// accounts' profiles. A profile owner controls every path there, so a junction
// must never redirect a delete or shortcut rewrite outside that profile.
test.skipIf(process.platform !== "win32")("legacy launch cleanup refuses junctions and never deletes through them", () => {
  const script = String.raw`
$ErrorActionPreference = 'Stop'
$tokens = $null; $parseErrors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile((Join-Path (Get-Location) 'src-tauri/commander-free/nsis/migrate-legacy-user-launches.ps1'), [ref]$tokens, [ref]$parseErrors)
if ($parseErrors.Count) { throw 'Invalid legacy migration script' }
foreach ($name in @('Test-NoReparsePoint', 'Get-ShortcutFiles', 'Remove-PayloadDirectory', 'Test-ReparseRefusal')) {
  $definition = $ast.Find({ param($node) $node -is [Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq $name }.GetNewClosure(), $true)
  if ($null -eq $definition) { throw "Missing function $name" }
  Invoke-Expression $definition.Extent.Text
}
$script:summary = [ordered]@{ reparsePointsRefused = 0 }
$root = Join-Path ([IO.Path]::GetTempPath()) ('wc-reparse-' + [guid]::NewGuid().ToString('N'))
try {
  $victim = Join-Path $root 'victim'
  $profile = Join-Path $root 'profile'
  New-Item -ItemType Directory -Force -Path (Join-Path $victim 'resources'), (Join-Path $profile 'AppData\Local\Programs\WinCommander\resources\nested'), (Join-Path $profile 'Desktop') | Out-Null
  'victim' | Set-Content (Join-Path $victim 'wincommander-free.exe')
  'victim' | Set-Content (Join-Path $victim 'resources\data.txt')
  'victim' | Set-Content (Join-Path $victim 'Shortcut.lnk')
  New-Item -ItemType Junction -Path (Join-Path $profile 'AppData\Local\WinCommander') -Target $victim | Out-Null
  New-Item -ItemType Junction -Path (Join-Path $profile 'AppData\Local\Programs\WinCommander\resources\redirect') -Target $victim | Out-Null
  New-Item -ItemType Junction -Path (Join-Path $profile 'Desktop\redirect') -Target $victim | Out-Null

  $refused = $false
  try { [void](Test-NoReparsePoint $profile (Join-Path $profile 'AppData\Local\WinCommander\wincommander-free.exe')) } catch { $refused = Test-ReparseRefusal $_ }
  if (-not $refused) { throw 'A junction in the path was not refused.' }

  $refused = $false
  try { [void](Remove-PayloadDirectory $profile (Join-Path $profile 'AppData\Local\Programs\WinCommander\resources')) } catch { $refused = Test-ReparseRefusal $_ }
  if (-not $refused) { throw 'A junction inside a payload folder was not refused.' }

  if (@(Get-ShortcutFiles $profile (Join-Path $profile 'Desktop')).Count -ne 0) { throw 'A shortcut behind a junction was returned.' }

  $outside = $false
  try { [void](Test-NoReparsePoint $profile $victim) } catch { $outside = $_.Exception.Message -like 'Path is outside*' }
  if (-not $outside) { throw 'A path outside the profile was accepted.' }

  foreach ($file in @('wincommander-free.exe', 'resources\data.txt', 'Shortcut.lnk')) {
    if (-not (Test-Path -LiteralPath (Join-Path $victim $file))) { throw "Junction target lost $file" }
  }
  if ($script:summary.reparsePointsRefused -lt 3) { throw 'Refusals were not counted.' }

  $clean = Join-Path $profile 'AppData\Local\Programs\WinCommander\scripts'
  New-Item -ItemType Directory -Force -Path (Join-Path $clean 'a\b') | Out-Null
  'x' | Set-Content (Join-Path $clean 'a\b\one.ps1'); 'x' | Set-Content (Join-Path $clean 'two.ps1')
  if ((Remove-PayloadDirectory $profile $clean) -ne 2 -or (Test-Path -LiteralPath $clean)) { throw 'An ordinary payload folder was not removed.' }
  if (Test-NoReparsePoint $profile (Join-Path $profile 'missing\file.exe')) { throw 'A missing path was reported as present.' }
} finally {
  # Remove the junctions themselves first so cleanup never reaches the target.
  Get-ChildItem -LiteralPath $root -Recurse -Force -Attributes ReparsePoint -ErrorAction SilentlyContinue | ForEach-Object { [IO.Directory]::Delete($_.FullName) }
  Remove-Item -LiteralPath $root -Recurse -Force -ErrorAction SilentlyContinue
}
Write-Output 'PASS'
`;
  const result = spawnSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", script], { encoding: "utf8", windowsHide: true });
  expect(result.stderr.trim()).toBe("");
  expect(result.stdout.trim()).toBe("PASS");
  expect(result.status).toBe(0);
}, 60_000);
