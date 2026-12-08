Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# Regression: Block Telemetry (a recommended, Fix All-eligible toggle) wrote
# Defender's Spynet policy, which locks Windows Security's cloud protection
# and sample submission switches. No real Defender policy is read or written:
# part 1 is static, part 2 uses a disposable HKCU fixture root.

$repoRoot = Join-Path $PSScriptRoot '../..'
$spynetPattern = '(?i)Windows Defender\\Spynet'

# ── Part 1: no backend script may write the Spynet policy or MAPS prefs ──
$scripts = @(Get-ChildItem -LiteralPath (Join-Path $repoRoot 'src-tauri') -Recurse -Filter '*.ps1' -File |
    Where-Object { $_.FullName -notmatch '[\\/]target[\\/]' })
if ($scripts.Count -lt 20) { throw "Expected the backend script tree, found $($scripts.Count) scripts" }
foreach ($file in $scripts) {
    $tokens = $null; $errors = $null
    $ast = [Management.Automation.Language.Parser]::ParseFile($file.FullName, [ref]$tokens, [ref]$errors)
    $writes = $ast.FindAll({
        param($node)
        if ($node -is [Management.Automation.Language.HashtableAst]) {
            # @{ Path = '...Spynet'; Name = ...; Value = ... } is a write row.
            $keys = @($node.KeyValuePairs | ForEach-Object { $_.Item1.Extent.Text.Trim('"', "'") })
            return ($keys -contains 'Value') -and $node.Extent.Text -match $spynetPattern
        }
        if ($node -is [Management.Automation.Language.CommandAst]) {
            $name = $node.GetCommandName()
            if ($name -in @('Set-ItemProperty', 'New-ItemProperty', 'Set-RegistryValueSafe') -and $node.Extent.Text -match $spynetPattern) { return $true }
            if ($name -eq 'Set-MpPreference' -and $node.Extent.Text -match '(?i)-(MAPSReporting|SubmitSamplesConsent|DisableBlockAtFirstSeen)\b') { return $true }
        }
        $false
    }, $true)
    foreach ($write in $writes) {
        throw "$($file.Name):$($write.Extent.StartLineNumber) writes Defender cloud policy: $($write.Extent.Text)"
    }
}
Write-Output 'PASS: no backend script writes Defender Spynet policy or MAPS preferences'

# Undo must delete the legacy values (an explicit allow value would keep the lock).
$telemetry = [Management.Automation.Language.Parser]::ParseFile(
    (Join-Path $repoRoot 'src-tauri/commander-free/scripts/modules/privacy/telemetry.ps1'), [ref]$null, [ref]$null)
$enable = $telemetry.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Enable-Telemetry' }, $true)
foreach ($hive in @('HKCU', 'HKLM')) {
    foreach ($name in @('SpyNetReporting', 'SubmitSamplesConsent')) {
        $row = '@{ Path = "' + $hive + ':\SOFTWARE\Policies\Microsoft\Windows Defender\Spynet"; Name = "' + $name + '" }'
        if (-not $enable.Extent.Text.Contains($row)) { throw "Enable-Telemetry no longer removes $hive Spynet $name" }
    }
}
Write-Output 'PASS: Enable-Telemetry removes the legacy Spynet values'

# ── Part 2: installer repair removes only WinCommander's exact write ──
$repair = Join-Path $repoRoot 'src-tauri/commander-free/nsis/repair-defender-cloud-policy.ps1'
$hostExe = (Get-Process -Id $PID).Path
$fixture = "HKCU:\Software\WinCommanderTests\{$([guid]::NewGuid())}"
$machine = "$fixture\Machine"
$users = "$fixture\Users"
$machineSpynet = "$machine\Windows Defender\Spynet"
$userSpynet = "$users\S-1-5-21-1000\SOFTWARE\Policies\Microsoft\Windows Defender\Spynet"

