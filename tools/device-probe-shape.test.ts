import { expect, test } from "bun:test";

const powershell = process.platform === "win32" ? "powershell.exe" : "pwsh";

// Loads named functions from the real scripts, with Windows cmdlets replaced by
// the mocks in `body`, and returns the JSON the script writes.
async function runWithMocks(functions: Array<[string, string]>, body: string): Promise<unknown> {
  const loads = functions.map(([file, name]) => `Invoke-Expression (& $find '${file}' '${name}').Extent.Text`).join("\n");
  const script = String.raw`
$ProgressPreference = 'SilentlyContinue'
$tokens = $null; $errors = $null
$find = { param($file, $name)
  $ast = [Management.Automation.Language.Parser]::ParseFile((Join-Path (Get-Location) $file), [ref]$tokens, [ref]$errors)
  $ast.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name }, $true)
}
${loads}
Invoke-Expression (& $find 'src-tauri/commander-free/scripts/core/utils.ps1' 'ConvertTo-JsonOutput').Extent.Text
${body}
`;
  const encoded = Buffer.from(script, "utf16le").toString("base64");
  const child = Bun.spawn([powershell, "-NoProfile", "-NonInteractive", "-EncodedCommand", encoded], { stdout: "pipe", stderr: "pipe" });
  const [stdout, stderr, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited]);
  expect({ code, stderr }).toEqual({ code: 0, stderr: "" });
  return JSON.parse(stdout);
}

const bridge = "src-tauri/commander-free/scripts/core/settings-bridge.ps1";

// Settings requires device.disks[].model/diskType strings and a list; a null
// Model or an unrolled single disk failed every probe-carrying settings write.
test("probe reports disks as a string-typed list and NVMe SSDs as SSD", async () => {
  const out = await runWithMocks([[bridge, "Set-WCDeviceDisks"]], String.raw`
function Get-CimInstance { param($ClassName, $Namespace, $EA)
  if ($ClassName -eq 'MSFT_PhysicalDisk') { return $script:physical }
  $script:drives
}
$drive = { param($i, $model, $size) [pscustomobject]@{ Index = $i; Model = $model; Size = $size; MediaType = 'Fixed hard disk media' } }
$pd = { param($id, $media, $bus) [pscustomobject]@{ DeviceId = "$id"; MediaType = $media; BusType = $bus } }
$cases = @(
  @{ drives = @(& $drive 0 'SAMSUNG MZVL21T0HCLR-00BH1' 1024203640320); physical = @(& $pd 0 4 17) },
  @{ drives = @((& $drive 0 $null $null), (& $drive 1 'WDC WD40EFRX' 4000787030016), (& $drive 2 'Msft Virtual Disk' 137438953472), (& $drive 3 'KINGSTON NVMe' 1)); physical = @((& $pd 1 3 11), (& $pd 2 0 6)) },
  @{ drives = @(); physical = @() }
)
$out = foreach ($c in $cases) {
  $script:drives = $c.drives; $script:physical = $c.physical
  $state = @{ device = @{ disks = @() } }
  Set-WCDeviceDisks -Device $state.device
  ConvertTo-JsonOutput $state
}
ConvertTo-Json @($out) -Compress
`) as string[];
  const [nvme, mixed, none] = out.map(json => (JSON.parse(json) as { device: { disks: unknown } }).device.disks);
  expect(nvme).toEqual([{ model: "SAMSUNG MZVL21T0HCLR-00BH1", sizeGb: 953.86, diskType: "SSD" }]);
  expect(mixed).toEqual([
    { model: "", sizeGb: 0, diskType: "Unknown" },
    { model: "WDC WD40EFRX", sizeGb: 3726.02, diskType: "HDD" },
    { model: "Msft Virtual Disk", sizeGb: 128, diskType: "Unknown" },
    { model: "KINGSTON NVMe", sizeGb: 0, diskType: "SSD" },
  ]);
  expect(none).toEqual([]);
}, 15_000);

