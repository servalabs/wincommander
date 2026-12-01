import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { spawnSync } from "node:child_process";

const hooks = readFileSync("src-tauri/commander-free/nsis/hooks.nsh", "utf8");
const template = readFileSync("src-tauri/commander-free/nsis/installer.nsi", "utf8");
const config = JSON.parse(readFileSync("src-tauri/commander-free/tauri.conf.json", "utf8"));

// Runs the migration script against an in-memory Task Scheduler. Nothing here
// reaches the real Scheduler: every cmdlet and the COM service are replaced.
function runMigration(uninstall: boolean) {
  const script = String.raw`
$ErrorActionPreference = 'Stop'
$tokens = $null; $parseErrors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile((Join-Path (Get-Location) 'src-tauri/commander-free/nsis/migrate-system-maintenance-tasks.ps1'), [ref]$tokens, [ref]$parseErrors)
if ($parseErrors.Count) { throw 'Invalid migration script' }
$Uninstall = $${uninstall}
foreach ($statement in $ast.EndBlock.Statements) {
  if ($statement -is [Management.Automation.Language.FunctionDefinitionAst] -or $statement -is [Management.Automation.Language.AssignmentStatementAst]) { . ([scriptblock]::Create($statement.Extent.Text)) }
}
$script:tasks = [ordered]@{}
$script:folders = @{ '\System Maintenance' = 'D:(A;CIID;FW;;;AU)' }
function Add-Task($Path, $Name, $Execute, $Arguments, $State = 'Ready') {
  $script:tasks["$Path$Name"] = [pscustomobject]@{ TaskPath = $Path; TaskName = $Name; State = $State; Actions = @([pscustomobject]@{ Execute = $Execute; Arguments = $Arguments }); Xml = "<Task xmlns='http://schemas.microsoft.com/windows/2004/02/mit/task'><RegistrationInfo><Description>System Maintenance</Description></RegistrationInfo><Actions><Exec><Command>$Execute</Command><Arguments>$Arguments</Arguments></Exec></Actions></Task>" }
}
function Get-ScheduledTask { param($TaskPath, $TaskName, $ErrorAction)
  if ($TaskName) { return $script:tasks["$TaskPath$TaskName"] }
  @($script:tasks.Values | Where-Object { $_.TaskPath -eq $TaskPath })
}
function Export-ScheduledTask { param($TaskPath, $TaskName, $ErrorAction) $script:tasks["$TaskPath$TaskName"].Xml }
function Register-ScheduledTask { param($TaskPath, $TaskName, $Xml, $ErrorAction)
  if (-not $script:folders.ContainsKey($TaskPath.TrimEnd('\'))) { throw "Folder missing for $TaskPath" }
  [xml]$document = $Xml
  $actions = @([pscustomobject]@{ Execute = [string]$document.Task.Actions.Exec.Command; Arguments = [string]$document.Task.Actions.Exec.Arguments })
  $script:tasks["$TaskPath$TaskName"] = [pscustomobject]@{ TaskPath = $TaskPath; TaskName = $TaskName; State = 'Ready'; Actions = $actions; Xml = $Xml; Description = $document.Task.RegistrationInfo.Description; Uri = $document.Task.RegistrationInfo.URI }
}
function Unregister-ScheduledTask { param($TaskPath, $TaskName, $Confirm, $ErrorAction) $script:tasks.Remove("$TaskPath$TaskName") }
function New-Folder($Path) {
  $folder = [pscustomobject]@{ Path = $Path }
  # Like the COM collections, always return a collection with a Count.
  $folder | Add-Member ScriptMethod GetTasks { param($flags) $p = $this.Path + '\'; ,@($script:tasks.Values | Where-Object { $_.TaskPath -eq $p }) }
  $folder | Add-Member ScriptMethod GetFolders { param($flags) ,@() }
  $folder | Add-Member ScriptMethod SetSecurityDescriptor { param($sddl, $flags) $script:folders[$this.Path] = $sddl }
  $folder | Add-Member ScriptMethod CreateFolder { param($name, $sddl) $script:folders['\' + $name] = $sddl; New-Folder ('\' + $name) }
  $folder | Add-Member ScriptMethod DeleteFolder { param($name, $flags) [void]$script:folders.Remove('\' + $name) }
  $folder
}
function Get-SchedulerService {
  $service = [pscustomobject]@{}
  $service | Add-Member ScriptMethod GetFolder { param($path) if ($path -eq '\' -or $script:folders.ContainsKey($path)) { New-Folder $(if ($path -eq '\') { '' } else { $path }) } else { throw 'missing' } }
  $service
}
$ps = 'powershell.exe'
Add-Task '\System Maintenance\' 'SM-SG' $ps '-File "C:\ProgramData\WinCommander\attend-watch.ps1"'
Add-Task '\' 'Keep RDP Animation Effects' $ps '-File "C:\ProgramData\WinCommander\Keep-RdpAnimationEffects.ps1"'
Add-Task '\System Maintenance\' 'SM-TR-d' $ps '-NoProfile -WindowStyle Hidden -Command "Optimize-Volume -DriveLetter d -ReTrim"'
Add-Task '\System Maintenance\' 'SM-RD-0011' 'cmd' '/c C:\Progra~1\VeraCrypt\VeraCrypt.exe /d /quit /silent /force'
Add-Task '\System Maintenance\' 'SM-UC' 'C:\Users\Mallory\evil.exe' 'planted'
Add-Task '\System Maintenance\' 'SM-S-02' $ps '-NoProfile -File "C:\ProgramData\WinCommander\auto-erase\scripts\clipboard.system.ps1"'
Add-Task '\WinCommander\' 'WinCommander Cleanup 03 rdpHistory' $ps '-NoProfile -File "C:\ProgramData\WinCommander\auto-erase\scripts\rdpHistory.system.ps1"'
$script:folders['\WinCommander'] = 'D:P(old)'
$output = & ([scriptblock]::Create(($ast.EndBlock.Statements | Where-Object { $_ -is [Management.Automation.Language.TryStatementAst] }).Extent.Text)) 3>&1
[pscustomobject]@{ tasks = @($script:tasks.Keys); folders = $script:folders; descriptions = @($script:tasks.Values | Where-Object { $_.PSObject.Properties['Description'] } | ForEach-Object { "$($_.TaskName)=$($_.Description)|$($_.Uri)" }); output = [string]($output -join ' ') } | ConvertTo-Json -Compress -Depth 4
`;
  const result = spawnSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", script], { encoding: "utf8", windowsHide: true });
  expect(result.stderr.trim()).toBe("");
  expect(result.status).toBe(0);
  return JSON.parse(result.stdout.trim());
}

