$ErrorActionPreference = 'Stop'
$source = Join-Path $PSScriptRoot '../src-tauri/commander-free/scripts/modules/privacy/telemetry.ps1'
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile($source, [ref]$null, [ref]$errors)
if ($errors.Count) { throw ($errors | Out-String) }
foreach ($name in @('Get-AdditionalPermissionUnsupportedReason', 'Get-AdditionalPermissionState', 'Get-AdditionalAppPermissions', 'Set-AdditionalAppPermission')) {
    $node = $ast.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name }.GetNewClosure(), $true)
    . ([scriptblock]::Create($node.Extent.Text))
}
$assignment = $ast.Find({ param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] -and $n.Left.Extent.Text -eq '$Script:AdditionalAppPermissions' }, $true)
. ([scriptblock]::Create($assignment.Extent.Text))
$script:root = 'SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore'
function Reset-Fixture {
    $script:values = @{}; $script:keys = @{}; $script:admin = $true
    $script:failDeny = $false; $script:failFinalize = $false; $script:ignoreRemove = $false
    $script:platform = @{ build = 26100; edition = 'Professional' }
    foreach ($capability in $Script:AdditionalAppPermissions) {
        $key = "$script:root\$capability"
        $script:keys["Machine|$key"] = $true
        $script:values["Machine|$key|Value"] = @{ value = 'Allow'; kind = 'String' }
    }
}
function Test-IsAdmin { $script:admin }
function Get-AdditionalPermissionPlatform { $script:platform }
function Assert-IsAdmin { if (-not $script:admin) { throw 'Administrator required.' } }
function Invoke-WithAdditionalPermissionMutex { param([scriptblock]$Action) & $Action }
function Get-AdditionalPermissionRegistryValue {
    param([string]$Scope,[string]$Key,[string]$Name)
    $id = "$Scope|$Key|$Name"; $found = $script:values[$id]
    if ($null -eq $found) { return @{ keyExists = [bool]$script:keys["$Scope|$Key"]; exists = $false; value = $null; kind = $null } }
    return @{ keyExists = $true; exists = $true; value = $found.value; kind = $found.kind }
}
function Set-AdditionalPermissionRegistryValue {
    param([string]$Scope,[string]$Key,[string]$Name,$Value,[string]$Kind)
    if ($script:failDeny -and $Name -eq 'Value' -and $Value -eq 'Deny') { throw 'Mock deny failure.' }
    if ($script:failFinalize -and $Name -eq 'Phase' -and $Value -eq 2) { throw 'Mock finalization failure.' }
    $script:keys["$Scope|$Key"] = $true
    $script:values["$Scope|$Key|$Name"] = @{ value = $Value; kind = $Kind }
}
function Remove-AdditionalPermissionRegistryValue {
    param([string]$Scope,[string]$Key,[string]$Name)
    if (-not $script:ignoreRemove) { $script:values.Remove("$Scope|$Key|$Name") }
}
function Expect-Failure([scriptblock]$Action) { $failed = $false; try { & $Action | Out-Null } catch { $failed = $true }; if (-not $failed) { throw 'Expected failure.' } }

