$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
$telemetryModule = Join-Path $repoRoot 'src-tauri\commander-free\scripts\modules\privacy\telemetry.ps1'
$systemModule = Join-Path $repoRoot 'src-tauri\commander-free\scripts\modules\tweaks\system.ps1'
$tokens = $null
$parseErrors = $null
[void][System.Management.Automation.Language.Parser]::ParseFile($systemModule, [ref]$tokens, [ref]$parseErrors)
if ($parseErrors.Count -gt 0) { throw ($parseErrors | Out-String) }
. $telemetryModule

$script:mockRegistry = @{}
$script:mockTasks = @()
$script:mockSessions = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
$script:stuckSessions = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)
$script:ignoreWrites = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)

function Assert-IsAdmin {}

function Test-Path {
    [CmdletBinding()]
    param(
        [Parameter(Position = 0)][string]$Path,
        [string]$LiteralPath,
        [string]$PathType
    )
    $target = if ($LiteralPath) { $LiteralPath } else { $Path }
    $script:mockRegistry.ContainsKey($target)
}

function Set-ItemProperty {
    [CmdletBinding()]
    param(
        [string]$Path,
        [string]$LiteralPath,
        [string]$Name,
        [object]$Value,
        [string]$Type,
        [switch]$Force
    )
    $target = if ($LiteralPath) { $LiteralPath } else { $Path }
    if ($Name -eq 'Start' -and -not $script:ignoreWrites.Contains($target)) {
        $script:mockRegistry[$target].Start = [int]$Value
    }
}

function Get-ItemProperty {
    [CmdletBinding()]
    param(
        [string]$Path,
        [string]$LiteralPath,
        [string]$Name
    )
    $target = if ($LiteralPath) { $LiteralPath } else { $Path }
    if (-not $script:mockRegistry.ContainsKey($target)) { throw "Mock registry key not found: $target" }
    [pscustomobject]@{ Start = $script:mockRegistry[$target].Start }
}

function Get-ScheduledTask {
    [CmdletBinding()]
    param()
    @($script:mockTasks)
}

