$ErrorActionPreference = 'Stop'
# Event log clearing, shadow copy deletion and the NTFS journal reset are not
# part of WinCommander Free. Their category ids stay recognized so schedules an
# earlier version created degrade gracefully: skipped on set, disabled on
# migration, never an error.
. (Join-Path $PSScriptRoot 'auto-erase.ps1')
function Assert-AutoEraseAdmin {}
function Invoke-AutoEraseScheduleLock { param($CategoryId,$Operation) & $Operation }
function Initialize-AutoEraseTaskFolder {}
function Resolve-AutoEraseSid { param($Value) 'S-1-5-18' }
function Assert-True($Value, [string]$Message) { if (-not $Value) { throw $Message } }

$retired = @('eventLogs', 'ntfsJournals', 'shadowCopies')

# 1. The destructive payloads are gone from the shared source.
$source = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'auto-erase.ps1') -Raw
foreach ($token in @('ClearLog', 'Win32_ShadowCopy', 'deletejournal', "'fs' + 'util'", 'Remove-CimInstance')) {
    Assert-True (-not $source.Contains($token)) "auto-erase.ps1 still contains '$token'."
}
foreach ($id in $retired) {
    Assert-True (-not $script:AutoEraseScripts.ContainsKey($id)) "$id still has an erase payload."
    Assert-True ($script:AutoEraseRetiredCategories.Contains($id)) "$id is not listed as retired."
    Assert-True ($script:AutoEraseCategoryCodes.Contains($id)) "$id lost its task code, so old tasks would not be recognized."
    Assert-True ($id -notin $script:AutoEraseSystemCategories -and $id -notin $script:AutoEraseManualOnlyCategories) "$id is still in a scheduling table."
}

# 2. The scheduler no longer advertises them, and names them as unsupported.
$support = Get-AutoEraseSupportedCategories
foreach ($id in $retired) {
    Assert-True ($id -notin @($support.schedulableCategories)) "$id is still schedulable."
    Assert-True ($id -notin @($support.categories)) "$id is still offered to auto-set."
    Assert-True ($id -in @($support.unsupportedCategories | ForEach-Object categoryId)) "$id is not reported as unsupported."
}

# 3. Setting a schedule for one is a logged skip, not an error, on every route.
foreach ($id in $retired) {
    $results = @(
        (Set-AutoEraseScheduleCore -CategoryId $id -IntervalMinutes 60),
        (Set-AutoEraseScheduleCore -CategoryId $id -IntervalMinutes 60 -ManagedByAutoSet),
        (Set-ManagedAutoEraseSchedule -CategoryId $id -IntervalMinutes 60),
        (Set-MultiUserAutoEraseSchedule -CategoryId $id -IntervalMinutes 60)
    )
    foreach ($result in $results) {
        Assert-True (-not $result.error -and $result.skipped -eq $true -and $result.status -eq 'skipped' -and $result.categoryId -eq $id) "Setting $id did not skip cleanly: $($result.message)"
        Assert-True ($result.message -match "Skipped '$id'") "The skip for $id has no log line."
    }
}

# 4. A task an earlier version created is recognized and disabled by migration.
$script:tasks = @()
$script:disabled = @()
function Get-ScheduledTask { [CmdletBinding()] param($TaskPath, $TaskName) @($script:tasks | Where-Object { (-not $TaskName) -or $_.TaskName -eq $TaskName }) }
function Disable-ScheduledTask { [CmdletBinding()] param($TaskPath, $TaskName) $script:disabled += $TaskName; ($script:tasks | Where-Object TaskName -eq $TaskName).State = 'Disabled' }
foreach ($id in $retired) {
    $code = Get-AutoEraseCategoryCode $id
    $script:tasks += [pscustomobject]@{
        TaskPath = '\WinCommander\'; TaskName = "WinCommander Cleanup $code $id"; State = 'Ready'
        Description = 'WinCommander scheduled cleanup v22 (managed)'
        Principal = [pscustomobject]@{ UserId = 'SYSTEM' }
        Actions = @([pscustomobject]@{ Execute = 'powershell.exe'; Arguments = "-NoProfile -WindowStyle Hidden -ExecutionPolicy Bypass -File `"$(Join-Path $env:ProgramData "WinCommander\auto-erase\scripts\$id.system.ps1")`"" })
        Triggers = @()
    }
}
$migration = Invoke-AutoEraseMigration
Assert-True (-not $migration.error -and $migration.status -eq 'ok') "Migration failed on retired schedules: $($migration.message)"
foreach ($id in $retired) {
    Assert-True ($id -in @($migration.disabledProtected)) "Migration did not report $id as disabled."
    Assert-True ("WinCommander Cleanup $(Get-AutoEraseCategoryCode $id) $id" -in $script:disabled) "Migration left the $id task enabled."
}
Write-Output "Passed: $($retired.Count) retired categories have no payload, are skipped on set, and are disabled on migration"
