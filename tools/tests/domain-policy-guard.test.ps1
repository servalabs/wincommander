$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '../../src-tauri/commander-free/scripts/core/utils.ps1')

# Model Group Policy results and registry values only. No test read or write
# reaches the real registry, and an erase that gets past the guard fails loudly.
$testKey = 'HKCU:\Software\Policies\WinCommanderGuardFixture'
$rsopKey = 'Software\Policies\WinCommanderGuardFixture'
$userNamespace = 'root\rsop\user\' + ([Security.Principal.WindowsIdentity]::GetCurrent().User.Value -replace '-', '_')
$domainGpoId = 'cn={31B2F340-016D-11D2-945F-00C04FB984F9},cn=policies,cn=system,DC=corp,DC=example'

# Windows reports a missing WMI namespace as a CimException with this native
# error code (its StatusCode is a bare number that differs between hosts).
class MissingNamespaceFixture : Exception { [string]$NativeErrorCode = 'InvalidNamespace' }

$script:fakeRegistry = @{}
$script:fixture = $null
$script:policyQueries = 0
$otherSid = 'S-1-5-21-111-222-333-1001'
$otherNamespace = 'root\rsop\user\' + ($otherSid -replace '-', '_')
# Stands in for the netapi32 answer that is used only when WMI cannot say.
function Get-WCLocalJoinState { $script:localJoinQueries++; $script:fixture.local }
function Reset-Fixture {
    param($Joined = $true, $ComputerRows = @(), $UserRows = @(), [string]$Unreadable = '', [bool]$LoggingOff = $false, $Local = $null, $OtherRows = @())
    $script:fixture = @{ joined = $Joined; computer = $ComputerRows; user = $UserRows; unreadable = $Unreadable; loggingOff = $LoggingOff; local = $Local; other = $OtherRows }
    $script:localJoinQueries = 0
    $script:policyQueries = 0
    $script:WCDomainPolicyState = $null
}
function New-PolicyRow {
    param([string]$Key, [string]$ValueName, [string]$GpoId = $domainGpoId)
    [pscustomobject]@{ registryKey = $Key; valueName = $ValueName; GPOID = $GpoId; precedence = 1 }
}
function Get-CimInstance {
    [CmdletBinding()] param([string]$Namespace, [string]$ClassName, [string]$Filter, [int]$OperationTimeoutSec)
    if ($ClassName -eq 'Win32_ComputerSystem') {
        if ($script:fixture.joined -eq 'unknown') { throw 'fixture: WMI unavailable' }
        return [pscustomobject]@{ PartOfDomain = $script:fixture.joined }
    }
    $script:policyQueries++
    $scopeName = if ($Namespace -eq 'root\rsop\computer') { 'computer' } elseif ($Namespace -eq $userNamespace) { 'user' } elseif ($Namespace -eq $otherNamespace) { 'other' } else { throw "fixture: unexpected namespace $Namespace" }
    if ($script:fixture.unreadable -eq $scopeName) { throw 'fixture: access denied' }
    if ($script:fixture.unreadable -eq "$scopeName-missing") { throw [MissingNamespaceFixture]::new() }
    if ($ClassName -eq 'RSOP_GPO') {
        return @(
            [pscustomobject]@{ id = 'LocalGPO'; name = 'Local Group Policy' },
            [pscustomobject]@{ id = $domainGpoId; name = 'Workstation Baseline' }
        )
    }
    if ($Filter -ne 'precedence=1') { throw 'fixture: only winning policy rows may be read' }
    return @($script:fixture[$scopeName])
}
function Get-ItemProperty {
    [CmdletBinding()] param([string]$Path, [string]$LiteralPath, [string]$Name)
    if ($LiteralPath -eq 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\System' -and $Name -eq 'RSoPLogging' -and $script:fixture.loggingOff) {
        return [pscustomobject]@{ RSoPLogging = 0 }
    }
}
function Test-Path { [CmdletBinding()] param([string]$Path, [string]$LiteralPath) $script:fakeRegistry.ContainsKey($Path + $LiteralPath) }
function New-Item { [CmdletBinding()] param([string]$Path, [switch]$Force) $script:fakeRegistry[$Path] = @{} }
function Set-ItemProperty {
    [CmdletBinding()] param([string]$Path, [string]$LiteralPath, [string]$Name, $Value, [string]$Type, [switch]$Force)
    $script:fakeRegistry[$Path + $LiteralPath][$Name] = $Value
}
function Get-Item { [CmdletBinding()] param([string]$LiteralPath, [switch]$Force) throw 'fixture: an erase got past the guard' }
function Get-ChildItem { [CmdletBinding()] param([string]$LiteralPath) throw 'fixture: an erase got past the guard' }
function Remove-Item { [CmdletBinding()] param([string]$LiteralPath, [switch]$Recurse, [switch]$Force) throw 'fixture: an erase got past the guard' }
function Remove-ItemProperty { [CmdletBinding()] param([string]$LiteralPath, [string]$Name, [switch]$Force) throw 'fixture: an erase got past the guard' }

