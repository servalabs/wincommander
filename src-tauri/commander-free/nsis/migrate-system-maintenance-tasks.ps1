[CmdletBinding()]
param(
    # Full uninstall: remove every recognizable WinCommander task instead of
    # moving it, then remove the task folders if nothing else is left in them.
    [switch]$Uninstall
)

# Moves WinCommander's own tasks out of the 3.6.x "\System Maintenance\SM-*"
# names into the admin-only \WinCommander\ folder under names that say what
# they do. Startup routes (configure-elevated-launchers.ps1) and scheduled
# cleanups (auto-erase.ps1) migrate themselves before this runs.
#
# Best-effort only. A scheduler failure must never block setup: the app keeps
# working and the next install or app action retries.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$taskFolderPath = '\WinCommander\'
$taskFolderSddl = 'D:P(A;CI;FA;;;BA)(A;OI;0x1f019f;;;BA)(A;CI;FA;;;SY)(A;OI;0x1f019f;;;SY)(A;OICI;FR;;;AU)(A;OICIIO;FA;;;CO)'
$legacyFolderPath = '\System Maintenance\'

function Get-TaskOrNull([string]$Path, [string]$Name) {
    Get-ScheduledTask -TaskPath $Path -TaskName $Name -ErrorAction SilentlyContinue
}

function Get-SchedulerService {
    $service = New-Object -ComObject Schedule.Service
    $service.Connect()
    $service
}

