Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# Block Telemetry is a recommended Fix All item. It must change only telemetry
# settings, and its undo must remove exactly what it wrote without turning off
# a sibling toggle that shares a value. Every Windows call is mocked: no
# registry value, service, task or environment variable on this PC changes.

$repoRoot = Join-Path $PSScriptRoot '../..'
$source = Join-Path $repoRoot 'src-tauri/commander-free/scripts/modules/privacy/telemetry.ps1'
$tokens = $null; $parseErrors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile($source, [ref]$tokens, [ref]$parseErrors)
if ($parseErrors.Count) { throw 'Telemetry module contains invalid PowerShell.' }

foreach ($name in @('Disable-Telemetry', 'Enable-Telemetry', 'Test-TelemetrySharedItemOwned', 'Get-TelemetryStatus', 'Get-PrivacyPolicyReadback')) {
    $definition = $ast.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name }.GetNewClosure(), $true)
    if (-not $definition) { throw "Missing function: $name" }
    # Machine environment variables are .NET calls, so route them to the fixture.
    $text = $definition.Extent.Text.Replace('[Environment]::', '$script:fixtureEnvironment.')
    if ($text -match '\[Environment\]::') { throw "$name reaches the real environment" }
    Invoke-Expression $text
}
foreach ($name in @('WC_TELEMETRY_REGISTRY_VALUES', 'WC_TELEMETRY_SERVICE', 'WC_TELEMETRY_TASKS', 'WC_OFFICE_LOGGING_KEYS', 'WC_DIAG_ETW_LOGGERS')) {
    $definition = $ast.Find({ param($n) $n -is [Management.Automation.Language.AssignmentStatementAst] -and $n.Left.Extent.Text -eq ('$Script:' + $name) }.GetNewClosure(), $true)
    if (-not $definition) { throw "Missing list: $name" }
    Invoke-Expression $definition.Extent.Text
}

# ── Fixture ─────────────────────────────────────────────────────────────
function Reset-Fixture {
    $script:registry = @{}
    $script:environment = @{}
    $script:serviceState = @{
        DiagTrack = @{ StartType = 'Automatic'; Status = 'Running' }
        diagsvc = @{ StartType = 'Disabled'; Status = 'Stopped' }
        WerSvc = @{ StartType = 'Manual'; Status = 'Stopped' }
        dmwappushservice = @{ StartType = 'Disabled'; Status = 'Stopped' }
        WMPNetworkSvc = @{ StartType = 'Automatic'; Status = 'Running' }
        'diagnosticshub.standardcollector.service' = @{ StartType = 'Disabled'; Status = 'Stopped' }
    }
    $script:serviceCalls = [Collections.Generic.List[string]]::new()
    $script:disabledTasks = [Collections.Generic.List[string]]::new()
    $script:enabledTasks = [Collections.Generic.List[string]]::new()
    $script:writes = [Collections.Generic.List[string]]::new()
    $script:removals = [Collections.Generic.List[string]]::new()
    $script:aiControlSnapshot = $false
}
function Set-Value([string]$Path, [string]$Name, $Value) {
    if (-not $script:registry.ContainsKey($Path)) { $script:registry[$Path] = @{} }
    $script:registry[$Path][$Name] = $Value
}
function Get-Key([string]$Path, [string]$Name) { "$Path|$Name".ToLowerInvariant() }