function Assert-Refused {
    param([scriptblock]$Action, [string]$Because, [string]$MessagePattern = 'Not changed: your organization')
    $message = $null
    try { & $Action | Out-Null } catch { $message = $_.Exception.Message }
    if ($null -eq $message) { throw "Expected a refusal: $Because" }
    if ($message -notmatch $MessagePattern) { throw "Wrong refusal for '$Because': $message" }
}
function Get-TestValue { param([string]$Name) if ($script:fakeRegistry.ContainsKey($testKey)) { $script:fakeRegistry[$testKey][$Name] } }

# A PC that is not on a domain keeps today's behaviour and pays no policy query.
Reset-Fixture -Joined $false
Set-RegistryValueSafe -Path $testKey -Name 'Plain' -Value 1
if ((Get-TestValue 'Plain') -ne 1) { throw 'A workgroup PC must still be able to write a policy value' }
if ($script:policyQueries -ne 0) { throw 'A workgroup PC must not query Group Policy results' }
Write-Output 'PASS: workgroup PC writes without a Group Policy query'

# A value that a domain GPO owns is neither written nor erased.
Reset-Fixture -UserRows @(New-PolicyRow $rsopKey 'Owned')
Assert-Refused { Set-RegistryValueSafe -Path $testKey -Name 'Owned' -Value 1 } 'write of a GPO-owned value' 'Workstation Baseline'
if ($null -ne (Get-TestValue 'Owned')) { throw 'A refused write must not reach the registry' }
Set-RegistryValueSafe -Path $testKey -Name 'NotOwned' -Value 7
if ((Get-TestValue 'NotOwned') -ne 7) { throw 'A value no GPO owns must still be written on a domain PC' }
Write-Output 'PASS: domain PC refuses a GPO-owned value and writes the rest'

Reset-Fixture -UserRows @(New-PolicyRow "$rsopKey\Child" 'Owned')
Assert-Refused { Invoke-7Erase -Path "$testKey\Child" -Type RegistryProperty -Name 'Owned' } 'erase of a GPO-owned value'
Assert-Refused { Remove-ItemSecure -Path "$testKey\Child" -Name 'Owned' -ErrorAction SilentlyContinue } 'erase with errors silenced by the caller'
Assert-Refused { Remove-ItemSecure -Path "$testKey\Child" -Name 'Owned' -ErrorAction Ignore } 'erase with errors ignored by the caller'
Assert-Refused { Invoke-7Erase -Path "$testKey\Child" -Type Registry } 'erase of a key that holds a GPO-owned value'
Assert-Refused { Invoke-7Erase -Path $testKey -Type Registry } 'erase of a parent key above a GPO-owned value'
Assert-WCNotDomainPolicy -Path "$testKey\ChildSibling" -Subtree
Write-Output 'PASS: value, key, parent-key and silenced erases are refused'

