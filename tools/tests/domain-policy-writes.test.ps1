$ErrorActionPreference = 'Stop'
$scripts = Join-Path $PSScriptRoot '../../src-tauri/commander-free/scripts'
. (Join-Path $scripts 'core/utils.ps1')

# Callers of the Group Policy guard. Only the named functions are loaded, and
# every registry, task and policy command is replaced by an in-memory fake.
function Import-ScriptFunctions {
    param([string]$File, [string[]]$Names)
    $errors = $null
    $ast = [Management.Automation.Language.Parser]::ParseFile((Join-Path $scripts $File), [ref]$null, [ref]$errors)
    if ($errors.Count) { throw ($errors | Out-String) }
    foreach ($name in $Names) {
        $node = $ast.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name }.GetNewClosure(), $true)
        if (-not $node) { throw "Missing function $name" }
        . ([scriptblock]::Create(($node.Extent.Text -replace '^function ', 'function script:')))
    }
}
Import-ScriptFunctions 'modules/tweaks/security.ps1' @('Disable-KernelDMAProtection', 'Remove-BrowserPolicyPathIfPresent')
Import-ScriptFunctions 'modules/tweaks/server.ps1' @('Disable-PersistentRdpAnimations')
Import-ScriptFunctions 'modules/tweaks/system.ps1' @('Enable-UAC', 'Enable-RdpIncomingIdleTimeout')
Import-ScriptFunctions 'modules/privacy/telemetry.ps1' @('Set-PrivacyPolicyValuesVerified', 'Disable-RecallSnapshots')
Import-ScriptFunctions 'modules/tweaks/ai-control-common.ps1' @('Get-AIControlPackagePatterns', 'Set-AIControlRegistryEntries', 'Assert-AIControlNothingRefused')
Import-ScriptFunctions 'modules/tweaks/ai-control-maintenance.ps1' @('Get-AIControlUpdateCleanupScript')

$gpoId = 'cn={31B2F340-016D-11D2-945F-00C04FB984F9},cn=policies,cn=system,DC=corp,DC=example'
$otherSid = 'S-1-5-21-111-222-333-1001'
$script:registry = @{}
function Reset-Fixture {
    param([hashtable]$Owned = @{}, [bool]$Joined = $true, [bool]$Unreadable = $false)
    $script:fixture = @{ owned = $Owned; joined = $Joined; unreadable = $Unreadable }
    $script:registry = @{}
    $script:profileRestores = 0
    $script:WCDomainPolicyState = $null
}
function Get-CimInstance {
    [CmdletBinding()] param([string]$Namespace, [string]$ClassName, [string]$Filter, [int]$OperationTimeoutSec)
    if ($ClassName -eq 'Win32_ComputerSystem') { return [pscustomobject]@{ PartOfDomain = $script:fixture.joined } }
    if ($script:fixture.unreadable) { throw 'fixture: access denied' }
    if ($ClassName -eq 'RSOP_GPO') { return [pscustomobject]@{ id = $gpoId; name = 'Workstation Baseline' } }
    foreach ($entry in $script:fixture.owned.GetEnumerator()) {
        [pscustomobject]@{ registryKey = $entry.Value; valueName = $entry.Key; GPOID = $gpoId }
    }
}
function Get-ItemProperty {
    [CmdletBinding()] param([string]$Path, [string]$LiteralPath, [string]$Name)
    if ($Name -eq 'ProfileImagePath') { return [pscustomobject]@{ ProfileImagePath = 'C:\Users\other' } }
}
function Test-Path {
    [CmdletBinding()] param([Parameter(Position = 0)][string]$Path, [string]$LiteralPath)
    $script:registry.ContainsKey($Path + $LiteralPath)
}
function New-Item {
    [CmdletBinding()] param([string]$Path, [switch]$Force)
    # The real cmdlet with -Force empties an existing key.
    if ($script:registry.ContainsKey($Path)) { throw "fixture: existing key recreated: $Path" }
    $script:registry[$Path] = @{}
}
function Set-ItemProperty {
    [CmdletBinding()] param([string]$Path, [string]$LiteralPath, [string]$Name, $Value, [string]$Type, [switch]$Force)
    $script:registry[$Path + $LiteralPath][$Name] = $Value
}
function New-ItemProperty {
    [CmdletBinding()] param([string]$Path, [string]$LiteralPath, [string]$Name, $Value, [string]$PropertyType, [switch]$Force)
    $script:registry[$Path + $LiteralPath][$Name] = $Value
}
function Remove-ItemProperty {
    [CmdletBinding()] param([string]$Path, [string]$LiteralPath, [string]$Name, [switch]$Force)
    if ($script:registry.ContainsKey($Path + $LiteralPath)) { $script:registry[$Path + $LiteralPath].Remove($Name) }
}
function Remove-Item { [CmdletBinding()] param([string]$LiteralPath, [switch]$Recurse, [switch]$Force) if ($LiteralPath -like 'HK*') { throw 'fixture: a key delete got past the guard' } }
function Assert-IsAdmin { }
function Assert-IsServerSku { }
function Get-KernelDMAProtectionObservation { @{ actuallyActive = $null; observable = $false; firmwareCapable = $null } }
function Unregister-ScheduledTask { [CmdletBinding(SupportsShouldProcess = $true)] param([string]$TaskPath, [string]$TaskName) }
function Invoke-ForLoadedRdpUserProfiles { param($Operation) $script:profileRestores++ }
function Invoke-ForDefaultRdpUserProfile { param($Operation) $script:profileRestores++ }
function gpupdate { throw 'fixture: gpupdate must not run' }
function Save-AIControlRegistrySnapshot { param([string]$Name, [array]$Entries) }