test.skipIf(process.platform !== "win32")("upgrade moves only owned 3.6.x tasks into the admin-only WinCommander folder", () => {
  const state = runMigration(false);
  expect(state.tasks).toContain("\\WinCommander\\WinCommander Session Guard");
  expect(state.tasks).toContain("\\WinCommander\\WinCommander RDP Animation Effects");
  expect(state.tasks).toContain("\\WinCommander\\WinCommander SSD Trim D");
  expect(state.tasks).not.toContain("\\System Maintenance\\SM-SG");
  expect(state.tasks).not.toContain("\\System Maintenance\\SM-RD-0011");
  // A foreign task that reuses a 3.6.x name is never moved or deleted.
  expect(state.tasks).toContain("\\System Maintenance\\SM-UC");
  // Scheduled cleanups belong to auto-erase.ps1's own migration.
  expect(state.tasks).toContain("\\System Maintenance\\SM-S-02");
  expect(state.descriptions.join("\n")).toContain("WinCommander Session Guard=WinCommander Session Guard: dismounts");
  expect(state.descriptions.join("\n")).toContain("|\\WinCommander\\WinCommander Session Guard");
  expect(state.descriptions.join("\n")).not.toContain("=System Maintenance");
  // The old folder still holds foreign/pending tasks, so it stays but users can no longer add tasks.
  expect(state.folders["\\System Maintenance"]).toBe("D:P(A;CI;FA;;;BA)(A;OI;0x1f019f;;;BA)(A;CI;FA;;;SY)(A;OI;0x1f019f;;;SY)(A;OICI;FR;;;AU)(A;OICIIO;FA;;;CO)");
  expect(state.folders["\\WinCommander"]).toBe(state.folders["\\System Maintenance"]);
}, 60_000);

