import { expect, test } from "bun:test";
import { readBitLockerVolumes } from "../src/lib/cryptoEraseTargets";

// The app runs backend scripts with Windows PowerShell 5.1 (powershell.exe), never pwsh.
const windows = process.platform === "win32";

async function runWindowsPowerShell(script: string): Promise<string> {
  const encoded = Buffer.from(`$ProgressPreference = 'SilentlyContinue'\n${script}`, "utf16le").toString("base64");
  const child = Bun.spawn(["powershell.exe", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", encoded], {
    cwd: `${import.meta.dir}/..`, stdout: "pipe", stderr: "pipe",
  });
  const [stdout, stderr, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited]);
  if (code !== 0 || stderr.trim()) throw new Error(`powershell.exe failed (${code}): ${stderr}`);
  return stdout;
}

const loadFunctions = (file: string, names: string[]) => String.raw`
$tokens = $null; $errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile((Join-Path (Get-Location) '${file}'), [ref]$tokens, [ref]$errors)
foreach ($name in @(${names.map(name => `'${name}'`).join(", ")})) {
  $nodes = $ast.FindAll({ param($n) $n -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name }, $true)
  if ($nodes.Count -ne 1) { throw "Expected one definition of $name" }
  . ([scriptblock]::Create($nodes[0].Extent.Text))
}`;

test.skipIf(!windows)("every backend script parses under Windows PowerShell 5.1 and avoids PowerShell 7-only parameters", async () => {
  const output = await runWindowsPowerShell(String.raw`
$ps7Only = @('AsArray', 'AsHashtable', 'AsByteStream', 'AsUTC', 'EnumsAsStrings', 'LeafBase', 'SkipCertificateCheck', 'SkipHttpErrorCheck', 'Parallel')
$problems = foreach ($file in Get-ChildItem -LiteralPath 'src-tauri/commander-free/scripts' -Recurse -Filter *.ps1 -File) {
  $tokens = $null; $errors = $null
  # The app hands scripts to PowerShell as UTF-8 text; ParseFile would decode BOM-less files as ANSI.
  $ast = [System.Management.Automation.Language.Parser]::ParseInput([IO.File]::ReadAllText($file.FullName), [ref]$tokens, [ref]$errors)
  foreach ($e in $errors) { '{0}:{1} {2}' -f $file.Name, $e.Extent.StartLineNumber, $e.Message }
  foreach ($p in $ast.FindAll({ param($n) $n -is [System.Management.Automation.Language.CommandParameterAst] }, $true)) {
    if ($ps7Only -contains $p.ParameterName) { '{0}:{1} -{2} is PowerShell 7 only' -f $file.Name, $p.Extent.StartLineNumber, $p.ParameterName }
  }
}
ConvertTo-Json -InputObject @($problems) -Compress`);
  expect(JSON.parse(output.trim())).toEqual([]);
});

test.skipIf(!windows)("BitLocker volume list survives the router as a list for zero, one and many volumes", async () => {
  const output = await runWindowsPowerShell(String.raw`
${loadFunctions("src-tauri/commander-free/scripts/core/utils.ps1", ["ConvertTo-JsonOutput"])}
${loadFunctions("src-tauri/commander-free/scripts/modules/vault/volumes.ps1", ["Get-BitLockerVolumes"])}
function New-Volume($letter) {
  [pscustomobject]@{ MountPoint = $letter; VolumeType = 'Data'; VolumeStatus = 'FullyEncrypted'; EncryptionMethod = 'XtsAes256'
    KeyProtector = @([pscustomobject]@{ KeyProtectorType = 'RecoveryPassword'; BackupUsed = $false }) }
}
$cases = @{ none = @(); one = @(New-Volume 'C:'); two = @((New-Volume 'C:'), (New-Volume 'D:')) }
$results = @{}
foreach ($case in $cases.Keys) {
  $script:volumes = $cases[$case]
  function Get-BitLockerVolume { param($ErrorAction) $script:volumes }
  $results[$case] = ConvertTo-JsonOutput (Get-BitLockerVolumes)
}
function Get-BitLockerVolume { param($ErrorAction) throw 'BitLocker is not installed' }
$results['missing'] = ConvertTo-JsonOutput (Get-BitLockerVolumes)
ConvertTo-Json -InputObject $results -Compress`);
  const results = JSON.parse(output.trim()) as Record<string, string>;
  const lengths = Object.fromEntries(Object.entries(results).map(([name, json]) => [name, readBitLockerVolumes(JSON.parse(json))?.length]));
  expect(lengths).toEqual({ none: 0, one: 1, two: 2, missing: 0 });
  expect(typeof JSON.parse(results.one)).toBe("object");
  expect(readBitLockerVolumes(JSON.parse(results.one))?.[0]).toMatchObject({ mountPoint: "C:", recoveryPasswordPresent: true, protectorTypes: ["RecoveryPassword"] });
});

test.skipIf(!windows)("hardening block commands report an applied receipt on success", async () => {
  const commands = [
    ["src-tauri/commander-free/scripts/modules/tweaks/security.ps1", "Block-AnonymousSamEnumeration"],
    ["src-tauri/commander-free/scripts/modules/tweaks/server.ps1", "Block-WDigestCredentials"],
    ["src-tauri/commander-free/scripts/modules/tweaks/server.ps1", "Block-LegacyNtlm"],
    ["src-tauri/commander-free/scripts/modules/tweaks/system.ps1", "Block-DevHomeOutlookAutoInstall"],
  ];
  const output = await runWindowsPowerShell(String.raw`
${commands.map(([file, name]) => loadFunctions(file, [name])).join("\n")}
function Assert-IsAdmin {}
function Test-Path { $true }
function New-Item {}
function Set-ItemProperty {}
$receipts = [ordered]@{}
${commands.map(([, name]) => `$receipts['${name}'] = ${name}`).join("\n")}
ConvertTo-Json -InputObject $receipts -Compress`);
  const receipts = JSON.parse(output.trim()) as Record<string, { status: string; state?: string; error?: boolean }>;
  for (const [, name] of commands) {
    expect(receipts[name]).toMatchObject({ status: "applied", state: "blocked" });
    expect(receipts[name].error).toBeUndefined();
  }
});