function Assert-IsAdmin {}
function Set-RegistryValueSafe([string]$Path, [string]$Name, $Value, [string]$Type) {
    $script:writes.Add((Get-Key $Path $Name)); Set-Value $Path $Name $Value
}
function Remove-RegistryValueSafe([string]$Path, [string]$Name) {
    $script:removals.Add((Get-Key $Path $Name))
    if ($script:registry.ContainsKey($Path)) { $script:registry[$Path].Remove($Name) }
}
function Get-ItemProperty {
    [CmdletBinding()] param([string]$Path, [string]$LiteralPath, [string]$Name)
    $key = if ($LiteralPath) { $LiteralPath } else { $Path }
    if (-not $script:registry.ContainsKey($key)) {
        if ($ErrorActionPreference -eq 'Stop' -or $PSBoundParameters['ErrorAction'] -eq 'Stop') { throw [Management.Automation.ItemNotFoundException]::new('fixture: no key') }
        return $null
    }
    if ($Name -and -not $script:registry[$key].ContainsKey($Name)) { return $null }
    [pscustomobject]$script:registry[$key]
}
function Test-Path { [CmdletBinding()] param([string]$LiteralPath) $script:aiControlSnapshot -and $LiteralPath -like '*AIControl\policies-registry.json' }
function Get-Service { [CmdletBinding()] param([string]$Name)
    if (-not $script:serviceState.ContainsKey($Name)) { return $null }
    [pscustomobject]@{ Name = $Name; StartType = $script:serviceState[$Name].StartType; Status = $script:serviceState[$Name].Status }
}
function Stop-Service { [CmdletBinding()] param([string]$Name, [switch]$Force) $script:serviceCalls.Add("stop:$Name"); $script:serviceState[$Name].Status = 'Stopped' }
function Start-Service { [CmdletBinding()] param([string]$Name) $script:serviceCalls.Add("start:$Name"); $script:serviceState[$Name].Status = 'Running' }
function Set-Service { [CmdletBinding()] param([string]$Name, [string]$StartupType) $script:serviceCalls.Add("${StartupType}:$Name"); $script:serviceState[$Name].StartType = $StartupType }
function Disable-ScheduledTask { [CmdletBinding()] param([string]$TaskName) $script:disabledTasks.Add($TaskName) }
function Enable-ScheduledTask { [CmdletBinding()] param([string]$TaskName) $script:enabledTasks.Add($TaskName) }
$script:fixtureEnvironment = [pscustomobject]@{}
$script:fixtureEnvironment | Add-Member -MemberType ScriptMethod -Name SetEnvironmentVariable -Value { param($name, $value, $scope) if ($scope -ne 'Machine') { throw 'Unexpected scope' }; $script:environment[$name] = $value }
$script:fixtureEnvironment | Add-Member -MemberType ScriptMethod -Name GetEnvironmentVariable -Value { param($name, $scope) $script:environment[$name] }

function Assert-True([bool]$Condition, [string]$Message) { if (-not $Condition) { throw $Message } }
function Assert-SameSet($Actual, $Expected, [string]$Message) {
    $a = @($Actual | Sort-Object -Unique); $e = @($Expected | Sort-Object -Unique)
    $diff = @(Compare-Object $a $e)
    if ($diff.Count) { throw "$Message`n$($diff | ForEach-Object { "$($_.SideIndicator) $($_.InputObject)" } | Out-String)" }
}

# ── The exact Block Telemetry footprint (the specification) ─────────────
$expectedWrites = @(
    'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\DataCollection|AllowTelemetry',
    'HKCU:\SOFTWARE\Policies\Microsoft\Windows\DataCollection|AllowTelemetry',
    'HKLM:\SOFTWARE\Policies\Microsoft\Windows\DataCollection|AllowTelemetry',
    'HKLM:\SOFTWARE\Policies\Microsoft\Windows\DataCollection|DoNotShowFeedbackNotifications',
    'HKCU:\SOFTWARE\Policies\Microsoft\Windows\DataCollection|LimitDiagnosticLogCollection',
    'HKLM:\SOFTWARE\Policies\Microsoft\Windows\DataCollection|LimitDiagnosticLogCollection',
    'HKCU:\SOFTWARE\Policies\Microsoft\Windows\DataCollection|DisableOneSettingsDownloads',
    'HKLM:\SOFTWARE\Policies\Microsoft\Windows\DataCollection|DisableOneSettingsDownloads',
    'HKCU:\SOFTWARE\Microsoft\SQMClient\Windows|CEIPEnable',
    'HKLM:\SOFTWARE\Microsoft\SQMClient\Windows|CEIPEnable',
    'HKCU:\SOFTWARE\Microsoft\Windows\Windows Error Reporting|Disabled',
    'HKLM:\SOFTWARE\Microsoft\Windows\Windows Error Reporting|Disabled',
    'HKLM:\SOFTWARE\Microsoft\Windows\Windows Error Reporting|DontSendAdditionalData',
    'HKCU:\SOFTWARE\Policies\Microsoft\Windows\AppCompat|AITEnable',
    'HKLM:\SOFTWARE\Policies\Microsoft\Windows\AppCompat|AITEnable',
    'HKCU:\SOFTWARE\Policies\Microsoft\Windows\AppCompat|DisableInventory',
    'HKLM:\SOFTWARE\Policies\Microsoft\Windows\AppCompat|DisableInventory',
    'HKCU:\SOFTWARE\Policies\Microsoft\MRT|DontReportInfectionInformation',
    'HKLM:\SOFTWARE\Policies\Microsoft\MRT|DontReportInfectionInformation',
    'HKCU:\Software\Microsoft\Office\Common\ClientTelemetry|DisableTelemetry',
    'HKLM:\Software\Microsoft\Office\Common\ClientTelemetry|DisableTelemetry',
    'HKCU:\Software\Policies\Microsoft\Office\Common\ClientTelemetry|SendTelemetry',
    'HKLM:\Software\Policies\Microsoft\Office\Common\ClientTelemetry|SendTelemetry',
    'HKCU:\Software\Policies\Microsoft\Office\16.0\Common|QMEnable',
    'HKLM:\Software\Policies\Microsoft\Office\16.0\Common|QMEnable',
    'HKCU:\Software\Policies\Microsoft\Office\16.0\Common|UpdateReliabilityData',
    'HKLM:\Software\Policies\Microsoft\Office\16.0\Common|UpdateReliabilityData',
    'HKCU:\Software\Policies\Microsoft\Office\16.0\OSM|Enablelogging',
    'HKLM:\Software\Policies\Microsoft\Office\16.0\OSM|Enablelogging',
    'HKCU:\Software\Policies\Microsoft\Office\16.0\OSM|EnableUpload',
    'HKLM:\Software\Policies\Microsoft\Office\16.0\OSM|EnableUpload',
    'HKCU:\Software\Policies\Microsoft\Office\16.0\Common\Feedback|Enabled',
    'HKLM:\Software\Policies\Microsoft\Office\16.0\Common\Feedback|Enabled'
) | ForEach-Object { $_.ToLowerInvariant() }
$expectedTasks = @(
    '\Microsoft\Windows\Autochk\Proxy',
    '\Microsoft\Windows\Customer Experience Improvement Program\Consolidator',
    '\Microsoft\Windows\Customer Experience Improvement Program\UsbCeip',
    '\Microsoft\Windows\DiskDiagnostic\Microsoft-Windows-DiskDiagnosticDataCollector',
    '\Microsoft\Windows\Application Experience\Microsoft Compatibility Appraiser',
    '\Microsoft\Windows\Application Experience\ProgramDataUpdater',
    '\Microsoft\Windows\Windows Error Reporting\QueueReporting'
)
# Owned by other toggles or unrelated features: Block Telemetry must not write
# them, and its undo must not delete the sibling-owned ones.
$siblingOwned = @(
    'HKLM:\SOFTWARE\Policies\Microsoft\Windows\AdvertisingInfo|DisabledByGroupPolicy',
    'HKCU:\Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo|Enabled',
    'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced|Start_TrackProgs',
    'HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager|ContentDeliveryAllowed',
    'HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager|SilentInstalledAppsEnabled',
    'HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager|SystemPaneSuggestionsEnabled',
    'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Privacy|TailoredExperiencesWithDiagnosticDataEnabled',
    'HKCU:\Software\Policies\Microsoft\Windows\CloudContent|DisableTailoredExperiencesWithDiagnosticData'
) | ForEach-Object { $_.ToLowerInvariant() }

