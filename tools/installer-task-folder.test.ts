import { expect, test } from "bun:test";
import { readFileSync } from "node:fs";
import { spawnSync } from "node:child_process";

const hooks = readFileSync("src-tauri/commander-free/nsis/hooks.nsh", "utf8");
const template = readFileSync("src-tauri/commander-free/nsis/installer.nsi", "utf8");
const config = JSON.parse(readFileSync("src-tauri/commander-free/tauri.conf.json", "utf8"));

// Runs the migration script against an in-memory Task Scheduler. Nothing here
// reaches the real Scheduler: every cmdlet and the COM service are replaced.
function runMigration(uninstall: boolean, extra = "") {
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
function New-Principal($Account) {
  if ($Account -eq 'S-1-5-32-545') { [pscustomobject]@{ UserId = ''; GroupId = $Account; RunLevel = 'Limited' } }
  else { [pscustomobject]@{ UserId = $Account; GroupId = ''; RunLevel = 'Highest' } }
}
function Add-Task($Path, $Name, $Execute, $Arguments, $State = 'Ready', $Account = 'SYSTEM', $Triggers = 1) {
  $script:tasks["$Path$Name"] = [pscustomobject]@{ TaskPath = $Path; TaskName = $Name; State = $State; Principal = (New-Principal $Account); Triggers = @(1..$Triggers); Actions = @([pscustomobject]@{ Execute = $Execute; Arguments = $Arguments }); Xml = "<Task xmlns='http://schemas.microsoft.com/windows/2004/02/mit/task'><RegistrationInfo><Description>System Maintenance</Description></RegistrationInfo><Principals><Principal><UserId>$Account</UserId></Principal></Principals><Triggers>$Triggers</Triggers><Settings><Enabled>$($State -ne 'Disabled')</Enabled></Settings><Actions><Exec><Command>$Execute</Command><Arguments>$Arguments</Arguments></Exec></Actions></Task>" }
}
function Get-ScheduledTask { param($TaskPath, $TaskName, $ErrorAction)
  if ($TaskName) { return $script:tasks["$TaskPath$TaskName"] }
  @($script:tasks.Values | Where-Object { $_.TaskPath -eq $TaskPath })
}
function Export-ScheduledTask { param($TaskPath, $TaskName, $ErrorAction) $script:tasks["$TaskPath$TaskName"].Xml }
function Register-ScheduledTask { param($TaskPath, $TaskName, $Xml, $ErrorAction)
  if (-not $script:folders.ContainsKey($TaskPath.TrimEnd('\'))) { throw "Folder missing for $TaskPath" }
  [xml]$document = $Xml
  if ($script:failRegister -eq $TaskName) { throw 'Scheduler refused the task.' }
  $actions = @([pscustomobject]@{ Execute = [string]$document.Task.Actions.Exec.Command; Arguments = [string]$document.Task.Actions.Exec.Arguments })
  $account = [string]$document.Task.Principals.Principal.UserId
  if ($script:downgradeRegistered) { $account = 'S-1-5-32-545' }
  $count = [int]$document.Task.Triggers
  $script:tasks["$TaskPath$TaskName"] = [pscustomobject]@{ TaskPath = $TaskPath; TaskName = $TaskName; State = $(if ([string]$document.Task.Settings.Enabled -eq 'False') { 'Disabled' } else { 'Ready' }); Principal = (New-Principal $account); Triggers = @(1..$count); Actions = $actions; Xml = $Xml; Description = $document.Task.RegistrationInfo.Description; Uri = $document.Task.RegistrationInfo.URI }
}
function Unregister-ScheduledTask { param($TaskPath, $TaskName, $Confirm, $ErrorAction) $script:tasks.Remove("$TaskPath$TaskName") }
function Stop-ScheduledTask { param($TaskPath, $TaskName, $ErrorAction) $script:tasks["$TaskPath$TaskName"].State = 'Ready'; $script:stopped += "$TaskPath$TaskName" }
$script:stopped = @(); $script:failRegister = ''; $script:downgradeRegistered = $false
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
Add-Task '\' 'Keep RDP Animation Effects' $ps '-File "C:\ProgramData\WinCommander\Keep-RdpAnimationEffects.ps1"' 'Ready' 'S-1-5-32-545'
Add-Task '\System Maintenance\' 'SM-TR-d' $ps '-NoProfile -WindowStyle Hidden -Command "Optimize-Volume -DriveLetter d -ReTrim"'
Add-Task '\System Maintenance\' 'SM-RD-0011' 'cmd' '/c C:\Progra~1\VeraCrypt\VeraCrypt.exe /d /quit /silent /force'
Add-Task '\System Maintenance\' 'SM-UC' 'C:\Users\Mallory\evil.exe' 'planted'
Add-Task '\System Maintenance\' 'SM-S-02' $ps '-NoProfile -File "C:\ProgramData\WinCommander\auto-erase\scripts\clipboard.system.ps1"'
Add-Task '\WinCommander\' 'WinCommander Cleanup 03 rdpHistory' $ps '-NoProfile -File "C:\ProgramData\WinCommander\auto-erase\scripts\rdpHistory.system.ps1"'
$script:folders['\WinCommander'] = 'D:P(old)'
${extra}
$output = & ([scriptblock]::Create(($ast.EndBlock.Statements | Where-Object { $_ -is [Management.Automation.Language.TryStatementAst] }).Extent.Text)) 3>&1
[pscustomobject]@{ tasks = @($script:tasks.Keys); folders = $script:folders; stopped = @($script:stopped); accounts = @($script:tasks.Values | ForEach-Object { "$($_.TaskPath)$($_.TaskName)=$($_.Principal.UserId)$($_.Principal.GroupId)|$($_.Triggers.Count)|$($_.State)" }); descriptions = @($script:tasks.Values | Where-Object { $_.PSObject.Properties['Description'] } | ForEach-Object { "$($_.TaskName)=$($_.Description)|$($_.Uri)" }); output = [string]($output -join ' ') } | ConvertTo-Json -Compress -Depth 4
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

test.skipIf(process.platform !== "win32")("uninstall removes the Fleet machine agent task but not a foreign task using its name", () => {
  const add = (execute: string, args: string) => `Add-Task '\\WinCommander\\' 'WinCommander Fleet Machine Agent' '${execute}' '${args}' 'Running'`;
  const ours = runMigration(true, add("C:\\Program Files\\WinCommander\\wincommander-pro.exe", "fleet-machine"));
  expect(ours.tasks).not.toContain("\\WinCommander\\WinCommander Fleet Machine Agent");
  expect(ours.stopped).toContain("\\WinCommander\\WinCommander Fleet Machine Agent");
  const foreign = runMigration(true, add("C:\\Users\\Mallory\\evil.exe", "fleet-machine"));
  expect(foreign.tasks).toContain("\\WinCommander\\WinCommander Fleet Machine Agent");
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

test.skipIf(process.platform !== "win32")("a planted standard-user task under a WinCommander name is neither moved nor removed", () => {
  const planted = String.raw`
Add-Task '\System Maintenance\' 'SM-SP' $ps '-File "C:\ProgramData\WinCommander\ShellPriority\Apply-ShellPriority.ps1"' 'Ready' 'S-1-5-21-1-2-3-1001'
Add-Task '\WinCommander\' 'WinCommander AI Update Cleanup' $ps '-File "C:\Users\Mallory\ProgramData-x.ps1"' 'Ready' 'S-1-5-21-1-2-3-1001'
Add-Task '\System Maintenance\' 'SM-UC' $ps '-File "C:\ProgramData\WinCommander\update-cleanup.ps1"'
`;
  for (const uninstall of [false, true]) {
    const state = runMigration(uninstall, planted);
    expect(state.tasks).toContain("\\System Maintenance\\SM-SP");
    expect(state.tasks).toContain("\\WinCommander\\WinCommander AI Update Cleanup");
    expect(state.tasks).not.toContain("\\WinCommander\\WinCommander Shell Priority");
    // On upgrade the genuine SYSTEM task is kept while a foreign task occupies its new name.
    if (!uninstall) expect(state.tasks).toContain("\\System Maintenance\\SM-UC");
    expect(state.accounts).toContain("\\WinCommander\\WinCommander AI Update Cleanup=S-1-5-21-1-2-3-1001|1|Ready");
  }
}, 60_000);

test.skipIf(process.platform !== "win32")("one task that cannot be copied does not strand the others", () => {
  const state = runMigration(false, String.raw`
$script:failRegister = 'WinCommander Session Guard'
Add-Task '\System Maintenance\' 'SM-SP' $ps '-File "C:\ProgramData\WinCommander\ShellPriority\Apply-ShellPriority.ps1"'
`);
  expect(state.tasks).toContain("\\System Maintenance\\SM-SG");
  expect(state.tasks).not.toContain("\\WinCommander\\WinCommander Session Guard");
  expect(state.tasks).toContain("\\WinCommander\\WinCommander Shell Priority");
  expect(state.tasks).toContain("\\WinCommander\\WinCommander RDP Animation Effects");
  expect(state.tasks).toContain("\\WinCommander\\WinCommander SSD Trim D");
  expect(state.output).toContain("Scheduler refused the task");
  // The legacy folder is still evaluated (and restricted) after a failure.
  expect(state.folders["\\System Maintenance"]).toContain("D:P(");
}, 60_000);

test.skipIf(process.platform !== "win32")("a copy that would change the account, trigger count or enabled state is discarded", () => {
  const state = runMigration(false, String.raw`
$script:downgradeRegistered = $true
Add-Task '\System Maintenance\' 'SM-SP' $ps '-File "C:\ProgramData\WinCommander\ShellPriority\Apply-ShellPriority.ps1"' 'Disabled' 'SYSTEM' 2
`);
  expect(state.tasks).toContain("\\System Maintenance\\SM-SP");
  expect(state.tasks).not.toContain("\\WinCommander\\WinCommander Shell Priority");
  expect(state.output).toContain("replacement verification failed");
  const faithful = runMigration(false, String.raw`
Add-Task '\System Maintenance\' 'SM-SP' $ps '-File "C:\ProgramData\WinCommander\ShellPriority\Apply-ShellPriority.ps1"' 'Disabled' 'SYSTEM' 2
`);
  expect(faithful.tasks).not.toContain("\\System Maintenance\\SM-SP");
  expect(faithful.accounts).toContain("\\WinCommander\\WinCommander Shell Priority=SYSTEM|2|Disabled");
  expect(faithful.accounts).toContain("\\WinCommander\\WinCommander RDP Animation Effects=S-1-5-32-545|1|Ready");
}, 60_000);

test.skipIf(process.platform !== "win32")("a running task is left for the next run on upgrade but stopped and removed on uninstall", () => {
  const running = String.raw`
Add-Task '\System Maintenance\' 'SM-SP' $ps '-File "C:\ProgramData\WinCommander\ShellPriority\Apply-ShellPriority.ps1"' 'Running'
`;
  const upgrade = runMigration(false, running);
  expect(upgrade.tasks).toContain("\\System Maintenance\\SM-SP");
  expect(upgrade.stopped).toEqual([]);
  const removal = runMigration(true, running);
  expect(removal.tasks).not.toContain("\\System Maintenance\\SM-SP");
  expect(removal.stopped).toContain("\\System Maintenance\\SM-SP");
}, 60_000);

test.skipIf(process.platform !== "win32")("vault policy grant adds only the installing account and tolerates a missing group or existing member", () => {
  const script = String.raw`
$ErrorActionPreference = 'Stop'
$path = Join-Path (Get-Location) 'src-tauri/commander-free/nsis/grant-vault-policy-group.ps1'
$me = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$global:added = @(); $global:mode = 'ok'
function Get-LocalGroup { param($Name, $ErrorAction) if ($global:mode -eq 'missing') { throw 'Group not found.' }; [pscustomobject]@{ SID = 'S-1-5-21-1-2-3-1500' } }
function Add-LocalGroupMember { [CmdletBinding()] param($SID, $Member)
  if ($global:mode -eq 'exists') { $PSCmdlet.ThrowTerminatingError([Management.Automation.ErrorRecord]::new([Exception]::new('exists'), 'MemberExists,Microsoft.PowerShell.Commands.AddLocalGroupMemberCommand', 'ResourceExists', $null)) }
  $global:added += "$SID=$Member" }
$out = @()
& $path | Out-Null; $out += "ok=$LASTEXITCODE"
$global:mode = 'exists'; & $path | Out-Null; $out += "exists=$LASTEXITCODE"
$global:mode = 'missing'; & $path | Out-Null; $out += "missing=$LASTEXITCODE"
[pscustomobject]@{ out = $out; added = $global:added; me = $me } | ConvertTo-Json -Compress
`;
  const result = spawnSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", script], { encoding: "utf8", windowsHide: true });
  expect(result.stderr.trim()).toBe("");
  const state = JSON.parse(result.stdout.trim());
  expect(state.out).toEqual(["ok=0", "exists=0", "missing=1"]);
  expect(state.added).toEqual([`S-1-5-21-1-2-3-1500=${state.me}`]);
  const source = readFileSync("src-tauri/commander-free/nsis/grant-vault-policy-group.ps1", "utf8");
  for (const sid of ["S-1-5-18", "S-1-5-19", "S-1-5-20"]) expect(source).toContain(sid);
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
  // A registry entry whose install folder is gone must not block older setups.
  expect(early).toContain('ReadRegStr $R7 SHCTX "${MANUPRODUCTKEY}" ""');
  expect(early.indexOf("${MANUPRODUCTKEY}")).toBeLessThan(early.indexOf("SemverCompare"));
  expect(early.indexOf("${If} $R9 = -1")).toBeLessThan(early.indexOf("Abort \"WinCommander $R8 is installed."));
  const webview = template.slice(template.indexOf("Section WebView2"), template.indexOf("SectionEnd", template.indexOf("Section WebView2")));
  expect(webview).not.toContain("$TEMP");
  expect(webview.match(/WC_CREATE_PRIVATE_STAGING_DIR_OR_ABORT \$7/g)).toHaveLength(3);
  expect(webview.indexOf("WC_VERIFY_MICROSOFT_SIGNATURE_OR_ABORT")).toBeLessThan(webview.indexOf("ExecWait '\"$6\""));
  expect(webview).toMatch(/!if "\$\{INSTALLMODE\}" != "perMachine"\r?\n\s+\$\{If\} \$R1 == ""\r?\n\s+ReadRegStr \$R1 HKCU "SOFTWARE\\Microsoft\\EdgeUpdate" "path"/);
  expect(hooks).toContain("kernel32::CreateDirectoryW");
  expect(hooks).toContain("D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)");
});