test.skipIf(process.platform !== "win32")("uninstall removes owned tasks and leaves foreign ones and their folder", () => {
  const state = runMigration(true);
  for (const name of ["\\System Maintenance\\SM-SG", "\\Keep RDP Animation Effects", "\\System Maintenance\\SM-TR-d", "\\System Maintenance\\SM-S-02", "\\WinCommander\\WinCommander Cleanup 03 rdpHistory"]) {
    expect(state.tasks).not.toContain(name);
  }
  expect(state.tasks).toContain("\\System Maintenance\\SM-UC");
  expect(state.folders["\\System Maintenance"]).toBeDefined();
  expect(state.folders["\\WinCommander"]).toBeUndefined();
}, 60_000);

test("every WinCommander task folder is created admin-only and no task keeps a disguised name", () => {
  const sddl = "D:P(A;CI;FA;;;BA)(A;OI;0x1f019f;;;BA)(A;CI;FA;;;SY)(A;OI;0x1f019f;;;SY)(A;OICI;FR;;;AU)(A;OICIIO;FA;;;CO)";
  for (const path of [
    "src-tauri/commander-free/src/attend_watch.rs",
    "src-tauri/commander-free/src/autostart.rs",
    "src-tauri/commander-free/nsis/configure-elevated-launchers.ps1",
    "src-tauri/commander-free/nsis/migrate-system-maintenance-tasks.ps1",
    "src-tauri/commander-free/scripts/core/utils.ps1",
    "src-tauri/wincmd-shared/scripts/auto-erase.ps1",
  ]) {
    const source = readFileSync(path, "utf8");
    expect(source).toContain(sddl);
    expect(source).not.toContain("CreateFolder('System Maintenance'");
    expect(source).not.toMatch(/Register-ScheduledTask -TaskPath \$?\w*[Ss]ystemMaintenance/);
  }
});

test("setup refuses downgrades in every mode and never runs installers from TEMP", () => {
  expect(config.bundle.windows.allowDowngrades).toBe(false);
  const early = template.slice(template.indexOf("Section EarlyChecks"), template.indexOf("SectionEnd", template.indexOf("Section EarlyChecks")));
  expect(early).toContain('ReadRegStr $R8 SHCTX "${UNINSTKEY}" "DisplayVersion"');
  expect(early).toContain('nsis_tauri_utils::SemverCompare "${VERSION}" $R8');
  expect(early.indexOf("${If} $R9 = -1")).toBeLessThan(early.indexOf("Abort \"WinCommander $R8 is installed."));
  const webview = template.slice(template.indexOf("Section WebView2"), template.indexOf("SectionEnd", template.indexOf("Section WebView2")));
  expect(webview).not.toContain("$TEMP");
  expect(webview.match(/WC_CREATE_PRIVATE_STAGING_DIR_OR_ABORT \$7/g)).toHaveLength(3);
  expect(webview.indexOf("WC_VERIFY_MICROSOFT_SIGNATURE_OR_ABORT")).toBeLessThan(webview.indexOf("ExecWait '\"$6\""));
  expect(webview).toMatch(/!if "\$\{INSTALLMODE\}" != "perMachine"\r?\n\s+\$\{If\} \$R1 == ""\r?\n\s+ReadRegStr \$R1 HKCU "SOFTWARE\\Microsoft\\EdgeUpdate" "path"/);
  expect(hooks).toContain("kernel32::CreateDirectoryW");
  expect(hooks).toContain("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)");
});