# ── Apply ───────────────────────────────────────────────────────────────
Reset-Fixture
$result = Disable-Telemetry
Assert-True ($result.status -eq 'disabled') 'Disable-Telemetry did not report success.'
Assert-SameSet $script:writes $expectedWrites 'Block Telemetry wrote a different registry set than specified.'
foreach ($forbidden in @('AdvertisingInfo', 'Start_TrackProgs', 'ContentDeliveryManager', 'CloudContent', 'TailoredExperiences', 'ControllerConnectedServicesEnabled', 'DownloadContentDisabled', 'Spynet')) {
    Assert-True (-not ($script:writes | Where-Object { $_ -like "*$($forbidden.ToLowerInvariant())*" })) "Block Telemetry wrote a value it does not own: $forbidden"
}
Assert-SameSet $script:serviceCalls @('stop:DiagTrack', 'Disabled:DiagTrack') 'Block Telemetry touched a service other than DiagTrack.'
Assert-SameSet $script:disabledTasks $expectedTasks 'Block Telemetry disabled a different task set than specified.'
Assert-True ($script:environment['POWERSHELL_TELEMETRY_OPTOUT'] -eq '1') 'PowerShell telemetry opt-out was not set.'
Assert-True ((Get-TelemetryStatus).blocked -eq $true) 'Status does not read back what Block Telemetry applied.'
Write-Output 'PASS: Block Telemetry writes exactly the specified telemetry values, one service and seven tasks'