function Set-Dword([string]$Path, [string]$Name, [int]$Value) {
    if (-not (Test-Path -LiteralPath $Path)) { New-Item -Path $Path -Force | Out-Null }
    New-ItemProperty -LiteralPath $Path -Name $Name -Value $Value -PropertyType DWord -Force | Out-Null
}
function Initialize-Fixture([switch]$NoUser, [switch]$NoMrt, [int]$Reporting = 0, [string]$ExtraValue) {
    if (Test-Path -LiteralPath $fixture) { Remove-Item -LiteralPath $fixture -Recurse -Force }
    Set-Dword $machineSpynet 'SpyNetReporting' $Reporting
    Set-Dword $machineSpynet 'SubmitSamplesConsent' 2
    if ($ExtraValue) { Set-Dword $machineSpynet $ExtraValue 1 }
    if (-not $NoMrt) { Set-Dword "$machine\MRT" 'DontReportInfectionInformation' 1 }
    New-Item -Path "$users\S-1-5-21-1000_Classes" -Force | Out-Null
    if (-not $NoUser) {
        Set-Dword $userSpynet 'SpyNetReporting' 0
        Set-Dword $userSpynet 'SubmitSamplesConsent' 2
    }
}
function Invoke-Repair([hashtable]$Extra = @{}) {
    $output = & $hostExe -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $repair -MachinePolicyRoot $machine -UserHivesRoot $users @Extra 2>&1
    if ($LASTEXITCODE -ne 0) { throw "Repair exited $LASTEXITCODE" }
    ($output | Out-String).Trim()
}
function Get-Dword([string]$Path, [string]$Name) {
    $item = Get-ItemProperty -LiteralPath $Path -ErrorAction SilentlyContinue
    if ($null -eq $item -or $null -eq $item.PSObject.Properties[$Name]) { return $null }
    $item.$Name
}

try {
    Initialize-Fixture
    $result = Invoke-Repair
    if ($result -notmatch 'removed') { throw "Owned policy was not removed: $result" }
    if (Test-Path -LiteralPath $machineSpynet) { throw 'The emptied machine Spynet key should be removed' }
    if (Test-Path -LiteralPath $userSpynet) { throw 'The emptied user Spynet key should be removed' }
    if ((Get-Dword "$machine\MRT" 'DontReportInfectionInformation') -ne 1) { throw 'MRT reporting belongs to Block Telemetry and must stay' }
    Write-Output 'PASS: WinCommander-written Spynet policy is deleted, not rewritten'

    $cases = [ordered]@{
        'administrator override value present' = @{ ExtraValue = 'LocalSettingOverrideSpynetReporting' }
        'no user-hive fingerprint'             = @{ NoUser = $true }
        'no MRT companion value'               = @{ NoMrt = $true }
        'different reporting level'            = @{ Reporting = 2 }
    }
    foreach ($case in $cases.GetEnumerator()) {
        $options = $case.Value
        Initialize-Fixture @options
        $result = Invoke-Repair
        if ($result -notmatch 'not-owned') { throw "$($case.Key): expected no change, got $result" }
        if ($null -eq (Get-Dword $machineSpynet 'SpyNetReporting') -or (Get-Dword $machineSpynet 'SubmitSamplesConsent') -ne 2) {
            throw "$($case.Key): a policy WinCommander did not provably write was changed"
        }
    }
    Write-Output 'PASS: foreign or partial Defender policy is left untouched'

    # A stand-in guard that refuses, as the real one does for a value a domain
    # GPO owns; and a guard that cannot be loaded.
    $stub = Join-Path ([IO.Path]::GetTempPath()) "wc-guard-$([guid]::NewGuid()).ps1"
    Set-Content -LiteralPath $stub -Value "function Assert-WCNotDomainPolicy { param(`$Path, `$Name) throw 'Not changed: fixture' }"
    try {
        foreach ($case in @(@{ Guard = $stub; Expect = 'domain-policy' }, @{ Guard = "$stub.missing"; Expect = 'deferred' })) {
            Initialize-Fixture
            $result = Invoke-Repair @{ DomainPolicyGuard = $case.Guard }
            if ($result -notmatch $case.Expect) { throw "Expected $($case.Expect), got $result" }
            if ((Get-Dword $machineSpynet 'SubmitSamplesConsent') -ne 2 -or (Get-Dword $userSpynet 'SubmitSamplesConsent') -ne 2) {
                throw "$($case.Expect): the policy must be left in place"
            }
        }
    }
    finally { Remove-Item -LiteralPath $stub -Force }
    Write-Output 'PASS: a domain-owned or unverifiable Defender policy is left in place'
}
finally {
    if (Test-Path -LiteralPath $fixture) { Remove-Item -LiteralPath $fixture -Recurse -Force }
    $parent = 'HKCU:\Software\WinCommanderTests'
    if ((Test-Path -LiteralPath $parent) -and -not (Get-ChildItem -LiteralPath $parent)) { Remove-Item -LiteralPath $parent }
}