# Spellings only the registry normaliser understands must be refused too.
Reset-Fixture -UserRows @(New-PolicyRow $rsopKey 'Owned')
Assert-Refused { Invoke-7Erase -Path "HKCU:Software\Policies\WinCommanderGuardFixture" -Type RegistryProperty -Name 'Owned' } 'HKCU: with no backslash after the colon'
Assert-Refused { Invoke-7Erase -Path "HKCU:Software\Policies\WinCommanderGuardFixture" -Type Registry } 'key erase with no backslash after the colon'
Assert-Refused { Invoke-7Erase -Path "Registry::HKCU\Software\Policies\WinCommanderGuardFixture" -Type RegistryProperty -Name 'Owned' } 'Registry:: with the short HKCU root'
Assert-Refused { Remove-ItemSecure -Path "HKCU:Software\Policies\WinCommanderGuardFixture" -Name 'Owned' -ErrorAction SilentlyContinue } 'silenced erase with no backslash after the colon'
Reset-Fixture -OtherRows @(New-PolicyRow $rsopKey 'Owned')
Assert-Refused { Invoke-7Erase -Path "HKU:\$otherSid\$rsopKey" -Type RegistryProperty -Name 'Owned' } 'HKU: drive spelling of another account' 'Workstation Baseline'
Assert-Refused { Invoke-7Erase -Path "HKU:$otherSid\$rsopKey" -Type Registry } 'HKU: with no backslash after the colon' 'Workstation Baseline'
Reset-Fixture -ComputerRows @(New-PolicyRow 'SOFTWARE\Policies\Microsoft\Windows\DataCollection' 'AllowTelemetry')
Assert-Refused { Invoke-7Erase -Path 'Registry::HKLM\SOFTWARE\Policies\Microsoft\Windows\DataCollection' -Type RegistryProperty -Name 'AllowTelemetry' } 'Registry:: with the short HKLM root'
Assert-Refused { Invoke-7Erase -Path 'HKLM:SOFTWARE\Policies\Microsoft\Windows\DataCollection' -Type RegistryProperty -Name 'AllowTelemetry' } 'HKLM: with no backslash after the colon'
Write-Output 'PASS: HKU:, short-root and no-backslash spellings are refused like the canonical ones'

# A row without a value name means the GPO manages the whole key.
Reset-Fixture -UserRows @(New-PolicyRow $rsopKey '')
Assert-Refused { Set-RegistryValueSafe -Path $testKey -Name 'AnyValue' -Value 1 } 'write under a GPO-managed key'

# Local Group Policy is this PC's own policy, not the organization's.
Reset-Fixture -UserRows @(New-PolicyRow $rsopKey 'Local' 'LocalGPO')
Set-RegistryValueSafe -Path $testKey -Name 'Local' -Value 3
if ((Get-TestValue 'Local') -ne 3) { throw 'A Local Group Policy row must not block a write' }
Write-Output 'PASS: whole-key ownership refuses, Local Group Policy does not'