function Get-TaskFolderOrNull($Service, [string]$Path) {
    try { $Service.GetFolder($Path.TrimEnd('\')) } catch { $null }
}

function Initialize-TaskFolder {
    $service = Get-SchedulerService
    $folder = Get-TaskFolderOrNull $service $taskFolderPath
    if ($null -eq $folder) { [void]$service.GetFolder('\').CreateFolder($taskFolderPath.Trim('\'), $taskFolderSddl) }
    else { $folder.SetSecurityDescriptor($taskFolderSddl, 0) }
}

function Test-ExpectedTaskAction($Task) {
    $actions = @($Task.Actions)
    if ($actions.Count -ne 1) { return $false }
    $execute = [IO.Path]::GetFileName([string]$actions[0].Execute)
    $arguments = [string]$actions[0].Arguments
    if ($execute -in @('powershell.exe', 'pwsh.exe') -and
        $arguments -match '^-NoProfile -WindowStyle Hidden -Command "Optimize-Volume -DriveLetter [A-Za-z] -ReTrim"$') { return $true }
    if ($execute -in @('cmd', 'cmd.exe') -and $arguments -match '(?i)\\VeraCrypt\\VeraCrypt\.exe /d /quit /silent /force') { return $true }
    return $execute -in @('powershell.exe', 'pwsh.exe', 'VeraCrypt.exe') -and
        ($arguments -match '(?i)WinCommander|VeraCrypt|ProgramData')
}

function Test-CleanupTaskAction($Task) {
    $actions = @($Task.Actions)
    if ($actions.Count -ne 1 -or [IO.Path]::GetFileName([string]$actions[0].Execute) -notin @('powershell.exe', 'pwsh.exe')) { return $false }
    $arguments = [string]$actions[0].Arguments
    if ($arguments -match '(?i)(?:^|\s)-File\s+"([^"]+)"\s*$') {
        return [IO.Path]::GetDirectoryName($Matches[1]) -like '*\WinCommander\auto-erase\scripts'
    }
    return $false
}

function Test-FleetMachineAgentAction($Task) {
    $actions = @($Task.Actions)
    $actions.Count -eq 1 -and [IO.Path]::GetFileName([string]$actions[0].Execute) -eq 'wincommander-pro.exe' -and
        [string]$actions[0].Arguments -eq 'fleet-machine'
}

function Get-TaskPrincipalSid($Task) {
    if ($null -eq $Task -or $null -eq $Task.Principal) { return $null }
    foreach ($name in @([string]$Task.Principal.UserId, [string]$Task.Principal.GroupId)) {
        if ([string]::IsNullOrWhiteSpace($name)) { continue }
        if ($name -match '^S-1-\d+(?:-\d+)+$') { return $name }
        try { return ([Security.Principal.NTAccount]$name).Translate([Security.Principal.SecurityIdentifier]).Value } catch { return $null }
    }
    $null
}

# 3.6.x gave \System Maintenance\ the root's user-write ACL, so a standard user
# could plant a task under our names. Ours run as SYSTEM or the Users group.
function Test-ExpectedTaskPrincipal($Task, [string]$Kind) {
    if (-not $Kind) { return $true }
    $sid = Get-TaskPrincipalSid $Task
    switch ($Kind) {
        'System' { return $sid -eq 'S-1-5-18' }
        'Users' { return $sid -eq 'S-1-5-32-545' }
        default { return $false }
    }
}

function Get-TriggerCount($Task) { @($Task.Triggers | Where-Object { $null -ne $_ }).Count }

function Remove-OwnedTask([string]$Path, [string]$Name, [scriptblock]$Owned = ${function:Test-ExpectedTaskAction}, [string]$Kind = '', [switch]$StopIfRunning) {
    $task = Get-TaskOrNull $Path $Name
    if ($null -eq $task -or -not (& $Owned $task) -or -not (Test-ExpectedTaskPrincipal $task $Kind)) { return 'skipped' }
    if ([string]$task.State -eq 'Running') {
        if (-not $StopIfRunning) { return 'running' }
        Stop-ScheduledTask -TaskPath $Path -TaskName $Name -ErrorAction Stop
    }
    Unregister-ScheduledTask -TaskPath $Path -TaskName $Name -Confirm:$false -ErrorAction Stop
    'removed'
}

function Move-OwnedTask([string]$OldPath, [string]$OldName, [string]$NewName, [string]$Description, [string]$Kind) {
    $task = Get-TaskOrNull $OldPath $OldName
    if ($null -eq $task -or -not (Test-ExpectedTaskAction $task) -or -not (Test-ExpectedTaskPrincipal $task $Kind)) { return 'skipped' }
    if ([string]$task.State -eq 'Running') { return 'running' }
    $existing = Get-TaskOrNull $taskFolderPath $NewName
    if ($existing) {
        if (-not (Test-ExpectedTaskAction $existing) -or -not (Test-ExpectedTaskPrincipal $existing $Kind)) { return 'replacement-conflict' }
        Unregister-ScheduledTask -TaskPath $OldPath -TaskName $OldName -Confirm:$false -ErrorAction Stop
        return 'removed-legacy-duplicate'
    }
    [xml]$xml = Export-ScheduledTask -TaskPath $OldPath -TaskName $OldName -ErrorAction Stop
    $namespace = $xml.DocumentElement.NamespaceURI
    $info = $xml.DocumentElement.SelectSingleNode('*[local-name()="RegistrationInfo"]')
    if ($null -eq $info) { $info = $xml.DocumentElement.PrependChild($xml.CreateElement('RegistrationInfo', $namespace)) }
    foreach ($field in @(@('Description', $Description), @('URI', ($taskFolderPath + $NewName)))) {
        $node = $info.SelectSingleNode("*[local-name()=`"$($field[0])`"]")
        if ($null -eq $node) { $node = $info.AppendChild($xml.CreateElement($field[0], $namespace)) }
        $node.InnerText = $field[1]
    }
    Initialize-TaskFolder
    Register-ScheduledTask -TaskPath $taskFolderPath -TaskName $NewName -Xml $xml.OuterXml -ErrorAction Stop | Out-Null
    # The copy must keep the account, run level, trigger count and enabled state.
    $verified = Get-TaskOrNull $taskFolderPath $NewName
    $same = $null -ne $verified -and (Test-ExpectedTaskAction $verified) -and
        (Get-TaskPrincipalSid $verified) -eq (Get-TaskPrincipalSid $task) -and
        [string]$verified.Principal.RunLevel -eq [string]$task.Principal.RunLevel -and
        (Get-TriggerCount $verified) -eq (Get-TriggerCount $task) -and
        ([string]$verified.State -eq 'Disabled') -eq ([string]$task.State -eq 'Disabled')
    if (-not $same) {
        Unregister-ScheduledTask -TaskPath $taskFolderPath -TaskName $NewName -Confirm:$false -ErrorAction SilentlyContinue
        throw "replacement verification failed for $OldName"
    }
    Unregister-ScheduledTask -TaskPath $OldPath -TaskName $OldName -Confirm:$false -ErrorAction Stop
    'migrated'
}

# One failing task must not strand the others or skip the folder cleanup.
function Invoke-TaskStep([string]$Key, [scriptblock]$Step) {
    try { $result[$Key] = & $Step }
    catch { $result[$Key] = "failed: $($_.Exception.Message)" }
}

function Remove-TaskFolderIfEmpty([string]$Path, [switch]$RestrictIfKept) {
    $service = Get-SchedulerService
    $folder = Get-TaskFolderOrNull $service $Path
    if ($null -eq $folder) { return 'absent' }
    # 1 = TASK_ENUM_HIDDEN: a hidden task still makes the folder non-empty.
    if ($folder.GetTasks(1).Count -gt 0 -or $folder.GetFolders(0).Count -gt 0) {
        # 3.6.x created this folder with the root's user-writable ACL. While
        # anything is left in it, at least stop standard users adding tasks.
        if ($RestrictIfKept) { $folder.SetSecurityDescriptor($taskFolderSddl, 0); return 'kept-not-empty-restricted' }
        return 'kept-not-empty'
    }
    $service.GetFolder('\').DeleteFolder($Path.Trim('\'), 0)
    'removed'
}

# Old location -> current name. Root names predate 3.6; SM-* names are 3.6.x.
$moves = @(
    @{ New = 'WinCommander Session Guard'; Kind = 'System'; Old = @(@('\', 'WinCommander Session Guard'), @($legacyFolderPath, 'SM-SG'))
       Description = 'WinCommander Session Guard: dismounts WinCommander vaults after the configured idle time when no one is attending the session (opt-in RDP setting).' },
    @{ New = 'WinCommander AI Update Cleanup'; Kind = 'System'; Old = @(@('\', 'WinCommander_AI_UpdateCleanup'), @($legacyFolderPath, 'SM-UC'))
       Description = 'WinCommander AI Update Cleanup: after a Windows feature update, removes the AI app packages you chose to remove in WinCommander.' },
    @{ New = 'WinCommander Shell Priority'; Kind = 'System'; Old = @(@('\', 'WinCommanderShellPriorityLogon'), @($legacyFolderPath, 'SM-SP'))
       Description = 'WinCommander Shell Priority: raises the CPU and I/O priority of the Windows desktop shell at each sign-in (WinCommander tweak).' },
    @{ New = 'WinCommander RDP Animation Effects'; Kind = 'Users'; Old = @(@('\', 'Keep RDP Animation Effects'), @($legacyFolderPath, 'SM-RA'))
       Description = 'WinCommander RDP Animation Effects: re-applies the animation settings you chose for Remote Desktop sessions at sign-in and reconnect.' }
)
# One-shot helpers: a leftover is removed, never re-registered.
$leftovers = @(@('\', 'WinCommander_BtScan_System'), @($legacyFolderPath, 'SM-BS'), @($taskFolderPath, 'WinCommander Bluetooth Scan'))

$result = [ordered]@{}
try {
    if ($Uninstall) {
        foreach ($entry in $moves) {
            foreach ($old in $entry.Old) { Invoke-TaskStep "$($old[0])$($old[1])" { Remove-OwnedTask $old[0] $old[1] -Kind $entry.Kind -StopIfRunning } }
            Invoke-TaskStep "$taskFolderPath$($entry.New)" { Remove-OwnedTask $taskFolderPath $entry.New -Kind $entry.Kind -StopIfRunning }
        }
        # An administrator installs this one separately; its program leaves with us.
        $machineAgent = 'WinCommander Fleet Machine Agent'
        Invoke-TaskStep "$taskFolderPath$machineAgent" { Remove-OwnedTask $taskFolderPath $machineAgent ${function:Test-FleetMachineAgentAction} 'System' -StopIfRunning }
    } else {
        foreach ($entry in $moves) {
            foreach ($old in $entry.Old) { Invoke-TaskStep "$($old[0])$($old[1])" { Move-OwnedTask $old[0] $old[1] $entry.New $entry.Description $entry.Kind } }
        }
    }
    foreach ($old in $leftovers) { Invoke-TaskStep "$($old[0])$($old[1])" { Remove-OwnedTask $old[0] $old[1] -Kind 'System' -StopIfRunning } }

    foreach ($path in @('\', $legacyFolderPath, $taskFolderPath)) {
        foreach ($task in @(Get-ScheduledTask -TaskPath $path -ErrorAction SilentlyContinue)) {
            $name = [string]$task.TaskName
            $key = "$path$name"
            if ($name -match '^(?:WinCommander-RdpIdleDismount-|SM-RD-|WinCommander RDP Idle Dismount )') {
                Invoke-TaskStep $key { Remove-OwnedTask $path $name -StopIfRunning:$Uninstall }
            } elseif ($name -match '^(?:WinCommander_SSDOptimize_|SM-TR-)([A-Za-z])$') {
                $drive = $Matches[1].ToUpperInvariant()
                Invoke-TaskStep $key {
                    if ($Uninstall) { Remove-OwnedTask $path $name -Kind 'System' -StopIfRunning }
                    else { Move-OwnedTask $path $name "WinCommander SSD Trim $drive" "WinCommander SSD Trim: one-time TRIM of drive $drive after secure deletion." 'System' }
                }
            } elseif ($Uninstall -and $path -eq $taskFolderPath -and $name -match '^WinCommander SSD Trim [A-Z]$') {
                Invoke-TaskStep $key { Remove-OwnedTask $path $name -Kind 'System' -StopIfRunning }
            } elseif ($Uninstall -and $path -ne '\' -and $name -match '^(?:SM-(?:S|U)-\d{2}(?:-[A-F0-9]{8})?|WinCommander Cleanup \d{2} [A-Za-z]+(?: [A-F0-9]{8})?)$') {
                # The cleanup payloads live under ProgramData\WinCommander, which
                # an uninstall removes; a left-behind task could only fail.
                Invoke-TaskStep $key { Remove-OwnedTask $path $name ${function:Test-CleanupTaskAction} }
            }
        }
    }

    Invoke-TaskStep 'folder:\System Maintenance' { Remove-TaskFolderIfEmpty $legacyFolderPath -RestrictIfKept }
    if ($Uninstall) { Invoke-TaskStep 'folder:\WinCommander' { Remove-TaskFolderIfEmpty $taskFolderPath } }
    $failed = @($result.Values | Where-Object { "$_".StartsWith('failed:') }).Count
    $summary = "WinCommander task migration: $($result | ConvertTo-Json -Compress)"
    if ($failed -gt 0) { Write-Warning "$failed task step(s) were deferred. $summary" } else { $summary }
} catch {
    Write-Warning "WinCommander task migration was deferred: $($_.Exception.Message) $($result | ConvertTo-Json -Compress)"
}

exit 0