function Assert-True([bool]$Condition, [string]$Message) { if (-not $Condition) { throw $Message } }
function Assert-Refused {
    param([scriptblock]$Action, [string]$Because)
    $message = $null
    try { & $Action | Out-Null } catch { $message = $_.Exception.Message }
    if ($message -notmatch 'Not changed: your organization') { throw "Expected a Group Policy refusal for '$Because', got: $message" }
}

# Kernel DMA, RDP animations and UAC.
$dmaKey = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\Kernel DMA Protection'
Reset-Fixture -Owned @{ DeviceEnumerationPolicy = 'SOFTWARE\Policies\Microsoft\Windows\Kernel DMA Protection' }
$script:registry[$dmaKey] = @{ DeviceEnumerationPolicy = 0 }
$result = Disable-KernelDMAProtection
Assert-True ($result.error -and $result.message -match 'Workstation Baseline') 'Kernel DMA removal must report the owning policy'
Assert-True ($script:registry[$dmaKey].ContainsKey('DeviceEnumerationPolicy')) 'An owned Kernel DMA value must stay'
Reset-Fixture -Joined $false
$script:registry[$dmaKey] = @{ DeviceEnumerationPolicy = 0 }
Assert-True ((Disable-KernelDMAProtection).status -eq 'preference_cleared' -and $script:registry[$dmaKey].Count -eq 0) 'Workgroup removal must still work'

$script:WinCommanderTaskPath = '\WinCommander\'
$script:RdpAnimationScriptPath = 'C:\fixture\rdp.ps1'
$script:RdpAnimationTaskName = 'fixture'
$script:LegacyRdpAnimationTaskName = 'fixture-legacy'
$dwmKey = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\DWM'
Reset-Fixture -Owned @{ DisallowAnimations = 'SOFTWARE\Policies\Microsoft\Windows\DWM' }
$script:registry[$dwmKey] = @{ DisallowAnimations = 1 }
$result = Disable-PersistentRdpAnimations
Assert-True ($result.error -and $script:registry[$dwmKey].DisallowAnimations -eq 1) 'An owned DWM value must stay'
Assert-True ($script:profileRestores -eq 2) 'A refusal must not skip the profile restores'

Reset-Fixture -Owned @{ EnableLUA = 'SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System' }
Assert-Refused { Enable-UAC } 'owned EnableLUA'
Assert-True ($script:registry.Count -eq 0) 'A refused UAC change must not reach the registry'
Write-Output 'PASS: Kernel DMA, DWM animations and UAC respect a domain policy'

# A change made of several values writes none of them when one is owned.
$script:RdpWinStationPath = 'HKLM:\SYSTEM\fixture'
Reset-Fixture -Owned @{ MaxConnectionTime = 'SOFTWARE\Policies\Microsoft\Windows NT\Terminal Services' }
$result = Enable-RdpIncomingIdleTimeout -Seconds 60
Assert-True ($result.error -and $script:registry.Count -eq 0) 'RDP must not be allowed without its time limits'