# Unreadable ownership on a domain PC is a refusal, never "not managed".
Reset-Fixture -Unreadable 'user'
Assert-Refused { Set-RegistryValueSafe -Path $testKey -Name 'Unknown' -Value 1 } 'unreadable policy results' 'could not read'
Reset-Fixture -LoggingOff $true
Assert-Refused { Set-RegistryValueSafe -Path $testKey -Name 'Unknown' -Value 1 } 'policy result logging turned off' 'could not read'
Reset-Fixture -Joined 'unknown' -Unreadable 'user'
Assert-Refused { Set-RegistryValueSafe -Path $testKey -Name 'Unknown' -Value 1 } 'unknown join state and unreadable results' 'could not read'
if ($null -ne (Get-TestValue 'Unknown')) { throw 'An unverified write must not reach the registry' }
Reset-Fixture -Joined 'unknown'
Set-RegistryValueSafe -Path $testKey -Name 'JoinUnknown' -Value 5
if ((Get-TestValue 'JoinUnknown') -ne 5) { throw 'Readable results with no domain owner must allow the write' }
# A user that no Group Policy has been applied to has no result namespace at all.
Reset-Fixture -Unreadable 'user-missing'
Set-RegistryValueSafe -Path $testKey -Name 'NoUserPolicy' -Value 6
if ((Get-TestValue 'NoUserPolicy') -ne 6) { throw 'A missing user result namespace means no user policy applies' }
Reset-Fixture -Unreadable 'computer-missing'
Assert-Refused { Assert-WCNotDomainPolicy -Path 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\DataCollection' -Name 'AllowTelemetry' } 'missing computer result namespace' 'could not read'
Write-Output 'PASS: unreadable ownership refuses, readable empty ownership allows'

# WMI failing does not lock a workgroup PC out: the local answer is used.
Reset-Fixture -Joined 'unknown' -Local $false -Unreadable 'user'
Set-RegistryValueSafe -Path $testKey -Name 'LocalWorkgroup' -Value 9
if ((Get-TestValue 'LocalWorkgroup') -ne 9) { throw 'A workgroup PC with broken WMI must still write' }
if ($script:policyQueries -ne 0) { throw 'A locally confirmed workgroup PC must not query Group Policy results' }
Reset-Fixture -Joined 'unknown' -Local $true -Unreadable 'user'
Assert-Refused { Set-RegistryValueSafe -Path $testKey -Name 'LocalDomain' -Value 1 } 'domain PC known only locally' 'could not read'
Reset-Fixture -Joined $false
Set-RegistryValueSafe -Path $testKey -Name 'WmiAnswered' -Value 1
if ($script:localJoinQueries -ne 0) { throw 'The local fallback must run only when WMI cannot say' }
Write-Output 'PASS: local join state is the fallback, and unknown still refuses'

# Another account's hive is checked against that account's policy results.
$otherKey = "Registry::HKEY_USERS\$otherSid\$rsopKey"
Reset-Fixture -OtherRows @(New-PolicyRow $rsopKey 'Owned')
Assert-Refused { Assert-WCNotDomainPolicy -Path $otherKey -Name 'Owned' } 'loaded hive of another account' 'Workstation Baseline'
Assert-Refused { Assert-WCNotDomainPolicy -Path "Registry::HKEY_USERS\WinCommander-$otherSid\$rsopKey" -Name 'Owned' } 'mounted hive of another account'
Assert-WCNotDomainPolicy -Path $otherKey -Name 'NotOwned'
Reset-Fixture -Unreadable 'other'
Assert-Refused { Assert-WCNotDomainPolicy -Path $otherKey -Name 'Owned' } 'unreadable results of another account' 'could not read'
Reset-Fixture -Unreadable 'other-missing'
Assert-WCNotDomainPolicy -Path $otherKey -Name 'Owned'
Reset-Fixture -Unreadable 'user'
foreach ($account in @('WinCommander-DefaultUser', 'WinCommanderDefault', '.DEFAULT', 'S-1-5-18')) {
    Assert-WCNotDomainPolicy -Path "Registry::HKEY_USERS\$account\$rsopKey" -Name 'Owned'
}
if ($script:policyQueries -ne 0) { throw 'Default and service profiles receive no domain user policy' }
Write-Output 'PASS: other accounts are checked; default and service profiles are not'

# Computer policy, both path spellings, and paths the guard does not cover.
Reset-Fixture -ComputerRows @(New-PolicyRow 'SOFTWARE\Policies\Microsoft\Windows\DataCollection' 'AllowTelemetry')
Assert-Refused { Assert-WCNotDomainPolicy -Path 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\DataCollection' -Name 'allowtelemetry' } 'HKLM drive path'
Assert-Refused { Assert-WCNotDomainPolicy -Path 'Registry::HKEY_LOCAL_MACHINE\SOFTWARE\Policies\Microsoft\Windows\DataCollection\' -Name 'AllowTelemetry' } 'provider path with a trailing slash'
Assert-WCNotDomainPolicy -Path 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\DataCollection' -Name 'DoNotShowFeedbackNotifications'
Reset-Fixture -Unreadable 'computer'
Assert-WCNotDomainPolicy -Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer' -Name 'Anything'
if ($script:policyQueries -ne 0) { throw 'A non-policy path must not query Group Policy results' }
Write-Output 'PASS: computer policy paths refuse; non-policy paths are untouched'

# Stopping background Group Policy refresh is refused on a domain PC.
. (Join-Path $PSScriptRoot '../../src-tauri/commander-free/scripts/modules/privacy/telemetry.ps1')
function Assert-IsAdmin { }
$refreshKey = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System'
foreach ($joined in @($true, 'unknown')) {
    Reset-Fixture -Joined $joined
    $result = Disable-RSoPLogging
    if (-not $result.error -or $result.message -notmatch 'on a domain') { throw "Background refresh must stay on when joined is $joined" }
    if ($script:fakeRegistry.ContainsKey($refreshKey)) { throw 'A refused change must not reach the registry' }
}
Reset-Fixture -Joined $false
$result = Disable-RSoPLogging
if ($result.error -or $script:fakeRegistry[$refreshKey]['DisableBkGndGroupPolicy'] -ne 1) { throw 'A workgroup PC keeps the existing behaviour' }
Write-Output 'PASS: background Group Policy refresh stays on for a domain PC'