function Disable-ScheduledTask {
    [CmdletBinding()]
    param([string]$TaskPath, [string]$TaskName)
    $task = $script:mockTasks | Where-Object { $_.TaskPath -eq ($TaskPath + '\') -and $_.TaskName -eq $TaskName } | Select-Object -First 1
    if ($task) { $task.State = 'Disabled' }
}

function Enable-ScheduledTask {
    [CmdletBinding()]
    param([string]$TaskPath, [string]$TaskName)
    $task = $script:mockTasks | Where-Object { $_.TaskPath -eq ($TaskPath + '\') -and $_.TaskName -eq $TaskName } | Select-Object -First 1
    if ($task) { $task.State = 'Ready' }
}

function logman {
    $operation = [string]$args[0]
    $name = [string]$args[1]
    if ($operation -eq 'query' -and $name -eq '-ets') {
        foreach ($session in $script:mockSessions) { Write-Output "$session Trace Running" }
        $global:LASTEXITCODE = 0
        return
    }
    if ($operation -eq 'stop' -and $name) {
        if (-not $script:stuckSessions.Contains($name)) { [void]$script:mockSessions.Remove($name) }
        $global:LASTEXITCODE = 0
        return
    }
    $global:LASTEXITCODE = 1
}

function Reset-MockTracingState {
    $script:mockRegistry.Clear()
    $script:mockTasks = @()
    $script:mockSessions.Clear()
    $script:stuckSessions.Clear()
    $script:ignoreWrites.Clear()

    foreach ($logger in $Script:WC_DIAG_ETW_LOGGERS) {
        $path = "HKLM:\SYSTEM\CurrentControlSet\Control\WMI\Autologger\$logger"
        $script:mockRegistry[$path] = [pscustomobject]@{ Start = 1 }
    }
    foreach ($taskSpec in $Script:WC_DIAG_ETW_TASKS) {
        $script:mockTasks += [pscustomobject]@{
            TaskPath = $taskSpec.Path + '\'
            TaskName = $taskSpec.Name
            State = 'Ready'
        }
    }
}

Reset-MockTracingState
[void]$script:mockSessions.Add('SleepStudy')
[void]$script:mockSessions.Add('WdiContextLog')
$disabled = Disable-DiagnosticEventTracing
if ($disabled.error -or $disabled.status -ne 'disabled' -or -not $disabled.effectiveState.disabled) {
    throw 'The successful ETW disable path did not verify the requested off state.'
}
if ($script:mockSessions.Count -ne 0 -or @($script:mockRegistry.Values | Where-Object Start -ne 0).Count -ne 0) {
    throw 'ETW sessions or autologger registrations remained enabled after disable.'
}
if (@($script:mockTasks | Where-Object State -ne 'Disabled').Count -ne 0) {
    throw 'A diagnostic tracing scheduled task remained enabled after disable.'
}

$enabled = Enable-DiagnosticEventTracing
if ($enabled.error -or $enabled.status -ne 'enabled' -or $enabled.effectiveState.disabled) {
    throw 'The successful ETW re-enable path did not verify the requested on state.'
}
if (@($script:mockRegistry.Values | Where-Object Start -ne 1).Count -ne 0) {
    throw 'An autologger registration remained disabled after re-enable.'
}
if (@($script:mockTasks | Where-Object State -eq 'Disabled').Count -ne 0) {
    throw 'A diagnostic tracing scheduled task remained disabled after re-enable.'
}

# A service-owned session (DiagTrack recreates Diagtrack-Listener) cannot be
# stopped for good by this toggle. The durable boot configuration is applied
# and verified, so the change is confirmed and the live session is reported.
Reset-MockTracingState
[void]$script:mockSessions.Add('Diagtrack-Listener')
[void]$script:stuckSessions.Add('Diagtrack-Listener')
$serviceOwned = Disable-DiagnosticEventTracing
if ($serviceOwned.error -or $serviceOwned.status -ne 'disabled' -or -not $serviceOwned.effectiveState.disabled) {
    throw 'A session recreated by its owning service made a verified boot configuration unconfirmable.'
}
if (-not $serviceOwned.requiresReboot -or @($serviceOwned.activeSessions) -notcontains 'Diagtrack-Listener' -or $serviceOwned.note -notmatch 'Diagtrack-Listener') {
    throw 'A still-running trace session was not reported to the user.'
}
$status = Get-DiagnosticEventTracingStatus
if ($status.error -or $status.disabled -ne $true -or $status.sessionsActive -ne 1) {
    throw 'The status probe did not report disabled configuration with the live session listed separately.'
}

# A session query failure must not hide a verified configuration.
$realLogman = ${function:logman}
function logman { $global:LASTEXITCODE = 5 }
$queryFailed = Get-DiagnosticEventTracingStatus
${function:logman} = $realLogman
if ($queryFailed.error -or $queryFailed.disabled -ne $true -or -not $queryFailed.sessionQueryError) {
    throw 'A logman query failure discarded the autologger and task readback.'
}

# A registry write that does not persist is a real failure and must be named.
Reset-MockTracingState
$failedLoggerPath = 'HKLM:\SYSTEM\CurrentControlSet\Control\WMI\Autologger\WdiContextLog'
[void]$script:ignoreWrites.Add($failedLoggerPath)
$partial = Disable-DiagnosticEventTracing
if (-not $partial.error -or $partial.status -ne 'partial' -or $partial.effectiveState.disabled) {
    throw 'An unverifiable registry write was reported as a successful disable.'
}
if ($partial.errors.Count -lt 2) { throw 'The partial disable did not report the write and verification failures.' }
if ($partial.message -isnot [string] -or $partial.message -notmatch 'WdiContextLog autologger' -or $partial.message -notmatch 'Expected Start=0') {
    throw "The partial disable did not give the UI a specific reason: $($partial.message)"
}

# A scheduled task that cannot be disabled is named too.
Reset-MockTracingState
function Disable-ScheduledTask { param([string]$TaskPath, [string]$TaskName) throw 'Access is denied.' }
$taskFailed = Disable-DiagnosticEventTracing
if (-not $taskFailed.error -or $taskFailed.message -notlike '*task \Microsoft\Windows\Power Efficiency Diagnostics\AnalyzeSystem: Access is denied*') {
    throw "A task failure was not reported specifically: $($taskFailed.message)"
}

Write-Output 'Diagnostic tracing transition contract passed: successful disable/re-enable, service-owned sessions and specific partial failures were verified with mocks.'