# ── Undo with no sibling toggle on ──────────────────────────────────────
foreach ($sibling in $siblingOwned) { $path, $name = $sibling -split '\|'; Set-Value $path $name 0 }
$script:serviceCalls.Clear()
$result = Enable-Telemetry
Assert-True ($result.status -eq 'enabled') 'Enable-Telemetry did not report success.'
foreach ($write in $expectedWrites) { Assert-True ($script:removals -contains $write) "Undo left a Block Telemetry value behind: $write" }
foreach ($write in $expectedWrites) { $path, $name = $write -split '\|'; Assert-True ($null -eq (Get-ItemProperty -Path $path -Name $name)) "Value still present after undo: $write" }
foreach ($legacy in @('Spynet|SpyNetReporting', 'Spynet|SubmitSamplesConsent', 'Common\Privacy|ControllerConnectedServicesEnabled', 'Common\Privacy|DownloadContentDisabled')) {
    $leaf = $legacy.ToLowerInvariant()
    Assert-True (@($script:removals | Where-Object { $_.Contains($leaf.Split('|')[0]) -and $_.EndsWith('|' + $leaf.Split('|')[1]) }).Count -eq 2) "Undo did not remove both hives of legacy $legacy"
}
foreach ($sibling in $siblingOwned) { Assert-True ($script:removals -notcontains $sibling) "Undo deleted a value another toggle owns: $sibling" }
Assert-True ($script:serviceState.DiagTrack.StartType -eq 'Automatic' -and $script:serviceState.DiagTrack.Status -eq 'Running') 'DiagTrack was not restored.'
Assert-True ($script:serviceState.diagsvc.StartType -eq 'Manual' -and $script:serviceState.dmwappushservice.StartType -eq 'Manual') 'Legacy-disabled services were not restored to Manual.'
Assert-True ($script:serviceState.WMPNetworkSvc.StartType -eq 'Automatic' -and $script:serviceState.WerSvc.StartType -eq 'Manual') 'Undo changed a service startup type the user chose.'
Assert-True ($script:serviceState['diagnosticshub.standardcollector.service'].StartType -eq 'Disabled') 'Undo re-enabled the Diagnostics Hub the service profile owns.'
Assert-SameSet $script:enabledTasks ($expectedTasks + @('\Microsoft\Windows\Application Experience\StartupAppScan', '\Microsoft\Windows\Application Experience\PcaPatchDbTask')) 'Undo enabled a different task set.'
Assert-True ($null -eq $script:environment['POWERSHELL_TELEMETRY_OPTOUT']) 'PowerShell telemetry opt-out was not cleared.'
Assert-True ((Get-TelemetryStatus).blocked -eq $false) 'Status still reports telemetry blocked after undo.'
Write-Output 'PASS: undo removes every value it wrote plus legacy values, and leaves sibling-owned values and chosen services alone'

# ── Undo while sibling toggles that share values are on ─────────────────
Reset-Fixture
[void](Disable-Telemetry)
foreach ($key in $Script:WC_OFFICE_LOGGING_KEYS) { Set-Value $key.Path $key.Name $key.Value }
Set-Value 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\CompatTelRunner.exe' 'Debugger' 'taskkill.exe'
Set-Value 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\Windows Error Reporting' 'Disabled' 1
foreach ($logger in $Script:WC_DIAG_ETW_LOGGERS) { Set-Value "HKLM:\SYSTEM\CurrentControlSet\Control\WMI\Autologger\$logger" 'Start' 0 }
$script:environment['DOTNET_CLI_TELEMETRY_OPTOUT'] = '1'
$script:aiControlSnapshot = $true
Set-Value 'HKCU:\Software\Policies\Microsoft\Office\16.0\Common\Privacy' 'ControllerConnectedServicesEnabled' 2
[void](Enable-Telemetry)
$readback = Get-PrivacyPolicyReadback -Keys $Script:WC_OFFICE_LOGGING_KEYS
Assert-True ($readback.keysMatched -eq $readback.keysTotal) 'Undo turned off Disable Office Logging.'
Assert-True ($script:removals -contains (Get-Key 'HKCU:\Software\Policies\Microsoft\Office\16.0\OSM' 'Enablelogging')) 'Per-user OSM value must still be removed.'
foreach ($task in @('Microsoft Compatibility Appraiser', 'ProgramDataUpdater', 'QueueReporting', 'Microsoft-Windows-DiskDiagnosticDataCollector')) {
    Assert-True (-not ($script:enabledTasks | Where-Object { $_.EndsWith("\$task") })) "Undo re-enabled $task while its owning toggle is on."
}
Assert-True ($script:enabledTasks -contains '\Microsoft\Windows\Autochk\Proxy') 'Telemetry-only tasks must still be re-enabled.'
Assert-True ($script:environment['POWERSHELL_TELEMETRY_OPTOUT'] -eq '1') 'Undo cleared the opt-out the .NET telemetry toggle also sets.'
Assert-True ($null -ne (Get-ItemProperty -Path 'HKCU:\Software\Policies\Microsoft\Office\16.0\Common\Privacy' -Name 'ControllerConnectedServicesEnabled')) 'Undo deleted the Office value AI Control owns.'
Write-Output 'PASS: undo keeps values and tasks that a still-active sibling toggle shares'