foreach ($capability in $Script:AdditionalAppPermissions) {
    Reset-Fixture
    if ($capability -eq 'humanPresence') {
        Expect-Failure { Set-AdditionalAppPermission -Capability $capability -Scope User -Mode deny }
        $result = Set-AdditionalAppPermission -Capability $capability -Scope Machine -Mode deny
        if (-not $result.verified -or -not $result.permission.owned) { throw 'Machine presence deny failed.' }
        $result = Set-AdditionalAppPermission -Capability $capability -Scope Machine -Mode restore
        if (-not $result.verified -or $result.permission.value -ne 'Allow') { throw 'Machine presence restore failed.' }
        continue
    }
    $result = Set-AdditionalAppPermission -Capability $capability -Scope User -Mode deny
    if (-not $result.verified -or -not $result.permission.owned -or $result.permission.value -ne 'Deny') { throw "User deny failed: $capability" }
    $result = Set-AdditionalAppPermission -Capability $capability -Scope User -Mode restore
    if (-not $result.verified -or $result.permission.value -ne 'Unset' -or $result.permission.conflict) { throw "User restore failed: $capability" }
    if ($script:values["Machine|$script:root\$capability|Value"].value -ne 'Allow') { throw 'User change modified machine default.' }
    $result = Set-AdditionalAppPermission -Capability $capability -Scope Machine -Mode deny
    $result = Set-AdditionalAppPermission -Capability $capability -Scope Machine -Mode restore
    if (-not $result.verified -or $result.permission.value -ne 'Allow') { throw "Machine restore failed: $capability" }
}
Reset-Fixture
$script:values["Machine|$script:root\bluetooth|Value"].value = 'Prompt'
Set-AdditionalAppPermission bluetooth Machine deny | Out-Null
if ((Set-AdditionalAppPermission bluetooth Machine restore).permission.value -ne 'Prompt') { throw 'Prior Prompt was not restored.' }
Reset-Fixture
$script:admin = $false
Expect-Failure { Set-AdditionalAppPermission bluetooth Machine deny }
if (-not (Set-AdditionalAppPermission bluetooth User deny).verified) { throw 'Standard account could not change its own default.' }
Reset-Fixture
$script:values["Machine|$script:root\bluetooth|Value"].value = 'Deny'
Expect-Failure { Set-AdditionalAppPermission bluetooth Machine deny }
Expect-Failure { Set-AdditionalAppPermission bluetooth Machine restore }
Reset-Fixture
$script:values["Machine|$script:root\bluetooth|Value"] = @{ value = 2; kind = 'DWord' }
Expect-Failure { Set-AdditionalAppPermission bluetooth Machine deny }
Reset-Fixture
$script:keys.Remove("Machine|$script:root\bluetooth")
$script:values.Remove("Machine|$script:root\bluetooth|Value")
Expect-Failure { Set-AdditionalAppPermission bluetooth User deny }
Reset-Fixture
$policyKey = 'SOFTWARE\Policies\Microsoft\Windows\AppPrivacy'
$script:keys["Machine|$policyKey"] = $true
$script:values["Machine|$policyKey|LetAppsAccessHumanPresence_ForceAllowTheseApps"] = @{value = @('example'); kind = 'MultiString'}
Expect-Failure { Set-AdditionalAppPermission humanPresence Machine deny }
Reset-Fixture
$script:failDeny = $true
Expect-Failure { Set-AdditionalAppPermission bluetooth User deny }
if (-not (Get-AdditionalPermissionState bluetooth User).pending) { throw 'Interrupted pre-write backup was not identified.' }
$script:failDeny = $false
if (-not (Set-AdditionalAppPermission bluetooth User deny).verified) { throw 'Could not retry safely.' }
Reset-Fixture
$script:failDeny = $true
Expect-Failure { Set-AdditionalAppPermission humanPresence Machine deny }
$script:keys["Machine|$policyKey"] = $true
$script:values["Machine|$policyKey|LetAppsAccessHumanPresence"] = @{value=2;kind='DWord'}
if (-not (Set-AdditionalAppPermission humanPresence Machine restore).verified) { throw 'Could not cancel an unchanged pending permission.' }
if ($script:values["Machine|$script:root\humanPresence|Value"].value -ne 'Allow') { throw 'Cancel modified the original permission.' }
Reset-Fixture
$script:failFinalize = $true
Expect-Failure { Set-AdditionalAppPermission bluetooth User deny }
if (-not (Get-AdditionalPermissionState bluetooth User).conflict) { throw 'Uncertain ownership was not reported.' }
Expect-Failure { Set-AdditionalAppPermission bluetooth User restore }
Reset-Fixture
$snapshotKey = 'SOFTWARE\WinCommander\AdditionalAppPermissions\bluetooth'
$script:keys["User|$snapshotKey"] = $true
$script:values["User|$snapshotKey|HadValue"] = @{value = 0; kind = 'DWord'}
if (-not (Get-AdditionalPermissionState bluetooth User).conflict) { throw 'Incomplete backup was not reported.' }
Expect-Failure { Set-AdditionalAppPermission bluetooth User deny }
Reset-Fixture
Set-AdditionalAppPermission bluetooth Machine deny | Out-Null
$script:values["Machine|$script:root\bluetooth|Value"].value = 'Prompt'
Expect-Failure { Set-AdditionalAppPermission bluetooth Machine restore }
if ($script:values["Machine|$script:root\bluetooth|Value"].value -ne 'Prompt') { throw 'Overwrote a later change.' }
Reset-Fixture
Set-AdditionalAppPermission bluetooth User deny | Out-Null
$script:ignoreRemove = $true
Expect-Failure { Set-AdditionalAppPermission bluetooth User restore }
if (-not (Get-AdditionalPermissionState bluetooth User).owned) { throw 'Failed restoration lost its backup.' }
Reset-Fixture
Expect-Failure { Set-AdditionalAppPermission '../other' User deny }
# Category availability: presence sensing is device-wide, needs build 25000+ and Pro/Enterprise/Education/IoT.
function Assert-NoPresenceWrite { if (@($script:values.Keys | Where-Object { $_ -like '*humanPresence|*' -and $_ -notlike 'Machine|SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\humanPresence|Value' }).Count -or $script:values['Machine|' + $script:root + '\humanPresence|Value'].value -ne 'Allow') { throw 'Unsupported presence sensing was changed.' } }
foreach ($case in @(
    @{ platform = @{ build = 24999; edition = 'Professional' }; name = 'old build' },
    @{ platform = @{ build = 26100; edition = 'Core' }; name = 'Home edition' },
    @{ platform = @{ build = 26100; edition = 'CoreSingleLanguage' }; name = 'Home single language' },
    @{ platform = $null; name = 'unreadable platform' }
)) {
    Reset-Fixture
    $script:platform = $case.platform
    $state = Get-AdditionalPermissionState humanPresence Machine
    if ($state.available -or [string]::IsNullOrEmpty($state.unavailableReason)) { throw "Presence should be unavailable: $($case.name)" }
    Expect-Failure { Set-AdditionalAppPermission humanPresence Machine deny }
    Assert-NoPresenceWrite
    if (-not (Get-AdditionalPermissionState bluetooth Machine).available) { throw "Other categories must ignore the platform: $($case.name)" }
    if (-not (Set-AdditionalAppPermission bluetooth Machine deny).verified) { throw "Other category deny failed: $($case.name)" }
}
foreach ($edition in @('Professional', 'ProfessionalWorkstation', 'Enterprise', 'EnterpriseS', 'Education', 'EducationN', 'IoTEnterprise')) {
    Reset-Fixture
    $script:platform = @{ build = 25000; edition = $edition }
    if (-not (Get-AdditionalPermissionState humanPresence Machine).available) { throw "Presence should be available on $edition." }
}
Reset-Fixture
$userRow = Get-AdditionalPermissionState humanPresence User
if ($userRow.available -or -not $userRow.unavailableReason) { throw 'Device-wide presence sensing must not offer an account default.' }
$rows = (Get-AdditionalAppPermissions).permissions
if (($rows | Where-Object { $_.capability -eq 'humanPresence' -and $_.scope -eq 'Machine' }).available -ne $true) { throw 'Machine presence row was not offered.' }
if (($rows | Where-Object { $_.capability -eq 'bluetooth' -and $_.scope -eq 'User' }).available -ne $true) { throw 'Account row for another category was lost.' }
# A default WinCommander already changed stays restorable when the platform check later fails.
Reset-Fixture
Set-AdditionalAppPermission humanPresence Machine deny | Out-Null
$script:platform = $null
$state = Get-AdditionalPermissionState humanPresence Machine
if (-not $state.available -or -not $state.owned) { throw 'An owned change became unavailable.' }
if ((Set-AdditionalAppPermission humanPresence Machine restore).permission.value -ne 'Allow') { throw 'Owned change was not restorable after the platform check failed.' }
Reset-Fixture
$script:platform = @{ build = 26100; edition = 'Professional' }
$script:failDeny = $true
Expect-Failure { Set-AdditionalAppPermission humanPresence Machine deny }
$script:failDeny = $false
$script:platform = @{ build = 26100; edition = 'Core' }
if (-not (Get-AdditionalPermissionState humanPresence Machine).available) { throw 'A pending change became unavailable.' }
if (-not (Set-AdditionalAppPermission humanPresence Machine restore).verified) { throw 'Pending change was not cancellable after the platform check failed.' }
# An interrupted change stays cancellable but cannot be retried once the platform check fails (account scope and machine scope).
Reset-Fixture
$script:failDeny = $true
Expect-Failure { Set-AdditionalAppPermission humanPresence Machine deny }
$script:failDeny = $false
$script:platform = @{ build = 26100; edition = 'Core' }
Expect-Failure { Set-AdditionalAppPermission humanPresence Machine deny }
if ($script:values["Machine|$script:root\humanPresence|Value"].value -ne 'Allow') { throw 'Retry wrote a value on an unsupported platform.' }
if (-not (Set-AdditionalAppPermission humanPresence Machine restore).verified) { throw 'Pending change could not be cancelled.' }
# The real platform reader fails closed on unreadable or mistyped values.
$platformNode = $ast.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Get-AdditionalPermissionPlatform' }, $true)
. ([scriptblock]::Create($platformNode.Extent.Text.Replace('function Get-AdditionalPermissionPlatform', 'function Get-RealAdditionalPermissionPlatform')))
$versionKey = 'Machine|SOFTWARE\Microsoft\Windows NT\CurrentVersion'
foreach ($bad in @(
    @{ build = @{ value = 26100; kind = 'DWord' }; edition = @{ value = 'Professional'; kind = 'String' } },
    @{ build = @{ value = 'abc'; kind = 'String' }; edition = @{ value = 'Professional'; kind = 'String' } },
    @{ build = $null; edition = @{ value = 'Professional'; kind = 'String' } },
    @{ build = @{ value = '26100'; kind = 'String' }; edition = $null }
)) {
    Reset-Fixture
    if ($bad.build) { $script:values["$versionKey|CurrentBuildNumber"] = $bad.build }
    if ($bad.edition) { $script:values["$versionKey|EditionID"] = $bad.edition }
    if ($null -ne (Get-RealAdditionalPermissionPlatform)) { throw 'Unreadable platform values were accepted.' }
}
Reset-Fixture
$script:values["$versionKey|CurrentBuildNumber"] = @{ value = '26100'; kind = 'String' }
$script:values["$versionKey|EditionID"] = @{ value = 'Professional'; kind = 'String' }
$ok = Get-RealAdditionalPermissionPlatform
if ($ok.build -ne 26100 -or $ok.edition -ne 'Professional') { throw 'Readable platform values were not parsed.' }
Write-Output 'Additional app permission fixture tests passed.'
