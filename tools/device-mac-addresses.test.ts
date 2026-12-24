import { expect, test } from "bun:test";

const powershell = process.platform === "win32" ? "powershell.exe" : "pwsh";

// Settings deserializes device.macAddresses as a list; a scalar here made every
// probe-carrying settings write (startup, Auto Heal) fail and revert.
test("system probe always reports MAC addresses as a JSON list without touching Windows", async () => {
  const script = String.raw`
$ProgressPreference = 'SilentlyContinue'
$tokens = $null; $errors = $null
$find = { param($file, $name)
  $ast = [Management.Automation.Language.Parser]::ParseFile((Join-Path (Get-Location) $file), [ref]$tokens, [ref]$errors)
  $ast.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name }, $true)
}
$bridge = 'src-tauri/commander-free/scripts/core/settings-bridge.ps1'
$probe = & $find $bridge 'Get-WCSystemProbe'
$call = $probe.Body.Find({ param($n) $n -is [Management.Automation.Language.CommandAst] -and $n.GetCommandName() -eq 'Set-WCDeviceMacAddresses' }, $true)
if (-not $call -or $call.Extent.Text -notmatch '\$state\.device') { throw 'probe does not record MAC addresses through the list writer' }
Invoke-Expression (& $find $bridge 'Set-WCDeviceMacAddresses').Extent.Text
Invoke-Expression (& $find 'src-tauri/commander-free/scripts/core/utils.ps1' 'ConvertTo-JsonOutput').Extent.Text
function Get-NetAdapter { param($EA) $script:adapters }
function New-Adapter($status, $mac) { [pscustomobject]@{ Status = $status; MacAddress = $mac } }
$cases = [ordered]@{
  single = @((New-Adapter 'Up' '02-00-00-00-00-01'), (New-Adapter 'Disconnected' '02-00-00-00-00-02'))
  tunnelOnly = @(New-Adapter 'Up' '')
  none = @()
  mixed = @((New-Adapter 'Up' '02-00-00-00-00-04'), (New-Adapter 'Up' ''), (New-Adapter 'Up' '02-00-00-00-00-03'))
}
$out = [ordered]@{}
foreach ($name in $cases.Keys) {
  $script:adapters = $cases[$name]
  $state = @{ device = @{ macAddresses = @() } }
  Set-WCDeviceMacAddresses -Device $state.device
  $out[$name] = ConvertTo-JsonOutput $state
}
ConvertTo-Json @($out.Values) -Compress
`;
  const encoded = Buffer.from(script, "utf16le").toString("base64");
  const child = Bun.spawn([powershell, "-NoProfile", "-NonInteractive", "-EncodedCommand", encoded], { stdout: "pipe", stderr: "pipe" });
  const [stdout, stderr, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited]);
  expect({ code, stderr }).toEqual({ code: 0, stderr: "" });
  const [single, tunnelOnly, none, mixed] = (JSON.parse(stdout) as string[])
    .map(json => (JSON.parse(json) as { device: { macAddresses: unknown } }).device.macAddresses);
  expect(single).toEqual(["02-00-00-00-00-01"]);
  expect(tunnelOnly).toEqual([]);
  expect(none).toEqual([]);
  expect(mixed).toEqual(["02-00-00-00-00-04", "02-00-00-00-00-03"]);
}, 15_000);