$Script:WC_RECALL_POLICY_KEYS = @(
    @{ Path = 'HKCU:\SOFTWARE\Policies\Microsoft\Windows\WindowsAI'; Name = 'Other'; Value = 1 },
    @{ Path = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsAI'; Name = 'DisableAIDataAnalysis'; Value = 1 }
)
Reset-Fixture -Owned @{ DisableAIDataAnalysis = 'SOFTWARE\Policies\Microsoft\Windows\WindowsAI' }
$result = Disable-RecallSnapshots
Assert-True ($result.error -and $result.message -match 'Workstation Baseline') 'The policy name must replace the generic failure'
Assert-True ($script:registry.Count -eq 0) 'A refused set must not be partly written'
Write-Output 'PASS: multi-value changes are refused whole and name the policy'

# AI registry entries: skip what is owned, change the rest, then report.
$aiKey = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsAI'
Reset-Fixture -Owned @{ DisableAIDataAnalysis = 'SOFTWARE\Policies\Microsoft\Windows\WindowsAI' }
$entries = @(
    @{ Path = $aiKey; Name = 'DisableAIDataAnalysis'; Type = 'DWord'; Disabled = 1 },
    @{ Path = $aiKey; Name = 'TurnOffSavingSnapshots'; Type = 'DWord'; Disabled = 1 }
)
Assert-Refused { Set-AIControlRegistryEntries -Snapshot 'fixture' -Entries $entries -Mode apply } 'owned AI entry'
Assert-True (-not $script:registry[$aiKey].ContainsKey('DisableAIDataAnalysis')) 'The owned AI value must not be written'
Assert-True ($script:registry[$aiKey].TurnOffSavingSnapshots -eq 1) 'The other AI value must still be written'
Write-Output 'PASS: AI policy entries skip owned values and report them'

# Deleting a browser policy key that holds an owned value.
$edgeKey = 'HKLM:\SOFTWARE\Policies\Microsoft\Edge'
Reset-Fixture -Owned @{ HomepageLocation = 'SOFTWARE\Policies\Microsoft\Edge' }
$script:registry[$edgeKey] = @{}
Assert-Refused { Remove-BrowserPolicyPathIfPresent -Path $edgeKey } 'browser policy key with an owned value'

# Every profile's hive is checked against that account, and mounted hives unload.
function Get-ChildItem { [CmdletBinding()] param([Parameter(Position = 0)][string]$Path) [pscustomobject]@{ PSChildName = $otherSid; PSPath = 'fixture' } }
Reset-Fixture -Owned @{ HidePeopleBar = 'Software\Policies\Microsoft\Windows\Explorer' }
$script:registry["Registry::HKEY_USERS\$otherSid"] = @{}
Assert-Refused { Set-AllUserExplorerDword -SubKey 'Software\Policies\Microsoft\Windows\Explorer' -Name 'HidePeopleBar' -Value 1 } 'owned value in another profile'
Assert-Refused { Set-AllUserExplorerDword -SubKey 'Software\Policies\Microsoft\Windows\Explorer' -Name 'HidePeopleBar' -Value 0 -Remove } 'removal in another profile'
Assert-True ($script:registry.Count -eq 1) 'A refused profile write must not reach the registry'
Write-Output 'PASS: browser key deletes and other profiles respect a domain policy'

# The SYSTEM scheduled task carries its own copy of the guard. Run only that
# copy and the policy writes, never the package removal above them.
$text = Get-AIControlUpdateCleanupScript
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseInput($text, [ref]$null, [ref]$errors)
if ($errors.Count) { throw ('The generated task script does not parse: ' + ($errors | Out-String)) }
$statements = @($ast.EndBlock.Statements)
$functions = @($statements | Where-Object { $_ -is [Management.Automation.Language.FunctionDefinitionAst] })
Assert-True ($functions.Count -eq 4) 'The task script must define the guard'
$writes = $statements[$statements.Count - 1]
Assert-True ($writes -is [Management.Automation.Language.ForEachStatementAst] -and $writes.Body.Extent.Text -match 'Assert-WCNotDomainPolicy') 'The policy writes must be the guarded last step'
Assert-True (([regex]::Matches($text, 'Policies\\Microsoft\\Windows\\WindowsAI')).Count -eq 1) 'No policy write may bypass the guarded loop'
$taskTail = [scriptblock]::Create((@($functions | ForEach-Object { $_.Extent.Text }) + @(
    '$ErrorActionPreference = ''SilentlyContinue''',
    '$script:WCDomainPolicyState = $null',
    "`$aiKey = '$aiKey'",
    $writes.Extent.Text)) -join "`n")
function Invoke-TaskTail { & $taskTail }

Reset-Fixture -Owned @{ DisableAIDataAnalysis = 'SOFTWARE\Policies\Microsoft\Windows\WindowsAI' }
$script:registry[$aiKey] = @{ DisableAIDataAnalysis = 0 }
Invoke-TaskTail
Assert-True ($script:registry[$aiKey].DisableAIDataAnalysis -eq 0) 'The task must leave an owned value alone'
Assert-True ($script:registry[$aiKey].TurnOffSavingSnapshots -eq 1) 'The task must still write the other value'
Reset-Fixture -Unreadable $true
Invoke-TaskTail
Assert-True ($script:registry.Count -eq 0) 'The task must write nothing when ownership cannot be read'
Reset-Fixture -Joined $false
Invoke-TaskTail
Assert-True ($script:registry[$aiKey].Count -eq 2) 'The task keeps its behaviour on a workgroup PC'
Write-Output 'PASS: the scheduled task skips values a domain policy owns'
