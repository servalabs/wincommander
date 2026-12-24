[CmdletBinding()]
param(
    [string]$MachinePolicyRoot = 'HKLM:\SOFTWARE\Policies\Microsoft',
    [string]$UserHivesRoot = 'Registry::HKEY_USERS',
    [string]$DomainPolicyGuard
)

# Versions up to 3.6.9 bundled Defender's Spynet policy into Block Telemetry.
# Those values lock Windows Security's "Cloud-delivered protection" and
# "Automatic sample submission" switches. Remove them only when the exact
# set that toggle wrote is present: an administrator's own Defender policy is
# never written to a user hive and is left untouched. Best effort: a failure
# here must never block setup.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$OwnedSpynetValues = [ordered]@{ SpyNetReporting = 0; SubmitSamplesConsent = 2 }
$SpynetSubPath = 'Windows Defender\Spynet'

function Get-RegistryKeyState([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path)) { return $null }
    $key = Get-Item -LiteralPath $Path
    $values = @{}
    foreach ($name in $key.GetValueNames()) {
        $values[$name] = @{ kind = $key.GetValueKind($name); value = $key.GetValue($name) }
    }
    @{ values = $values; subKeyCount = $key.SubKeyCount }
}

function Test-DwordValue($State, [string]$Name, [int]$Expected) {
    if ($null -eq $State -or -not $State.values.ContainsKey($Name)) { return $false }
    $entry = $State.values[$Name]
    return $entry.kind -eq [Microsoft.Win32.RegistryValueKind]::DWord -and [int]$entry.value -eq $Expected
}

# True only for a Spynet key holding exactly WinCommander's two values.
function Test-OwnedSpynetKey([string]$Path) {
    $state = Get-RegistryKeyState $Path
    if ($null -eq $state -or $state.subKeyCount -ne 0 -or $state.values.Count -ne $OwnedSpynetValues.Count) { return $false }
    foreach ($name in $OwnedSpynetValues.Keys) {
        if (-not (Test-DwordValue $state $name $OwnedSpynetValues[$name])) { return $false }
    }
    $true
}

# True when a domain Group Policy owns a value, or ownership cannot be read.
function Test-SpynetDomainOwned([string]$Path) {
    # The shared guard is not written for strict mode.
    Set-StrictMode -Off
    try {
        foreach ($name in $OwnedSpynetValues.Keys) { Assert-WCNotDomainPolicy -Path $Path -Name $name }
        return $false
    }
    catch { return $true }
}

function Remove-OwnedSpynetValues([string]$Path) {
    foreach ($name in $OwnedSpynetValues.Keys) {
        Remove-ItemProperty -LiteralPath $Path -Name $name -ErrorAction Stop
    }
    $state = Get-RegistryKeyState $Path
    if ($null -ne $state -and $state.values.Count -eq 0 -and $state.subKeyCount -eq 0) {
        Remove-Item -LiteralPath $Path -ErrorAction Stop
    }
}

function Invoke-DefenderCloudPolicyRepair {
    $machineSpynet = Join-Path $MachinePolicyRoot $SpynetSubPath
    if (-not (Test-OwnedSpynetKey $machineSpynet)) { return 'not-owned' }
    # Block Telemetry always wrote MRT reporting alongside Spynet.
    $mrt = Get-RegistryKeyState (Join-Path $MachinePolicyRoot 'MRT')
    if (-not (Test-DwordValue $mrt 'DontReportInfectionInformation' 1)) { return 'not-owned' }
    # Group Policy writes Defender policy only to the machine hive. The same
    # values in a user hive are the fingerprint of WinCommander's dual write.
    $userKeys = @(
        foreach ($hive in @(Get-ChildItem -LiteralPath $UserHivesRoot -ErrorAction SilentlyContinue)) {
            if ($hive.PSChildName -like '*_Classes') { continue }
            $path = Join-Path $hive.PSPath "SOFTWARE\Policies\Microsoft\$SpynetSubPath"
            # An unreadable service-account hive is simply not evidence.
            try { if (Test-OwnedSpynetKey $path) { $path } } catch {}
        }
    )
    if ($userKeys.Count -eq 0) { return 'not-owned' }
    # A domain GPO can have set the same machine values since, so the user-hive
    # fingerprint alone does not prove they are still WinCommander's.
    if (Test-SpynetDomainOwned $machineSpynet) { return 'domain-policy' }
    Remove-OwnedSpynetValues $machineSpynet
    foreach ($path in $userKeys) {
        if (-not (Test-SpynetDomainOwned $path)) { Remove-OwnedSpynetValues $path }
    }
    $after = Get-RegistryKeyState $machineSpynet
    foreach ($name in $OwnedSpynetValues.Keys) {
        if ($null -ne $after -and $after.values.ContainsKey($name)) { throw "$name is still present after removal" }
    }
    'removed'
}

try {
    # Setup extracts the guard beside this script; a source checkout has it in
    # wincmd-shared. Without it nothing is removed.
    if (-not $DomainPolicyGuard) {
        $DomainPolicyGuard = Join-Path $PSScriptRoot 'wincommander-domain-policy-guard.ps1'
        if (-not (Test-Path -LiteralPath $DomainPolicyGuard)) {
            $DomainPolicyGuard = Join-Path $PSScriptRoot '../../wincmd-shared/scripts/domain-policy-guard.ps1'
        }
    }
    . $DomainPolicyGuard
    "Defender cloud policy repair: $(Invoke-DefenderCloudPolicyRepair)"
} catch {
    Write-Warning "Defender cloud policy repair was deferred: $($_.Exception.Message)"
}

exit 0