test("probe marks local admins by SID, not by the localized group or MACHINE\\user name", async () => {
  const out = await runWithMocks([[bridge, "Get-WCLocalAdminSids"], [bridge, "Set-WCDeviceUsers"]], String.raw`
$logon = [datetime]::new(2026, 12, 1, 14, 12, 46, [DateTimeKind]::Local)
function Get-LocalUser { param($EA) @(
  [pscustomobject]@{ Name = 'alice'; Enabled = $true; LastLogon = $logon; SID = [pscustomobject]@{ Value = 'S-1-5-21-1-2-3-1000' } },
  [pscustomobject]@{ Name = 'Guest'; Enabled = $false; LastLogon = $null; SID = [pscustomobject]@{ Value = 'S-1-5-21-1-2-3-501' } }
) }
function Get-LocalGroupMember { param($SID, $ErrorAction)
  if ($SID -ne 'S-1-5-32-544') { throw "group looked up by name: $SID" }
  [pscustomobject]@{ Name = 'SERVER\alice'; SID = [pscustomobject]@{ Value = 'S-1-5-21-1-2-3-1000' } }
}
$state = @{ device = @{ users = @() } }
Set-WCDeviceUsers -Device $state.device
$single = @{ device = @{} }
function Get-LocalUser { param($EA) [pscustomobject]@{ Name = 'Solo'; Enabled = $true; LastLogon = $null; SID = [pscustomobject]@{ Value = 'S-1-5-21-9' } } }
Set-WCDeviceUsers -Device $single.device
ConvertTo-Json @((ConvertTo-JsonOutput $state), (ConvertTo-JsonOutput $single), $logon.ToUniversalTime().ToString('s')) -Compress
`) as [string, string, string];
  const users = (JSON.parse(out[0]) as { device: { users: Array<Record<string, unknown>> } }).device.users;
  expect(users).toEqual([
    { username: "alice", enabled: true, isAdmin: true, lastLogon: `${out[2]}Z`, sid: "S-1-5-21-1-2-3-1000" },
    { username: "Guest", enabled: false, isAdmin: false, lastLogon: null, sid: "S-1-5-21-1-2-3-501" },
  ]);
  expect((JSON.parse(out[1]) as { device: { users: unknown[] } }).device.users).toHaveLength(1);
}, 15_000);

test("Recycle Bin counts as shown when Windows has no HideDesktopIcons value", async () => {
  const out = await runWithMocks([[bridge, "Test-WCDesktopIconVisible"]], String.raw`
function Get-ItemProperty { param($Path, $Name, $EA)
  $value = $script:reg["$(Split-Path $Path -Leaf)"]
  if ($null -ne $value) { [pscustomobject]@{ $Name = $value } }
}
$clsid = '{645FF040-5081-101B-9F08-00AA002F954E}'
$results = foreach ($reg in @(@{}, @{ NewStartPanel = 1 }, @{ NewStartPanel = 1; ClassicStartMenu = 0 })) {
  $script:reg = $reg
  Test-WCDesktopIconVisible -Clsid $clsid -DefaultVisible $true
  Test-WCDesktopIconVisible -Clsid $clsid -DefaultVisible $false
}
ConvertTo-Json @($results) -Compress
`);
  // [absent: recycle bin, absent: other icon, hidden x2, shown in one location x2]
  expect(out).toEqual([true, false, false, false, true, true]);
}, 15_000);

test("Get-SystemInfo reports one fixed drive as a one-item disks list", async () => {
  const out = await runWithMocks([["src-tauri/commander-free/scripts/modules/dashboard/info.ps1", "Get-SystemInfo"]], String.raw`
function Get-ItemProperty { param($Path, $ErrorAction) [pscustomobject]@{ CurrentBuildNumber = '26100'; UBR = 1; ProductName = 'Windows Server 2025'; DisplayVersion = '24H2' } }
function Test-IsAdmin { $true }
function Get-CimInstance { param($ClassName, $Filter, $EA, $ErrorAction)
  switch ($ClassName) {
    'Win32_LogicalDisk' { [pscustomobject]@{ DeviceID = 'C:'; Size = 100GB; FreeSpace = 40GB } }
    'Win32_ComputerSystem' { [pscustomobject]@{ TotalPhysicalMemory = 16GB; PCSystemType = 1 } }
    default { $null }
  }
}
ConvertTo-JsonOutput (Get-SystemInfo)
`) as { disks: unknown };
  expect(out.disks).toEqual([{ id: "C:", label: "C: Drive", totalGb: 100, usedGb: 60, freeGb: 40, percent: 60 }]);
}, 15_000);
