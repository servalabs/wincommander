# ============================================================================
# PRIVACY - TELEMETRY MODULE
# Windows telemetry and tracking controls
# ============================================================================

# Set-RegistryValueSafe moved to core/utils.ps1 so callers in
# tweaks/system.ps1, tweaks/security.ps1 and privacy/cleanup.ps1 can
# reach it. (When only the telemetry module was loaded for a command
# from one of those other modules, the lookup failed with
# "The term 'Set-RegistryValueSafe' is not recognized...".)

function Remove-RegistryValueSafe {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][string]$Name
    )
    if (Test-Path $Path) {
        Invoke-7Erase -Path $Path -Type RegistryProperty -Name $Name
    }
}

# Block Telemetry changes exactly these values; Enable-Telemetry removes each
# one. Values a dedicated toggle owns (Advertising ID, Jump Lists, Suggestions,
# Tailored Experiences, AI Control's Office connected experiences) stay out, so
# one Fix All click never changes or locks a feature its label doesn't name.
$Script:WC_TELEMETRY_REGISTRY_VALUES = @(
    # Windows diagnostic data
    @{ Path = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\DataCollection"; Name = "AllowTelemetry"; Value = 0 },
    @{ Path = "HKCU:\SOFTWARE\Policies\Microsoft\Windows\DataCollection"; Name = "AllowTelemetry"; Value = 0 },
    @{ Path = "HKLM:\SOFTWARE\Policies\Microsoft\Windows\DataCollection"; Name = "AllowTelemetry"; Value = 0 },
    @{ Path = "HKLM:\SOFTWARE\Policies\Microsoft\Windows\DataCollection"; Name = "DoNotShowFeedbackNotifications"; Value = 1 },
    @{ Path = "HKCU:\SOFTWARE\Policies\Microsoft\Windows\DataCollection"; Name = "LimitDiagnosticLogCollection"; Value = 1 },
    @{ Path = "HKLM:\SOFTWARE\Policies\Microsoft\Windows\DataCollection"; Name = "LimitDiagnosticLogCollection"; Value = 1 },
    @{ Path = "HKCU:\SOFTWARE\Policies\Microsoft\Windows\DataCollection"; Name = "DisableOneSettingsDownloads"; Value = 1 },
    @{ Path = "HKLM:\SOFTWARE\Policies\Microsoft\Windows\DataCollection"; Name = "DisableOneSettingsDownloads"; Value = 1 },
    @{ Path = "HKCU:\SOFTWARE\Microsoft\SQMClient\Windows"; Name = "CEIPEnable"; Value = 0 },
    @{ Path = "HKLM:\SOFTWARE\Microsoft\SQMClient\Windows"; Name = "CEIPEnable"; Value = 0 },
    # Error reports are not sent. These are the preference values, not the
    # policy, and the Windows Error Reporting service is left running.
    @{ Path = "HKCU:\SOFTWARE\Microsoft\Windows\Windows Error Reporting"; Name = "Disabled"; Value = 1 },
    @{ Path = "HKLM:\SOFTWARE\Microsoft\Windows\Windows Error Reporting"; Name = "Disabled"; Value = 1 },
    @{ Path = "HKLM:\SOFTWARE\Microsoft\Windows\Windows Error Reporting"; Name = "DontSendAdditionalData"; Value = 1 },
    # Application telemetry and inventory collection
    @{ Path = "HKCU:\SOFTWARE\Policies\Microsoft\Windows\AppCompat"; Name = "AITEnable"; Value = 0 },
    @{ Path = "HKLM:\SOFTWARE\Policies\Microsoft\Windows\AppCompat"; Name = "AITEnable"; Value = 0 },
    @{ Path = "HKCU:\SOFTWARE\Policies\Microsoft\Windows\AppCompat"; Name = "DisableInventory"; Value = 1 },
    @{ Path = "HKLM:\SOFTWARE\Policies\Microsoft\Windows\AppCompat"; Name = "DisableInventory"; Value = 1 },
    # MRT infection reporting. Defender's Spynet (cloud protection and sample
    # submission) policy is deliberately NOT written here: it weakens antivirus
    # protection and locks those Windows Security switches.
    @{ Path = "HKCU:\SOFTWARE\Policies\Microsoft\MRT"; Name = "DontReportInfectionInformation"; Value = 1 },
    @{ Path = "HKLM:\SOFTWARE\Policies\Microsoft\MRT"; Name = "DontReportInfectionInformation"; Value = 1 },
    # Office diagnostic data, CEIP, telemetry-agent logging and feedback. Office
    # connected experiences (Designer, Editor, Translator, online pictures and
    # templates) are not touched.
    @{ Path = "HKCU:\Software\Microsoft\Office\Common\ClientTelemetry"; Name = "DisableTelemetry"; Value = 1 },
    @{ Path = "HKLM:\Software\Microsoft\Office\Common\ClientTelemetry"; Name = "DisableTelemetry"; Value = 1 },
    @{ Path = "HKCU:\Software\Policies\Microsoft\Office\Common\ClientTelemetry"; Name = "SendTelemetry"; Value = 3 },
    @{ Path = "HKLM:\Software\Policies\Microsoft\Office\Common\ClientTelemetry"; Name = "SendTelemetry"; Value = 3 },
    @{ Path = "HKCU:\Software\Policies\Microsoft\Office\16.0\Common"; Name = "QMEnable"; Value = 0 },
    @{ Path = "HKLM:\Software\Policies\Microsoft\Office\16.0\Common"; Name = "QMEnable"; Value = 0 },
    @{ Path = "HKCU:\Software\Policies\Microsoft\Office\16.0\Common"; Name = "UpdateReliabilityData"; Value = 0 },
    @{ Path = "HKLM:\Software\Policies\Microsoft\Office\16.0\Common"; Name = "UpdateReliabilityData"; Value = 0 },
    @{ Path = "HKCU:\Software\Policies\Microsoft\Office\16.0\OSM"; Name = "Enablelogging"; Value = 0 },
    @{ Path = "HKLM:\Software\Policies\Microsoft\Office\16.0\OSM"; Name = "Enablelogging"; Value = 0 },
    @{ Path = "HKCU:\Software\Policies\Microsoft\Office\16.0\OSM"; Name = "EnableUpload"; Value = 0 },
    @{ Path = "HKLM:\Software\Policies\Microsoft\Office\16.0\OSM"; Name = "EnableUpload"; Value = 0 },
    @{ Path = "HKCU:\Software\Policies\Microsoft\Office\16.0\Common\Feedback"; Name = "Enabled"; Value = 0 },
    @{ Path = "HKLM:\Software\Policies\Microsoft\Office\16.0\Common\Feedback"; Name = "Enabled"; Value = 0 }
)

# DiagTrack uploads the diagnostic data. Troubleshooting (diagsvc), error
# reporting (WerSvc), MDM push (dmwappushservice), media sharing and Visual
# Studio diagnostics are not telemetry services and are left alone.
$Script:WC_TELEMETRY_SERVICE = 'DiagTrack'

$Script:WC_TELEMETRY_TASKS = @(
    '\Microsoft\Windows\Autochk\Proxy',
    '\Microsoft\Windows\Customer Experience Improvement Program\Consolidator',
    '\Microsoft\Windows\Customer Experience Improvement Program\UsbCeip',
    '\Microsoft\Windows\DiskDiagnostic\Microsoft-Windows-DiskDiagnosticDataCollector',
    '\Microsoft\Windows\Application Experience\Microsoft Compatibility Appraiser',
    '\Microsoft\Windows\Application Experience\ProgramDataUpdater',
    '\Microsoft\Windows\Windows Error Reporting\QueueReporting'
)

function Disable-Telemetry {
    Assert-IsAdmin
    try {
        foreach ($key in $Script:WC_TELEMETRY_REGISTRY_VALUES) {
            Set-RegistryValueSafe -Path $key.Path -Name $key.Name -Value $key.Value -Type DWord
        }

        if (Get-Service -Name $Script:WC_TELEMETRY_SERVICE -ErrorAction SilentlyContinue) {
            Stop-Service -Name $Script:WC_TELEMETRY_SERVICE -Force -ErrorAction SilentlyContinue
            Set-Service -Name $Script:WC_TELEMETRY_SERVICE -StartupType Disabled -ErrorAction SilentlyContinue
        }

        foreach ($task in $Script:WC_TELEMETRY_TASKS) {
            Disable-ScheduledTask -TaskName $task -ErrorAction SilentlyContinue | Out-Null
        }

        [Environment]::SetEnvironmentVariable('POWERSHELL_TELEMETRY_OPTOUT', '1', 'Machine')

        return @{ status = 'disabled' }
    }
    catch {
        return @{ error = $true; message = $_.Exception.Message }
    }
}

# True when another toggle that is still on wants this shared value or task
# kept, so undoing Block Telemetry never silently turns that toggle off.
function Test-TelemetrySharedItemOwned {
    param([Parameter(Mandatory = $true)][string]$Item)
    switch ($Item) {
        # Disable Office Logging writes the same machine OSM policy values.
        'OfficeOsmPolicy' {
            $readback = Get-PrivacyPolicyReadback -Keys $Script:WC_OFFICE_LOGGING_KEYS
            return ($readback.keysMatched -eq $readback.keysTotal)
        }
        # Disable-TelemetryRunner redirects CompatTelRunner.exe and disables these tasks.
        'CompatibilityTasks' {
            $ifeo = Get-ItemProperty -Path 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options\CompatTelRunner.exe' -Name 'Debugger' -ErrorAction SilentlyContinue
            return ($null -ne $ifeo)
        }
        # The Windows Error Reporting policy (Disable-ErrorReporting, Restrict
        # Internet Comms) keeps the report upload task off.
        'ErrorReportingTask' {
            $wer = Get-ItemProperty -Path 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\Windows Error Reporting' -Name 'Disabled' -ErrorAction SilentlyContinue
            return ($null -ne $wer -and $wer.Disabled -eq 1)
        }
        # Disable System Traces also disables the disk diagnostic task; its
        # autologgers (which Block Telemetry never touches) show it is on.
        'DiskDiagnosticTask' {
            $present = 0
            foreach ($logger in $Script:WC_DIAG_ETW_LOGGERS) {
                $autologger = Get-ItemProperty -Path "HKLM:\SYSTEM\CurrentControlSet\Control\WMI\Autologger\$logger" -ErrorAction SilentlyContinue
                if ($null -eq $autologger) { continue }
                $present++
                if ($null -ne $autologger.PSObject.Properties['Start'] -and [int]$autologger.Start -ne 0) { return $false }
            }
            return ($present -gt 0)
        }
        # The .NET telemetry opt-out also sets the PowerShell opt-out.
        'PowerShellOptOut' {
            return ([Environment]::GetEnvironmentVariable('DOTNET_CLI_TELEMETRY_OPTOUT', 'Machine') -eq '1')
        }
        # Windows AI Control's policy step sets the same per-user Office value
        # and restores it from its own backup.
        'OfficeConnectedExperiences' {
            return (Test-Path -LiteralPath (Join-Path $env:ProgramData 'WinCommander\AIControl\policies-registry.json'))
        }
    }
    throw "Unknown shared telemetry item: $Item"
}

function Enable-Telemetry {
    Assert-IsAdmin
    try {
        $officeOsmOwned = Test-TelemetrySharedItemOwned -Item 'OfficeOsmPolicy'
        # A value that cannot be removed must not stop the service and task
        # restore below; the leftovers are reported once everything else is done.
        $notRemoved = @()
        foreach ($r in $Script:WC_TELEMETRY_REGISTRY_VALUES) {
            if ($officeOsmOwned -and $r.Path -like 'HKLM:*\Office\16.0\OSM') { continue }
            try { Remove-RegistryValueSafe -Path $r.Path -Name $r.Name }
            catch {
                if ($_.Exception.Message -like 'Not changed:*') { throw }
                $notRemoved += "$($r.Name) ($($_.Exception.Message))"
            }
        }

        # Values versions up to 3.6.9 wrote that no other toggle writes or reads.
        # Removing them (never writing an allow value) is what unlocks Windows
        # Security and Office. Values another toggle shows as its own state
        # (Advertising ID policy, Start_TrackProgs, ContentDeliveryManager,
        # per-user Tailored Experiences) stay; that toggle shows and undoes them.
        $legacyRemovals = @(
            @{ Path = "HKCU:\SOFTWARE\Policies\Microsoft\Windows Defender\Spynet"; Name = "SpyNetReporting" },
            @{ Path = "HKLM:\SOFTWARE\Policies\Microsoft\Windows Defender\Spynet"; Name = "SpyNetReporting" },
            @{ Path = "HKCU:\SOFTWARE\Policies\Microsoft\Windows Defender\Spynet"; Name = "SubmitSamplesConsent" },
            @{ Path = "HKLM:\SOFTWARE\Policies\Microsoft\Windows Defender\Spynet"; Name = "SubmitSamplesConsent" },
            @{ Path = "HKLM:\Software\Policies\Microsoft\Office\16.0\Common\Privacy"; Name = "ControllerConnectedServicesEnabled" },
            @{ Path = "HKCU:\Software\Policies\Microsoft\Office\16.0\Common\Privacy"; Name = "DownloadContentDisabled" },
            @{ Path = "HKLM:\Software\Policies\Microsoft\Office\16.0\Common\Privacy"; Name = "DownloadContentDisabled" },
            @{ Path = "HKLM:\Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo"; Name = "Enabled" },
            @{ Path = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Privacy"; Name = "TailoredExperiencesWithDiagnosticDataEnabled" }
        )
        if (-not (Test-TelemetrySharedItemOwned -Item 'OfficeConnectedExperiences')) {
            $legacyRemovals += @{ Path = "HKCU:\Software\Policies\Microsoft\Office\16.0\Common\Privacy"; Name = "ControllerConnectedServicesEnabled" }
        }
        # A value a domain GPO now owns is the organization's, not a leftover:
        # leave it and carry on with the undo.
        foreach ($r in $legacyRemovals) {
            try { Remove-RegistryValueSafe -Path $r.Path -Name $r.Name }
            catch { if ($_.Exception.Message -notlike 'Not changed:*') { $notRemoved += "$($r.Name) ($($_.Exception.Message))" } }
        }

        if (Get-Service -Name $Script:WC_TELEMETRY_SERVICE -ErrorAction SilentlyContinue) {
            Set-Service -Name $Script:WC_TELEMETRY_SERVICE -StartupType Automatic -ErrorAction SilentlyContinue
            Start-Service -Name $Script:WC_TELEMETRY_SERVICE -ErrorAction SilentlyContinue
        }
        # Older versions also disabled these. Only a still-Disabled one goes back
        # to its Windows default, so a startup type chosen later is kept. The
        # Diagnostics Hub collector stays as it is: the Maintenance service
        # profile disables it on purpose.
        foreach ($svc in @('diagsvc', 'WerSvc', 'dmwappushservice', 'WMPNetworkSvc')) {
            $service = Get-Service -Name $svc -ErrorAction SilentlyContinue
            if ($service -and [string]$service.StartType -eq 'Disabled') {
                Set-Service -Name $svc -StartupType Manual -ErrorAction SilentlyContinue
            }
        }

        $sharedTasks = @{
            '\Microsoft\Windows\DiskDiagnostic\Microsoft-Windows-DiskDiagnosticDataCollector' = 'DiskDiagnosticTask'
            '\Microsoft\Windows\Application Experience\Microsoft Compatibility Appraiser'      = 'CompatibilityTasks'
            '\Microsoft\Windows\Application Experience\ProgramDataUpdater'                     = 'CompatibilityTasks'
            '\Microsoft\Windows\Windows Error Reporting\QueueReporting'                        = 'ErrorReportingTask'
        }
        # Older versions also disabled StartupAppScan and PcaPatchDbTask.
        $tasks = @($Script:WC_TELEMETRY_TASKS) + @(
            '\Microsoft\Windows\Application Experience\StartupAppScan',
            '\Microsoft\Windows\Application Experience\PcaPatchDbTask'
        )
        foreach ($task in $tasks) {
            if ($sharedTasks.ContainsKey($task) -and (Test-TelemetrySharedItemOwned -Item $sharedTasks[$task])) { continue }
            Enable-ScheduledTask -TaskName $task -ErrorAction SilentlyContinue | Out-Null
        }

        if (-not (Test-TelemetrySharedItemOwned -Item 'PowerShellOptOut')) {
            [Environment]::SetEnvironmentVariable('POWERSHELL_TELEMETRY_OPTOUT', $null, 'Machine')
        }

        if ($notRemoved.Count) { throw "Telemetry services and tasks are restored, but these values could not be removed: $($notRemoved -join '; ')" }
        return @{ status = 'enabled' }
    }
    catch {
        return @{ error = $true; message = $_.Exception.Message }
    }
}

function Disable-WindowsSuggestions {
    try {
        $targets = @(
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SubscribedContent-353698Enabled"; Value = 0; Type = "DWord" }, # Timeline suggestions
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SubscribedContent-338388Enabled"; Value = 0; Type = "DWord" }, # Start suggestions
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SubscribedContent-338389Enabled"; Value = 0; Type = "DWord" }, # Tips and tricks
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SubscribedContent-338393Enabled"; Value = 0; Type = "DWord" }, # Settings suggestions
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SubscribedContent-353694Enabled"; Value = 0; Type = "DWord" },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SubscribedContent-353696Enabled"; Value = 0; Type = "DWord" },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SubscribedContent-310093Enabled"; Value = 0; Type = "DWord" }, # Finish setup nag
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\UserProfileEngagement"; Name = "ScoobeSystemSettingEnabled"; Value = 0; Type = "DWord" },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SoftLandingEnabled"; Value = 0; Type = "DWord" },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SystemPaneSuggestionsEnabled"; Value = 0; Type = "DWord" }
        )
        foreach ($t in $targets) {
            Set-RegistryValueSafe -Path $t.Path -Name $t.Name -Value $t.Value -Type $t.Type
        }
        @{ status = "disabled" }
    }
    catch {
        @{ error = $true; message = $_.Exception.Message }
    }
}

function Enable-WindowsSuggestions {
    try {
        $targets = @(
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SubscribedContent-353698Enabled"; Value = 1; Type = "DWord" },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SubscribedContent-338388Enabled"; Value = 1; Type = "DWord" },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SubscribedContent-338389Enabled"; Value = 1; Type = "DWord" },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SubscribedContent-338393Enabled"; Value = 1; Type = "DWord" },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SubscribedContent-353694Enabled"; Value = 1; Type = "DWord" },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SubscribedContent-353696Enabled"; Value = 1; Type = "DWord" },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SubscribedContent-310093Enabled"; Value = 1; Type = "DWord" },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\UserProfileEngagement"; Name = "ScoobeSystemSettingEnabled"; Value = 1; Type = "DWord" },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SoftLandingEnabled"; Value = 1; Type = "DWord" },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SystemPaneSuggestionsEnabled"; Value = 1; Type = "DWord" }
        )
        foreach ($t in $targets) {
            Set-RegistryValueSafe -Path $t.Path -Name $t.Name -Value $t.Value -Type $t.Type
        }
        @{ status = "enabled" }
    }
    catch {
        @{ error = $true; message = $_.Exception.Message }
    }
}

function Get-WindowsSuggestionsStatus {
    try {
        $cdm = Get-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager" -ErrorAction SilentlyContinue
        $upe = Get-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\UserProfileEngagement" -ErrorAction SilentlyContinue

        $checks = @(
            ($cdm."SubscribedContent-353698Enabled" -eq 0),
            ($cdm."SubscribedContent-338388Enabled" -eq 0),
            ($cdm."SubscribedContent-338389Enabled" -eq 0),
            ($cdm."SubscribedContent-338393Enabled" -eq 0),
            ($cdm."SubscribedContent-353694Enabled" -eq 0),
            ($cdm."SubscribedContent-353696Enabled" -eq 0),
            ($cdm."SubscribedContent-310093Enabled" -eq 0),
            ($upe.ScoobeSystemSettingEnabled -eq 0),
            ($cdm.SoftLandingEnabled -eq 0),
            ($cdm.SystemPaneSuggestionsEnabled -eq 0)
        )
        $disabledCount = ($checks | Where-Object { $_ -eq $true } | Measure-Object).Count

        @{
            disabled = ($disabledCount -ge 6)
        }
    }
    catch {
        @{ error = $true; message = $_.Exception.Message; disabled = $false }
    }
}

function Disable-Copilot {
    try {
        $policyPath = "HKCU:\SOFTWARE\Policies\Microsoft\Windows\WindowsCopilot"
        Set-RegistryValueSafe -Path $policyPath -Name "TurnOffWindowsCopilot" -Value 1 -Type DWord

        $removed = $false
        $app = Get-AppxPackage -Name "Microsoft.Copilot" -ErrorAction SilentlyContinue
        if ($app) {
            Remove-AppxPackage -Package $app.PackageFullName -ErrorAction SilentlyContinue
            $removed = $true
        }

        return @{ status = "disabled"; appRemoved = $removed }
    }
    catch {
        return @{ error = $true; message = $_.Exception.Message }
    }
}

function Enable-Copilot {
    try {
        Remove-RegistryValueSafe -Path "HKCU:\SOFTWARE\Policies\Microsoft\Windows\WindowsCopilot" -Name "TurnOffWindowsCopilot"
        return @{ status = "enabled" }
    }
    catch {
        return @{ error = $true; message = $_.Exception.Message }
    }
}

# GUIDs Windows uses to identify camera & microphone at the DeviceAccess
# layer. The CapabilityAccessManager actually reads `DeviceAccess\Global\
# {GUID}\Value` BEFORE consulting ConsentStore — that's the real master
# switch the Settings UI flips. Writing only ConsentStore left this at
# "Allow" on a lot of devices, which is why the toggle "worked on some
# PCs and not others" — driver-version-dependent fallback behavior.
$Script:DeviceAccessGuids = @{
    'webcam'     = '{E5323777-F976-4f5b-9B55-B94699C46E44}'
    'microphone' = '{2EEF81BE-33FA-4800-9670-1CD474972C3F}'
    'location'   = '{BFA794E4-F964-4FDB-90F6-51056BFE4B44}'
}

# AppPrivacy GP values used by the policy layer above ConsentStore.
# 0 = user in control, 1 = force allow, 2 = force deny. Force Deny here
# overrides any per-app permission grant — closes the MDM/Intune bypass
# loophole and the "browser ignores ConsentStore" path on Win10 pre-2004.
$Script:AppPrivacyValueNames = @{
    'webcam'     = 'LetAppsAccessCamera'
    'microphone' = 'LetAppsAccessMicrophone'
    'location'   = 'LetAppsAccessLocation'
    'appDiagnostics' = 'LetAppsGetDiagnosticInfo'
    'contacts' = 'LetAppsAccessContacts'
    'appointments' = 'LetAppsAccessCalendar'
    'phoneCall' = 'LetAppsAccessPhone'
    'phoneCallHistory' = 'LetAppsAccessCallHistory'
    'chat' = 'LetAppsAccessMessaging'
    'email' = 'LetAppsAccessEmail'
    'radios' = 'LetAppsAccessRadios'
    'userNotificationListener' = 'LetAppsAccessNotifications'
    'gazeInput' = 'LetAppsAccessGazeInput'
    'userAccountInformation' = 'LetAppsAccessAccountInfo'
    'bluetoothSync' = 'LetAppsSyncWithDevices'
}

# Additional capability defaults are kept separate from per-app consent. A
# snapshot is written before a change, so restoring never invents an Allow.
$Script:AdditionalAppPermissions = @('humanPresence', 'passkeys', 'bluetooth', 'humanInterfaceDevice', 'passkeysEnumeration', 'sensors.custom', 'serialCommunication', 'usb', 'wifiData', 'wiFiDirect')

function Get-AdditionalPermissionRegistryValue {
    param([string]$Scope, [string]$Key, [string]$Name)
    $hive = if ($Scope -eq 'Machine') { 'LocalMachine' } else { 'CurrentUser' }
    $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey($hive, 'Registry64')
    try {
        $sub = $base.OpenSubKey($Key, $false)
        if ($null -eq $sub) { return @{ keyExists = $false; exists = $false; value = $null; kind = $null } }
        try {
            if ($Name -notin $sub.GetValueNames()) { return @{ keyExists = $true; exists = $false; value = $null; kind = $null } }
            return @{ keyExists = $true; exists = $true; value = $sub.GetValue($Name, $null, 'DoNotExpandEnvironmentNames'); kind = [string]$sub.GetValueKind($Name) }
        } finally { $sub.Dispose() }
    } finally { $base.Dispose() }
}

function Set-AdditionalPermissionRegistryValue {
    param([string]$Scope, [string]$Key, [string]$Name, $Value, [string]$Kind)
    $hive = if ($Scope -eq 'Machine') { 'LocalMachine' } else { 'CurrentUser' }
    $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey($hive, 'Registry64')
    try {
        $sub = $base.CreateSubKey($Key, $true)
        if ($null -eq $sub) { throw 'Windows denied the permission write.' }
        try { $sub.SetValue($Name, $Value, $Kind); $sub.Flush() } finally { $sub.Dispose() }
    } finally { $base.Dispose() }
}

function Remove-AdditionalPermissionRegistryValue {
    param([string]$Scope, [string]$Key, [string]$Name)
    $hive = if ($Scope -eq 'Machine') { 'LocalMachine' } else { 'CurrentUser' }
    $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey($hive, 'Registry64')
    try {
        $sub = $base.OpenSubKey($Key, $true)
        if ($null -ne $sub) { try { $sub.DeleteValue($Name, $false); $sub.Flush() } finally { $sub.Dispose() } }
    } finally { $base.Dispose() }
}

function Invoke-WithAdditionalPermissionMutex {
    param([scriptblock]$Action)
    $mutex = [Threading.Mutex]::new($false, 'Global\WinCommander_AdditionalAppPermissions')
    $acquired = $false
    try {
        try { $acquired = $mutex.WaitOne(15000) } catch [Threading.AbandonedMutexException] { $acquired = $true }
        if (-not $acquired) { throw 'Timed out waiting for the permission lock.' }
        & $Action
    } finally { if ($acquired) { $mutex.ReleaseMutex() }; $mutex.Dispose() }
}

# Presence sensing is a device-wide setting that Microsoft documents for Windows
# 11 builds 10.0.25000 and later on Pro, Enterprise, Education and IoT Enterprise.
# Returns $null when the build or edition cannot be read, which counts as unsupported.
function Get-AdditionalPermissionPlatform {
    try {
        $build = Get-AdditionalPermissionRegistryValue 'Machine' 'SOFTWARE\Microsoft\Windows NT\CurrentVersion' 'CurrentBuildNumber'
        $edition = Get-AdditionalPermissionRegistryValue 'Machine' 'SOFTWARE\Microsoft\Windows NT\CurrentVersion' 'EditionID'
        if (-not $build.exists -or $build.kind -ne 'String' -or -not $edition.exists -or $edition.kind -ne 'String') { return $null }
        $number = 0
        if (-not [int]::TryParse([string]$build.value, [ref]$number)) { return $null }
        return @{ build = $number; edition = [string]$edition.value }
    } catch { return $null }
}

# Returns '' when the category can be changed in this scope, otherwise a short reason.
function Get-AdditionalPermissionUnsupportedReason {
    param([string]$Capability, [string]$Scope)
    if ($Capability -ne 'humanPresence') { return '' }
    if ($Scope -ne 'Machine') { return 'Presence sensing is a setting for this PC, not for one account.' }
    $platform = Get-AdditionalPermissionPlatform
    if ($null -eq $platform) { return 'Windows did not report its version or edition, so presence sensing cannot be confirmed.' }
    if ($platform.build -lt 25000) { return 'Presence sensing needs a newer Windows 11 build.' }
    if ($platform.edition -notmatch '^(Professional|Enterprise|Education|IoTEnterprise)') { return 'Presence sensing control is not offered on this Windows edition.' }
    return ''
}
function Get-AdditionalPermissionState {
    param([string]$Capability, [string]$Scope)
    $key = "SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\$Capability"
    $snapshot = "SOFTWARE\WinCommander\AdditionalAppPermissions\$Capability"
    $machine = Get-AdditionalPermissionRegistryValue 'Machine' $key 'Value'
    $user = Get-AdditionalPermissionRegistryValue 'User' $key 'Value'
    $current = if ($Scope -eq 'Machine') { $machine } else { $user }
    $phase = Get-AdditionalPermissionRegistryValue $Scope $snapshot 'Phase'
    $previous = Get-AdditionalPermissionRegistryValue $Scope $snapshot 'PreviousValue'
    $hadValue = Get-AdditionalPermissionRegistryValue $Scope $snapshot 'HadValue'
    $validSnapshot = $phase.exists -and $phase.kind -eq 'DWord' -and $phase.value -in @(1, 2) -and $hadValue.exists -and $hadValue.kind -eq 'DWord' -and $hadValue.value -in @(0, 1) -and (($hadValue.value -eq 0 -and -not $previous.exists) -or ($hadValue.value -eq 1 -and $previous.exists -and $previous.kind -eq 'String' -and $previous.value -cin @('Allow', 'Deny', 'Prompt')))
    $owned = $validSnapshot -and $phase.value -eq 2
    $pending = $validSnapshot -and $phase.value -eq 1
    $snapshotPresent = $phase.exists -or $previous.exists -or $hadValue.exists
    $pendingChanged = $pending -and (($hadValue.value -eq 0 -and $current.exists) -or ($hadValue.value -eq 1 -and (-not $current.exists -or $current.kind -ne 'String' -or $current.value -cne $previous.value)))
    $conflict = ($snapshotPresent -and -not $validSnapshot) -or ($owned -and (-not $current.exists -or $current.kind -ne 'String' -or $current.value -cne 'Deny')) -or $pendingChanged
    $unsupported = Get-AdditionalPermissionUnsupportedReason $Capability $Scope
    $managed = $false
    if ($Capability -eq 'humanPresence') {
        foreach ($policyScope in @('Machine', 'User')) {
            foreach ($suffix in @('', '_ForceAllowTheseApps', '_ForceDenyTheseApps', '_UserInControlOfTheseApps')) {
                $policy = Get-AdditionalPermissionRegistryValue $policyScope 'SOFTWARE\Policies\Microsoft\Windows\AppPrivacy' ('LetAppsAccessHumanPresence' + $suffix)
                if ($policy.exists) { $managed = $true }
            }
        }
    }
    return @{
        capability = $Capability; scope = $Scope
        available = [bool](($owned -or $pending) -or (($machine.keyExists -or $user.keyExists) -and -not $unsupported))
        unavailableReason = if ($owned -or $pending) { '' } elseif ($unsupported) { $unsupported } elseif (-not ($machine.keyExists -or $user.keyExists)) { 'Windows has not exposed this permission on this PC.' } else { '' }
        value = if (-not $current.exists) { 'Unset' } elseif ($current.kind -eq 'String' -and $current.value -cin @('Allow', 'Deny', 'Prompt')) { [string]$current.value } else { 'Unknown' }
        owned = [bool]$owned; pending = [bool]$pending; conflict = [bool]$conflict; managed = [bool]$managed
        previousPresent = if ($validSnapshot) { [bool]($hadValue.value -eq 1) } else { $null }
        previousValue = if ($validSnapshot -and $hadValue.value -eq 1) { [string]$previous.value } else { $null }
    }
}

function Get-AdditionalAppPermissions {
    return Invoke-WithAdditionalPermissionMutex {
        $rows = @(
            foreach ($capability in $Script:AdditionalAppPermissions) {
                foreach ($scope in @('User', 'Machine')) { Get-AdditionalPermissionState $capability $scope }
            }
        )
        @{ isAdmin = [bool](Test-IsAdmin); permissions = $rows }
    }
}

function Set-AdditionalAppPermission {
    param(
        [Parameter(Mandatory = $true)][ValidateSet('humanPresence', 'passkeys', 'bluetooth', 'humanInterfaceDevice', 'passkeysEnumeration', 'sensors.custom', 'serialCommunication', 'usb', 'wifiData', 'wiFiDirect')][string]$Capability,
        [Parameter(Mandatory = $true)][ValidateSet('User', 'Machine')][string]$Scope,
        [Parameter(Mandatory = $true)][ValidateSet('deny', 'restore')][string]$Mode
    )
    if ($Scope -eq 'Machine') { Assert-IsAdmin }
    return Invoke-WithAdditionalPermissionMutex {
        $key = "SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\$Capability"
        $snapshot = "SOFTWARE\WinCommander\AdditionalAppPermissions\$Capability"
        $state = Get-AdditionalPermissionState $Capability $Scope
        if ($state.conflict) { throw 'The setting or its backup changed outside WinCommander. No setting was changed.' }
        if ($state.managed -and -not ($Mode -eq 'restore' -and $state.pending)) { throw 'An administrator policy controls this permission. No setting was changed.' }
        if ($Mode -eq 'deny') {
            $unsupported = Get-AdditionalPermissionUnsupportedReason $Capability $Scope
            if ($unsupported) { throw ($unsupported + ' No setting was changed. An interrupted earlier change can still be cancelled.') }
            if (-not $state.available) { throw ($(if ($state.unavailableReason) { $state.unavailableReason } else { 'Windows has not exposed this permission on this PC.' }) + ' No setting was changed.') }
            if ($state.value -eq 'Unknown') { throw 'Windows returned an unsupported permission value.' }
            if ($state.value -eq 'Deny' -and -not $state.owned) { throw 'This default was already blocked outside WinCommander.' }
            if (-not $state.owned -and -not $state.pending) {
                Set-AdditionalPermissionRegistryValue $Scope $snapshot 'HadValue' ([int]($state.value -ne 'Unset')) 'DWord'
                if ($state.value -ne 'Unset') { Set-AdditionalPermissionRegistryValue $Scope $snapshot 'PreviousValue' $state.value 'String' }
                Set-AdditionalPermissionRegistryValue $Scope $snapshot 'Phase' 1 'DWord'
                $state = Get-AdditionalPermissionState $Capability $Scope
                if (-not $state.pending -or $state.conflict) { throw 'Windows could not confirm the permission backup.' }
            }
            if (-not $state.owned) {
                Set-AdditionalPermissionRegistryValue $Scope $key 'Value' 'Deny' 'String'
                $written = Get-AdditionalPermissionRegistryValue $Scope $key 'Value'
                if (-not $written.exists -or $written.kind -ne 'String' -or $written.value -cne 'Deny') { throw 'Windows could not verify the permission write.' }
                Set-AdditionalPermissionRegistryValue $Scope $snapshot 'Phase' 2 'DWord'
            }
            $result = Get-AdditionalPermissionState $Capability $Scope
            if (-not $result.owned -or $result.value -ne 'Deny' -or $result.conflict) { throw 'Windows could not verify this permission change.' }
        } else {
            if (-not ($state.owned -or $state.pending)) { throw 'WinCommander has no change to restore.' }
            if ($state.owned) {
                if ($state.previousPresent) { Set-AdditionalPermissionRegistryValue $Scope $key 'Value' $state.previousValue 'String' }
                else { Remove-AdditionalPermissionRegistryValue $Scope $key 'Value' }
            }
            $restored = Get-AdditionalPermissionRegistryValue $Scope $key 'Value'
            if (($state.previousPresent -and (-not $restored.exists -or $restored.kind -ne 'String' -or $restored.value -cne $state.previousValue)) -or (-not $state.previousPresent -and $restored.exists)) { throw 'Windows could not verify restoration.' }
            foreach ($name in @('Phase', 'HadValue', 'PreviousValue')) { Remove-AdditionalPermissionRegistryValue $Scope $snapshot $name }
            $result = Get-AdditionalPermissionState $Capability $Scope
            if ($result.owned -or $result.pending -or $result.conflict) { throw 'The permission was restored, but its backup could not be cleared.' }
        }
        @{ status = 'updated'; verified = $true; permission = $result }
    }
}

function Get-CapabilityRegistryValue {
    param([string]$Path, [string]$Name = 'Value')
    try { $properties = Get-ItemProperty -LiteralPath $Path -ErrorAction Stop }
    catch [System.Management.Automation.ItemNotFoundException] { return $null }
    $property = $properties.PSObject.Properties[$Name]
    if ($null -ne $property) { return $property.Value }
    return $null
}

function Set-CurrentUserCapabilityAccess {
    param([ValidateSet('webcam', 'microphone', 'location', 'contacts', 'appointments', 'phoneCall', 'phoneCallHistory', 'chat', 'email', 'radios', 'userNotificationListener', 'documentsLibrary', 'picturesLibrary', 'videosLibrary', 'broadFileSystemAccess', 'gazeInput', 'appDiagnostics', 'userAccountInformation', 'bluetoothSync')][string]$Capability, [ValidateSet('Allow', 'Deny')][string]$Access)
    try {
        # Standard users change only their own consent, never machine policy or services.
        if ($Script:AppPrivacyValueNames.ContainsKey($Capability)) {
            $name = $Script:AppPrivacyValueNames[$Capability]
            foreach ($hive in @('HKLM:', 'HKCU:')) {
                $policy = Get-CapabilityRegistryValue -Path "$hive\SOFTWARE\Policies\Microsoft\Windows\AppPrivacy" -Name $name
                if ($policy -in @(1, 2)) { throw 'Managed policy controls this permission.' }
                foreach ($suffix in @('_ForceAllowTheseApps', '_ForceDenyTheseApps')) {
                    $exceptions = Get-CapabilityRegistryValue -Path "$hive\SOFTWARE\Policies\Microsoft\Windows\AppPrivacy" -Name ($name + $suffix)
                    if (@($exceptions | Where-Object { -not [string]::IsNullOrWhiteSpace($_) }).Count) { throw 'Managed app exceptions control this permission.' }
                }
            }
        }
        if ($Access -eq 'Allow') {
            $machineConsent = Get-CapabilityRegistryValue -Path "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\$Capability"
            if ($machineConsent -eq 'Deny') { throw 'Machine consent blocks this permission.' }
            if ($Script:DeviceAccessGuids.ContainsKey($Capability)) {
                $device = Get-CapabilityRegistryValue -Path "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\DeviceAccess\Global\$($Script:DeviceAccessGuids[$Capability])"
                if ($device -eq 'Deny') { throw 'Device permission is blocked.' }
            }
            if ($Capability -eq 'webcam') {
                foreach ($hive in @('HKLM:', 'HKCU:')) {
                    $camera = Get-CapabilityRegistryValue -Path "$hive\SOFTWARE\Policies\Microsoft\Camera" -Name 'AllowCamera'
                    if ($null -ne $camera -and $camera -eq 0) { throw 'Camera policy blocks access.' }
                }
            }
        }
        $root = "HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\$Capability"
        $paths = @($root)
        if (Test-Path -LiteralPath $root -ErrorAction Stop) {
            $paths += @(Get-ChildItem -LiteralPath $root -Recurse -ErrorAction Stop | ForEach-Object { $_.PSPath })
        }
        if ($Capability -in @('webcam', 'microphone')) { $paths += "$root\NonPackaged" }
        $paths = @($paths | Select-Object -Unique)
        foreach ($path in $paths) {
            if (-not (Test-Path -LiteralPath $path -ErrorAction Stop)) { New-Item -Path $path -Force -ErrorAction Stop | Out-Null }
            Set-ItemProperty -LiteralPath $path -Name Value -Value $Access -Type String -Force -ErrorAction Stop
        }
        foreach ($path in $paths) {
            if ((Get-CapabilityRegistryValue -Path $path) -cne $Access) { throw 'Consent readback did not match.' }
        }
        $effective = Get-AppCapabilityAccessStatus -Capability $Capability
        if ($effective.error -or $effective.value -ne $Access) { throw 'Effective access did not match.' }
        @{ status = 'updated'; capability = $Capability; value = $Access; scope = 'user'; verified = $true; entriesTouched = $paths.Count }
    } catch {
        @{ error = $true; verified = $false; message = 'Windows could not confirm this account permission. An administrator policy may control it, or Windows denied the change. No machine policy was changed.' }
    }
}

function Set-AppCapabilityAccess {
    param(
        [Parameter(Mandatory = $true)][ValidateSet('webcam', 'microphone', 'location', 'contacts', 'appointments', 'phoneCall', 'phoneCallHistory', 'chat', 'email', 'radios', 'userNotificationListener', 'documentsLibrary', 'picturesLibrary', 'videosLibrary', 'broadFileSystemAccess', 'gazeInput', 'appDiagnostics', 'userAccountInformation', 'bluetoothSync')][string]$Capability,
        [Parameter(Mandatory = $true)][ValidateSet("Allow", "Deny")][string]$Access
    )

    # FOUR enforcement layers — Windows resolves access in this order:
    #
    #   1. AppPrivacy GP policy   (HKLM\...\Policies\...\AppPrivacy)
    #      Force Deny (2) or Force Allow (1) overrides everything else.
    #      Mandatory when MDM/Intune is involved.
    #
    #   2. DeviceAccess\Global\{GUID}\Value
    #      The master switch the Settings UI actually toggles.
    #      Windows 24H2 writes this atomically with ConsentStore; older
    #      builds left it alone, which is why our ConsentStore-only
    #      writes worked on some boxes and not others.
    #
    #   3. ConsentStore\<cap>\Value + NonPackaged\Value + per-pkg\Value
    #      The per-app permission tree. Required for the Settings UI
    #      to reflect the change and for UWP apps that consult it.
    #
    #   4. PnP device disable (optional, kernel-level — handled by a
    #      separate `Set-CapabilityHardwareDisable` toggle if the user
    #      wants the nuclear option).
    if (-not (Test-IsAdmin)) { return Set-CurrentUserCapabilityAccess -Capability $Capability -Access $Access }
    Assert-IsAdmin
    try {
        $touched = 0
        $isDeny = ($Access -eq 'Deny')
        # Set when Group Policy holds a value against the requested access.
        $refused = $null

        # ── Layer 0: Capability-specific OS policy (HKCU + HKLM) ──
        # Camera.admx AllowCamera locks the top-level "Camera access" toggle.
        # Written to both hives — same dual-write pattern that makes clipboard's
        # "Managed by your organization" banner work reliably in Windows Settings.
        if ($Capability -eq 'webcam') {
            foreach ($hive in @('HKCU:\SOFTWARE\Policies\Microsoft\Camera', 'HKLM:\SOFTWARE\Policies\Microsoft\Camera')) {
                try {
                    if ($isDeny) {
                        Set-RegistryValueSafe -Path $hive -Name 'AllowCamera' -Value 0 -Type DWord
                    } else {
                        Remove-RegistryValueGuarded -Path $hive -Name 'AllowCamera'
                    }
                    $touched++
                } catch {
                    if ($_.Exception.Message -like 'Not changed:*') {
                        $held = (Get-ItemProperty -Path $hive -Name 'AllowCamera' -ErrorAction SilentlyContinue).AllowCamera
                        if (($held -eq 0) -ne $isDeny) { $refused = $_.Exception.Message }
                    }
                }
            }
        }

        # ── Layer 1: AppPrivacy Group Policy (HKCU + HKLM) ──
        # Locks "Let apps access your camera/microphone" sub-toggle.
        # Dual HKCU+HKLM write mirrors the clipboard approach that reliably
        # shows the "Managed by your organization" banner in Windows Settings.
        if ($Capability -in @('webcam', 'microphone', 'location', 'appDiagnostics')) {
            $valueName = $Script:AppPrivacyValueNames[$Capability]
            foreach ($hive in @('HKCU:\SOFTWARE\Policies\Microsoft\Windows\AppPrivacy', 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\AppPrivacy')) {
                try {
                    if ($isDeny) {
                        Set-RegistryValueSafe -Path $hive -Name $valueName -Value 2 -Type DWord
                    } else {
                        Remove-RegistryValueGuarded -Path $hive -Name $valueName
                    }
                    $touched++
                } catch {
                    if ($_.Exception.Message -like 'Not changed:*') {
                        $held = (Get-ItemProperty -Path $hive -Name $valueName -ErrorAction SilentlyContinue).$valueName
                        if (($held -eq 2) -ne $isDeny) { $refused = $_.Exception.Message }
                    }
                }
            }
        }

        # ── Layer 2: DeviceAccess Global master switch ──
        if ($Script:DeviceAccessGuids.ContainsKey($Capability)) {
            $guid = $Script:DeviceAccessGuids[$Capability]
            $deviceAccessPath = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\DeviceAccess\Global\$guid"
            try {
                Set-RegistryValueSafe -Path $deviceAccessPath -Name "Value" -Value $Access -Type String
                $touched++
            } catch {}
        }

        # ── Layer 3: ConsentStore (the existing per-app tree) ──
        $consentRoots = @(
            "HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore",
            "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore"
        )
        foreach ($root in $consentRoots) {
            $capPath = Join-Path $root $Capability
            try {
                Set-RegistryValueSafe -Path $capPath -Name "Value" -Value $Access -Type String
                $touched++
            } catch {}
            if (Test-Path -LiteralPath $capPath) {
                Get-ChildItem -LiteralPath $capPath -ErrorAction SilentlyContinue | ForEach-Object {
                    try {
                        Set-RegistryValueSafe -Path $_.PSPath -Name "Value" -Value $Access -Type String
                        $touched++
                    } catch {
                        # Per-package subkeys owned by TrustedInstaller can
                        # reject elevated-but-not-SYSTEM writes; skip silently.
                    }
                }
            }
        }

        # ── Policy refresh ──
        # Force Windows Settings to re-read the policy state immediately.
        # Without this the banner and toggle-lock only appear after Settings is reopened.
        try {
            if (-not ([System.Management.Automation.PSTypeName]'WC_PolicyRefresh').Type) {
                Add-Type -TypeDefinition @'
using System.Runtime.InteropServices;
public class WC_PolicyRefresh {
    // RP_FORCE = 1
    [DllImport("userenv.dll", SetLastError=true)]
    public static extern bool RefreshPolicyEx(bool bMachine, uint dwOptions);
}
'@ -ErrorAction SilentlyContinue
            }
            [WC_PolicyRefresh]::RefreshPolicyEx($true, 1) | Out-Null
        } catch {}

        # ── Location-only: kick the Geolocation Service ──
        # location consent is cached by lfsvc and does NOT take effect until the
        # service re-reads it (unlike mic/camera which apps read live). Flip the
        # service master + restart so a Deny on the location capability actually
        # turns location off now.
        if ($Capability -eq 'location') {
            try { Set-LocationServiceMaster -Access $Access; $touched++ } catch {}
        }

        # A registry write can be rejected by an administrator-owned policy
        # even from an elevated process. Read Windows' effective decision back
        # before reporting success so the UI never claims a failed Allow worked.
        $effective = Get-AppCapabilityAccessStatus -Capability $Capability
        if ($effective.error) {
            return @{
                error          = $true
                message        = "Unable to verify the Windows access state for $Capability. $($effective.message)"
                capability     = $Capability
                requestedValue = $Access
                value          = $null
                entriesTouched = $touched
            }
        }
        $effectiveAccess = if ($effective.disabled) { 'Deny' } else { 'Allow' }
        if ($refused) {
            return @{
                error          = $true
                message        = $refused
                capability     = $Capability
                requestedValue = $Access
                value          = $effectiveAccess
                entriesTouched = $touched
            }
        }
        if ($effectiveAccess -ne $Access) {
            return @{
                error          = $true
                message        = "Windows still reports $Capability as $effectiveAccess after requesting $Access. The policy change did not take effect."
                capability     = $Capability
                requestedValue = $Access
                value          = $effectiveAccess
                entriesTouched = $touched
            }
        }

        @{ status = "updated"; capability = $Capability; value = $Access; verified = $true; entriesTouched = $touched }
    }
    catch {
        @{ error = $true; message = $_.Exception.Message }
    }
}

function Get-AppCapabilityRegistryValue {
    param([string]$Path, [string]$Name, [bool]$Strict)
    if (-not $Strict) { return (Get-ItemProperty -Path $Path -Name $Name -ErrorAction SilentlyContinue).$Name }
    try { return (Get-ItemProperty -Path $Path -Name $Name -ErrorAction Stop).$Name }
    catch {
        # A missing key/value is an unset policy; denied or failed reads are
        # unknown and must not be presented as an Allow decision.
        if ($_.Exception -is [System.Management.Automation.ItemNotFoundException] -or
            $_.FullyQualifiedErrorId -like 'System.Management.Automation.PSArgumentException,Microsoft.PowerShell.Commands.GetItemPropertyCommand*') { return $null }
        throw
    }
}

function Get-AppCapabilityAccessStatus {
    param(
        [Parameter(Mandatory = $true)][string]$Capability
    )

    try {
        # Return the effective Windows decision. Capability changes can update
        # more than the current-user ConsentStore, so that value alone cannot
        # confirm an Allow request removed a camera policy.
        $consentDenied = $false
        $hardDenied = $false
        $mixedAppAccess = $false
        $desktopAppsValue = $null
        foreach ($root in @(
            "HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore",
            "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore"
        )) {
            $value = Get-AppCapabilityRegistryValue -Path (Join-Path $root $Capability) -Name 'Value' -Strict ($Capability -eq 'webcam')
            if ($value -eq "Deny") { $consentDenied = $true }
        }
        if ($Script:AppPrivacyValueNames.ContainsKey($Capability)) {
            $policyName = $Script:AppPrivacyValueNames[$Capability]
            foreach ($hive in @('HKCU:', 'HKLM:')) {
                $policyValue = Get-AppCapabilityRegistryValue -Path "$hive\SOFTWARE\Policies\Microsoft\Windows\AppPrivacy" -Name $policyName -Strict ($Capability -eq 'webcam')
                if ($policyValue -eq 2) { $hardDenied = $true }
            }
        }
        if ($Capability -eq 'webcam') {
            # ConsentStore roots are defaults. A child app entry can explicitly
            # allow camera use, so surface that mixed state rather than calling
            # the entire device blocked.
            $desktopAppsValue = Get-AppCapabilityRegistryValue -Path 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\webcam\NonPackaged' -Name 'Value' -Strict $true
            try { $appKeys = @(Get-ChildItem -Path 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\webcam' -Recurse -ErrorAction Stop) }
            catch [System.Management.Automation.ItemNotFoundException] { $appKeys = @() }
            $appValues = @($appKeys | ForEach-Object { Get-AppCapabilityRegistryValue -Path $_.PSPath -Name 'Value' -Strict $true } | Where-Object { $_ -in @('Allow', 'Deny') })
            $mixedAppAccess = $consentDenied -and ($appValues -contains 'Allow')
            $userCamera = Get-AppCapabilityRegistryValue -Path 'HKCU:\SOFTWARE\Policies\Microsoft\Camera' -Name 'AllowCamera' -Strict $true
            $machineCamera = Get-AppCapabilityRegistryValue -Path 'HKLM:\SOFTWARE\Policies\Microsoft\Camera' -Name 'AllowCamera' -Strict $true
            $deviceAccess = Get-AppCapabilityRegistryValue -Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\DeviceAccess\Global\{E5323777-F976-4f5b-9B55-B94699C46E44}' -Name 'Value' -Strict $true
            $hardDenied = $hardDenied -or ($userCamera -eq 0) -or ($machineCamera -eq 0) -or ($deviceAccess -eq 'Deny')
        }
        $denied = $hardDenied -or ($consentDenied -and -not $mixedAppAccess)
        $value = if ($denied) { "Deny" } else { "Allow" }
        @{
            capability = $Capability
            value      = $value
            disabled   = $denied
            desktop_apps_allowed = if ($Capability -eq 'webcam' -and $desktopAppsValue -eq 'Allow') { $true } elseif ($Capability -eq 'webcam' -and $desktopAppsValue -eq 'Deny') { $false } else { $null }
            app_access_mixed = $mixedAppAccess
        }
    }
    catch {
        @{ error = $true; message = $_.Exception.Message; capability = $Capability; value = $null; disabled = $null }
    }
}

function Get-AppPrivacyCapabilitiesStatus {
    try {
        $capabilities = @(
            "webcam",
            "microphone",
            "contacts",
            "appointments",
            "phoneCall",
            "phoneCallHistory",
            "chat",
            "userNotificationListener",
            "documentsLibrary",
            "picturesLibrary",
            "videosLibrary",
            "broadFileSystemAccess",
            "gazeInput",
            "appDiagnostics",
            "userAccountInformation",
            "bluetoothSync"
        )

        $results = @{}
        foreach ($cap in $capabilities) {
            $state = Get-AppCapabilityAccessStatus -Capability $cap
            $results[$cap] = if ($state.error) { $null } else { [bool]$state.disabled }
        }

        $results
    }
    catch {
        @{ error = $true; message = $_.Exception.Message }
    }
}



function Disable-LockScreenPrivacy {
    try {
        $keys = @(
            @{ Path = "HKCU:\SOFTWARE\Policies\Microsoft\Windows\CloudContent"; Name = "DisableWindowsSpotlightFeatures"; Value = 1; Type = "DWord" },
            @{ Path = "HKLM:\SOFTWARE\Policies\Microsoft\Windows\CloudContent"; Name = "DisableWindowsSpotlightFeatures"; Value = 1; Type = "DWord" },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SubscribedContent-338387Enabled"; Value = 0; Type = "DWord" },
            @{ Path = "HKLM:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SubscribedContent-338387Enabled"; Value = 0; Type = "DWord" },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Notifications\Settings"; Name = "NOC_GLOBAL_SETTING_ALLOW_TOASTS_ABOVE_LOCK"; Value = 0; Type = "DWord" },
            @{ Path = "HKLM:\Software\Microsoft\Windows\CurrentVersion\Notifications\Settings"; Name = "NOC_GLOBAL_SETTING_ALLOW_TOASTS_ABOVE_LOCK"; Value = 0; Type = "DWord" },
            @{ Path = "HKCU:\SOFTWARE\Policies\Microsoft\Windows\Personalization"; Name = "NoLockScreenCamera"; Value = 1; Type = "DWord" },
            @{ Path = "HKLM:\SOFTWARE\Policies\Microsoft\Windows\Personalization"; Name = "NoLockScreenCamera"; Value = 1; Type = "DWord" }
        )
        foreach ($k in $keys) {
            Set-RegistryValueSafe -Path $k.Path -Name $k.Name -Value $k.Value -Type $k.Type
        }
        @{ status = "disabled" }
    }
    catch {
        @{ error = $true; message = $_.Exception.Message }
    }
}

function Enable-LockScreenPrivacy {
    try {
        $keys = @(
            @{ Path = "HKCU:\SOFTWARE\Policies\Microsoft\Windows\CloudContent"; Name = "DisableWindowsSpotlightFeatures"; Value = 0; Type = "DWord" },
            @{ Path = "HKLM:\SOFTWARE\Policies\Microsoft\Windows\CloudContent"; Name = "DisableWindowsSpotlightFeatures"; Value = 0; Type = "DWord" },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SubscribedContent-338387Enabled"; Value = 1; Type = "DWord" },
            @{ Path = "HKLM:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SubscribedContent-338387Enabled"; Value = 1; Type = "DWord" },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Notifications\Settings"; Name = "NOC_GLOBAL_SETTING_ALLOW_TOASTS_ABOVE_LOCK"; Value = 1; Type = "DWord" },
            @{ Path = "HKLM:\Software\Microsoft\Windows\CurrentVersion\Notifications\Settings"; Name = "NOC_GLOBAL_SETTING_ALLOW_TOASTS_ABOVE_LOCK"; Value = 1; Type = "DWord" },
            @{ Path = "HKCU:\SOFTWARE\Policies\Microsoft\Windows\Personalization"; Name = "NoLockScreenCamera"; Value = 0; Type = "DWord" },
            @{ Path = "HKLM:\SOFTWARE\Policies\Microsoft\Windows\Personalization"; Name = "NoLockScreenCamera"; Value = 0; Type = "DWord" }
        )
        foreach ($k in $keys) {
            Set-RegistryValueSafe -Path $k.Path -Name $k.Name -Value $k.Value -Type $k.Type
        }
        @{ status = "enabled" }
    }
    catch {
        @{ error = $true; message = $_.Exception.Message }
    }
}

function Get-LockScreenPrivacyStatus {
    try {
        $cloud = (Get-ItemProperty -Path "HKCU:\SOFTWARE\Policies\Microsoft\Windows\CloudContent" -Name "DisableWindowsSpotlightFeatures" -ErrorAction SilentlyContinue).DisableWindowsSpotlightFeatures
        $toast = (Get-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Notifications\Settings" -Name "NOC_GLOBAL_SETTING_ALLOW_TOASTS_ABOVE_LOCK" -ErrorAction SilentlyContinue).NOC_GLOBAL_SETTING_ALLOW_TOASTS_ABOVE_LOCK
        $camera = (Get-ItemProperty -Path "HKCU:\SOFTWARE\Policies\Microsoft\Windows\Personalization" -Name "NoLockScreenCamera" -ErrorAction SilentlyContinue).NoLockScreenCamera
        @{ disabled = ($cloud -eq 1 -and $toast -eq 0 -and $camera -eq 1) }
    }
    catch {
        @{ error = $true; message = $_.Exception.Message; disabled = $false }
    }
}

function Disable-SetupCompletionNags {
    try {
        $keys = @(
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SubscribedContent-310093Enabled"; Value = 0; Type = "DWord" },
            @{ Path = "HKLM:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SubscribedContent-310093Enabled"; Value = 0; Type = "DWord" },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\UserProfileEngagement"; Name = "ScoobeSystemSettingEnabled"; Value = 0; Type = "DWord" },
            @{ Path = "HKLM:\Software\Microsoft\Windows\CurrentVersion\UserProfileEngagement"; Name = "ScoobeSystemSettingEnabled"; Value = 0; Type = "DWord" }
        )
        foreach ($k in $keys) {
            Set-RegistryValueSafe -Path $k.Path -Name $k.Name -Value $k.Value -Type $k.Type
        }
        @{ status = "disabled" }
    }
    catch {
        @{ error = $true; message = $_.Exception.Message }
    }
}

function Enable-SetupCompletionNags {
    try {
        $keys = @(
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SubscribedContent-310093Enabled"; Value = 1; Type = "DWord" },
            @{ Path = "HKLM:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager"; Name = "SubscribedContent-310093Enabled"; Value = 1; Type = "DWord" },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\UserProfileEngagement"; Name = "ScoobeSystemSettingEnabled"; Value = 1; Type = "DWord" },
            @{ Path = "HKLM:\Software\Microsoft\Windows\CurrentVersion\UserProfileEngagement"; Name = "ScoobeSystemSettingEnabled"; Value = 1; Type = "DWord" }
        )
        foreach ($k in $keys) {
            Set-RegistryValueSafe -Path $k.Path -Name $k.Name -Value $k.Value -Type $k.Type
        }
        @{ status = "enabled" }
    }
    catch {
        @{ error = $true; message = $_.Exception.Message }
    }
}

function Get-SetupCompletionNagsStatus {
    try {
        $cdm = (Get-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager" -Name "SubscribedContent-310093Enabled" -ErrorAction SilentlyContinue)."SubscribedContent-310093Enabled"
        $scoobe = (Get-ItemProperty -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\UserProfileEngagement" -Name "ScoobeSystemSettingEnabled" -ErrorAction SilentlyContinue).ScoobeSystemSettingEnabled
        @{ disabled = ($cdm -eq 0 -and $scoobe -eq 0) }
    }
    catch {
        @{ error = $true; message = $_.Exception.Message; disabled = $false }
    }
}

# --- TRACKING ---

function Disable-ActivityHistory {
    Assert-IsAdmin
    foreach ($p in @("HKCU:\SOFTWARE\Policies\Microsoft\Windows\System", "HKLM:\SOFTWARE\Policies\Microsoft\Windows\System")) {
        Set-RegistryValueSafe -Path $p -Name "EnableActivityFeed" -Value 0 -Type DWord
        Set-RegistryValueSafe -Path $p -Name "PublishUserActivities" -Value 0 -Type DWord
        Set-RegistryValueSafe -Path $p -Name "UploadUserActivities" -Value 0 -Type DWord
    }
    return @{ status = 'disabled' }
}

function Enable-ActivityHistory {
    Assert-IsAdmin
    foreach ($p in @("HKCU:\SOFTWARE\Policies\Microsoft\Windows\System", "HKLM:\SOFTWARE\Policies\Microsoft\Windows\System")) {
        Remove-RegistryValueGuarded -Path $p -Name "EnableActivityFeed"
        Remove-RegistryValueGuarded -Path $p -Name "PublishUserActivities"
        Remove-RegistryValueGuarded -Path $p -Name "UploadUserActivities"
    }
    return @{ status = 'enabled' }
}

# The Win11 "Location services" MASTER toggle is backed by the lfsvc
# (Geolocation Service) configuration, NOT just the ConsentStore. Unlike
# mic/camera — whose consent apps read live — location consent is cached by
# lfsvc and only re-read when the service restarts. That's why writing
# ConsentStore\location\Value=Deny turned mic off but left location on: the
# service kept serving the old state. `Set-LocationServiceMaster` writes the
# service master value AND restarts lfsvc so the change takes effect now.
function Set-LocationServiceMaster {
    param([Parameter(Mandatory = $true)][ValidateSet("Deny", "Allow")][string]$Access)
    $configuration = "HKLM:\SYSTEM\CurrentControlSet\Services\lfsvc\Service\Configuration"
    if (!(Test-Path $configuration)) { New-Item -Path $configuration -Force | Out-Null }
    # Configuration value Status: 1 = location on, 0 = off. Windows does not
    # create it until the switch is first changed.
    Set-ItemProperty -Path $configuration -Name "Status" -Value ($(if ($Access -eq 'Deny') { 0 } else { 1 })) -Type DWord -Force
    # Older versions wrote a Configuration\Status subkey that lfsvc never reads.
    $legacyStatusKey = "$configuration\Status"
    if (Test-Path $legacyStatusKey) { Remove-Item -Path $legacyStatusKey -Force -ErrorAction SilentlyContinue }

    # The Service Manager tweak's "Recommended profile" (service-manager.ps1,
    # $Global:WincmdServiceRecommendations) sets lfsvc's startup type to
    # Disabled. A Disabled service can never be started, so if that tweak ran
    # first, Restart-Service/Start-Service below would silently no-op forever
    # (the failure is swallowed) and location would stay dead even though every
    # consent/policy registry value correctly says "Allow". Restore a startable
    # mode before attempting to start it.
    if ($Access -eq 'Allow') {
        try {
            $svc = Get-Service -Name lfsvc -ErrorAction Stop
            if ($svc.StartType -eq 'Disabled') {
                Set-Service -Name lfsvc -StartupType Manual -ErrorAction SilentlyContinue
            }
        } catch {}
    }

    # Restart so lfsvc re-reads the master + ConsentStore immediately instead of
    # after the next reboot. Best-effort: if the service is disabled/locked the
    # registry state still applies on next start.
    try { Restart-Service -Name lfsvc -Force -ErrorAction Stop } catch {
        try { Stop-Service -Name lfsvc -Force -ErrorAction SilentlyContinue } catch {}
        try { Start-Service -Name lfsvc -ErrorAction SilentlyContinue } catch {}
    }
}

function Disable-LocationTracking {
    Assert-IsAdmin
    $path1 = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\location"
    if (!(Test-Path $path1)) { New-Item -Path $path1 -Force | Out-Null }
    Set-ItemProperty -Path $path1 -Name "Value" -Value "Deny" -Type String -Force

    # HKCU+HKLM policy — triggers "Managed by your organization" in Settings > Location
    foreach ($gp in @("HKCU:\SOFTWARE\Policies\Microsoft\Windows\LocationAndSensors", "HKLM:\SOFTWARE\Policies\Microsoft\Windows\LocationAndSensors")) {
        Set-RegistryValueSafe -Path $gp -Name "DisableLocation" -Value 1 -Type DWord
    }

    $path2 = "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Sensor\Overrides\{BFA794E4-F964-4FDB-90F6-51056BFE4B44}"
    if (!(Test-Path $path2)) { New-Item -Path $path2 -Force | Out-Null }
    Set-ItemProperty -Path $path2 -Name "SensorPermissionState" -Value 0 -Type DWord -Force

    $path4 = "HKLM:\SYSTEM\Maps"
    if (!(Test-Path $path4)) { New-Item -Path $path4 -Force | Out-Null }
    Set-ItemProperty -Path $path4 -Name "AutoUpdateEnabled" -Value 0 -Type DWord -Force

    # Also assert the App-Capability enforcement layers for "location"
    # (AppPrivacy GP force-deny, DeviceAccess Global master switch, HKCU +
    # per-package ConsentStore) via the shared capability function — this is
    # the one authoritative "block location" switch, so it must cover every
    # layer Windows can gate location through, not just the ones this
    # function historically knew about.
    Set-AppCapabilityAccess -Capability 'location' -Access 'Deny' | Out-Null

    # The load-bearing step for location specifically: flip + restart lfsvc.
    Set-LocationServiceMaster -Access 'Deny'
    $observation = Get-LocationTrackingStatus
    if ($observation.error -eq $true -or $observation.disabled -isnot [bool]) {
        return @{ error = $true; message = 'Location change was requested, but Windows state could not be checked.' }
    }
    if (-not $observation.disabled) {
        return @{ error = $true; message = 'Location was requested to be disabled, but the observed state did not match.' }
    }
    return @{ status = 'disabled'; disabled = $observation.disabled }
}

# Comprehensive location-access check across every layer Windows (and this
# app's own Set-AppCapabilityAccess) can independently gate location through.
# A single-key ConsentStore read disagrees with reality whenever a
# higher-priority layer — AppPrivacy force-deny, the DeviceAccess Global
# master switch, LocationAndSensors GP, or a disabled lfsvc startup type —
# is still blocking access; this is the one place both the toggle's status
# probe and its post-apply verification read from, so they can't disagree.
function Read-LocationRegistryValue {
    param([string]$Hive, [string]$Path, [string]$Name)
    $root = if ($Hive -eq 'HKLM') { [Microsoft.Win32.Registry]::LocalMachine } elseif ($Hive -eq 'HKCU') { [Microsoft.Win32.Registry]::CurrentUser } else { throw 'Invalid location registry hive' }
    $key = $root.OpenSubKey($Path, $false)
    if ($null -eq $key) { return @{ present = $false; value = $null } }
    try {
        $names = @($key.GetValueNames())
        if ($Name -notin $names) { return @{ present = $false; value = $null } }
        return @{ present = $true; value = $key.GetValue($Name, $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames) }
    } finally { $key.Dispose() }
}

function Get-LocationTrackingStatus {
    try {
        $checks = @(
            @{ hive='HKLM'; path='SOFTWARE\Policies\Microsoft\Windows\AppPrivacy'; name='LetAppsAccessLocation'; kind='policy' },
            @{ hive='HKCU'; path='SOFTWARE\Policies\Microsoft\Windows\AppPrivacy'; name='LetAppsAccessLocation'; kind='policy' },
            @{ hive='HKLM'; path='SOFTWARE\Microsoft\Windows\CurrentVersion\DeviceAccess\Global\{BFA794E4-F964-4FDB-90F6-51056BFE4B44}'; name='Value'; kind='consent' },
            @{ hive='HKLM'; path='SOFTWARE\Policies\Microsoft\Windows\LocationAndSensors'; name='DisableLocation'; kind='switch' },
            @{ hive='HKCU'; path='SOFTWARE\Policies\Microsoft\Windows\LocationAndSensors'; name='DisableLocation'; kind='switch' },
            @{ hive='HKLM'; path='SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\location'; name='Value'; kind='consent' },
            @{ hive='HKCU'; path='SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\location'; name='Value'; kind='consent' },
            @{ hive='HKLM'; path='SOFTWARE\Microsoft\Windows NT\CurrentVersion\Sensor\Overrides\{BFA794E4-F964-4FDB-90F6-51056BFE4B44}'; name='SensorPermissionState'; kind='sensor' },
            # Absent until the Settings switch is first changed; absent means on.
            @{ hive='HKLM'; path='SYSTEM\CurrentControlSet\Services\lfsvc\Service\Configuration'; name='Status'; kind='master' }
        )
        $blocked = $false
        foreach ($check in $checks) {
            $reading = Read-LocationRegistryValue -Hive $check.hive -Path $check.path -Name $check.name
            if (-not $reading.present) { continue }
            $value = $reading.value
            if ($check.kind -eq 'consent') {
                if ($value -isnot [string] -or $value -notin @('Allow', 'Deny', 'Prompt')) { throw 'Invalid location consent' }
                if ($value -eq 'Deny') { $blocked = $true }
            } else {
                if ($value -isnot [int] -and $value -isnot [long]) { throw 'Invalid location policy' }
                $valid = if ($check.kind -eq 'policy') { @(0,1,2) } else { @(0,1) }
                if ($value -notin $valid) { throw 'Invalid location policy' }
                if (($check.kind -eq 'policy' -and $value -eq 2) -or ($check.kind -eq 'switch' -and $value -eq 1) -or (($check.kind -eq 'master' -or $check.kind -eq 'sensor') -and $value -eq 0)) { $blocked = $true }
            }
        }
        $svc = Get-Service -Name lfsvc -ErrorAction Stop
        if ($null -eq $svc -or [string]$svc.StartType -notin @('Automatic', 'Manual', 'Disabled')) { throw 'Location service state unavailable' }
        if ([string]$svc.StartType -eq 'Disabled') { $blocked = $true }
        return @{ disabled = $blocked }
    } catch {
        return @{ error = $true; message = 'Location state could not be verified.'; disabled = $null }
    }
}

function Enable-LocationTracking {
    Assert-IsAdmin
    $path1 = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\location"
    if (Test-Path $path1) { Set-ItemProperty -Path $path1 -Name "Value" -Value "Allow" -Type String -Force }

    # Remove policy keys from both hives so Settings banner disappears
    foreach ($gp in @("HKCU:\SOFTWARE\Policies\Microsoft\Windows\LocationAndSensors", "HKLM:\SOFTWARE\Policies\Microsoft\Windows\LocationAndSensors")) {
        Remove-RegistryValueGuarded -Path $gp -Name "DisableLocation"
    }

    $path2 = "HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\Sensor\Overrides\{BFA794E4-F964-4FDB-90F6-51056BFE4B44}"
    if (Test-Path $path2) { Set-ItemProperty -Path $path2 -Name "SensorPermissionState" -Value 1 -Type DWord -Force }

    # Also clear the App-Capability enforcement layers for "location"
    # (AppPrivacy GP force-deny, DeviceAccess Global master switch, HKCU +
    # per-package ConsentStore). Those are a HIGHER-PRIORITY layer than the
    # ConsentStore write above and this function never touched them before —
    # if location was ever denied through Set-AppCapabilityAccess (e.g. a
    # past app-capability toggle), this toggle alone could report "enabled"
    # while access stayed dead, because the force-deny above it was untouched.
    Set-AppCapabilityAccess -Capability 'location' -Access 'Allow' | Out-Null

    Set-LocationServiceMaster -Access 'Allow'
    $observation = Get-LocationTrackingStatus
    if ($observation.error -eq $true -or $observation.disabled -isnot [bool]) {
        return @{ error = $true; message = 'Location change was requested, but Windows state could not be checked.' }
    }
    if ($observation.disabled) {
        return @{ error = $true; message = 'Location was requested to be enabled, but the observed state did not match.' }
    }
    return @{ status = 'enabled'; disabled = $observation.disabled }
}

function Get-TelemetryStatus {
    $diagTrack = Get-Service -Name 'DiagTrack' -ErrorAction SilentlyContinue
    $telemetryValue = Get-ItemProperty -Path 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\DataCollection' -Name 'AllowTelemetry' -ErrorAction SilentlyContinue
    
    $serviceRunning = ($diagTrack -and $diagTrack.Status -eq 'Running')
    $telemetryLevel = if ($telemetryValue) { [int]$telemetryValue.AllowTelemetry } else { $null }
    @{
        serviceRunning = $serviceRunning
        telemetryLevel = $telemetryLevel
        blocked        = (-not $serviceRunning -and $telemetryLevel -eq 0)
    }
}

# NEW: Recall Snapshots (Windows 11 24H2+)
# ============================================================================

$Script:WC_RECALL_POLICY_KEYS = @(
    @{ Path = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsAI'; Name = 'DisableAIDataAnalysis'; Value = 1 },
    @{ Path = 'HKCU:\SOFTWARE\Policies\Microsoft\Windows\WindowsAI'; Name = 'DisableAIDataAnalysis'; Value = 1 }
)

function Get-PrivacyPolicyReadback {
    param([Parameter(Mandatory = $true)][array]$Keys)
    $matched = 0
    $absent = 0
    foreach ($key in $Keys) {
        try { $values = Get-ItemProperty -LiteralPath $key.Path -ErrorAction Stop }
        catch [System.Management.Automation.ItemNotFoundException] { $absent++; continue }
        $property = $values.PSObject.Properties[$key.Name]
        if ($null -eq $property) { $absent++; continue }
        if (($property.Value -is [int] -or $property.Value -is [uint32]) -and $property.Value -eq $key.Value) { $matched++ }
    }
    @{ keysMatched = $matched; keysAbsent = $absent; keysTotal = $Keys.Count; verified = $true }
}

function Set-PrivacyPolicyValuesVerified {
    param([Parameter(Mandatory = $true)][array]$Keys, [Parameter(Mandatory = $true)][bool]$Disable)
    # Checked for the whole set first, so a refusal leaves no partial change.
    foreach ($key in $Keys) { Assert-WCNotDomainPolicy -Path $key.Path -Name $key.Name }
    foreach ($key in $Keys) {
        if ($Disable) {
            if (-not (Test-Path -LiteralPath $key.Path -ErrorAction Stop)) {
                New-Item -Path $key.Path -Force -ErrorAction Stop | Out-Null
            }
            Set-ItemProperty -LiteralPath $key.Path -Name $key.Name -Value $key.Value -Type DWord -Force -ErrorAction Stop
        } elseif (Test-Path -LiteralPath $key.Path -ErrorAction Stop) {
            $values = Get-ItemProperty -LiteralPath $key.Path -ErrorAction Stop
            if ($null -ne $values.PSObject.Properties[$key.Name]) {
                Remove-ItemProperty -LiteralPath $key.Path -Name $key.Name -ErrorAction Stop
            }
        }
    }
    $readback = Get-PrivacyPolicyReadback -Keys $Keys
    if (($Disable -and $readback.keysMatched -ne $Keys.Count) -or
        (-not $Disable -and $readback.keysAbsent -ne $Keys.Count)) {
        throw 'Windows policy readback did not match the requested change.'
    }
}

function Get-RecallSnapshotsStatus {
    try {
        $readback = Get-PrivacyPolicyReadback -Keys $Script:WC_RECALL_POLICY_KEYS
        @{ disabled = ($readback.keysMatched -gt 0); verified = $true }
    } catch { @{ disabled = $null; verified = $false } }
}

function Disable-RecallSnapshots {
    try {
        Assert-IsAdmin
        Set-PrivacyPolicyValuesVerified -Keys $Script:WC_RECALL_POLICY_KEYS -Disable $true
        @{ status = 'disabled'; verified = $true }
    }
    catch { @{ error = $true; verified = $false; message = if ($_.Exception.Message -like 'Not changed:*') { $_.Exception.Message } else { 'Windows could not confirm the Recall policy change. Administrator permission is required; refresh status before retrying.' } } }
}

function Enable-RecallSnapshots {
    try {
        Assert-IsAdmin
        Set-PrivacyPolicyValuesVerified -Keys $Script:WC_RECALL_POLICY_KEYS -Disable $false
        @{ status = 'enabled'; verified = $true }
    }
    catch { @{ error = $true; verified = $false; message = if ($_.Exception.Message -like 'Not changed:*') { $_.Exception.Message } else { 'Windows could not confirm the Recall policy change. Administrator permission is required; refresh status before retrying.' } } }
}

# ============================================================================
# NEW: Typing Insights
# ============================================================================

function Disable-TypingInsights {
    try {
        $path = "HKCU:\Software\Microsoft\Input\Settings"
        if (!(Test-Path $path)) { New-Item -Path $path -Force | Out-Null }
        Set-ItemProperty -Path $path -Name "InsightsEnabled" -Value 0 -Type DWord -Force
        @{ status = "disabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

function Enable-TypingInsights {
    try {
        $path = "HKCU:\Software\Microsoft\Input\Settings"
        if (!(Test-Path $path)) { New-Item -Path $path -Force | Out-Null }
        Set-ItemProperty -Path $path -Name "InsightsEnabled" -Value 1 -Type DWord -Force
        @{ status = "enabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

function Get-TypingInsightsStatus {
    try {
        $path = "HKCU:\Software\Microsoft\Input\Settings"
        $val = (Get-ItemProperty -Path $path -Name "InsightsEnabled" -ErrorAction SilentlyContinue).InsightsEnabled
        @{ disabled = ($val -eq 0) }
    }
    catch { @{ error = $true; message = $_.Exception.Message; disabled = $false } }
}

# ============================================================================
# NEW: Internet Communication Restrictions (from ReviOS privacy.yml)
# ============================================================================

# Single source of truth for the "restricted" registry state, shared by
# Disable-InternetCommunication (Apply) and Get-InternetCommunicationStatus
# (probe) so the two can never disagree — same precedent as WC_DIAG_ETW_LOGGERS.
$Script:WC_INTERNET_COMM_KEYS = @(
    # HKCU restrictions
    @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Policies\Explorer"; Name = "NoPublishingWizard"; Value = 1 },
    @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Policies\Explorer"; Name = "NoWebServices"; Value = 1 },
    @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Policies\Explorer"; Name = "NoOnlinePrintsWizard"; Value = 1 },
    @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Policies\Explorer"; Name = "NoInternetOpenWith"; Value = 1 },
    @{ Path = "HKCU:\Software\Policies\Microsoft\Windows NT\Printers"; Name = "DisableHTTPPrinting"; Value = 1 },
    @{ Path = "HKCU:\Software\Policies\Microsoft\Windows NT\Printers"; Name = "DisableWebPnPDownload"; Value = 1 },
    @{ Path = "HKCU:\Software\Policies\Microsoft\Windows\HandwritingErrorReports"; Name = "PreventHandwritingErrorReports"; Value = 1 },
    @{ Path = "HKCU:\Software\Policies\Microsoft\Windows\TabletPC"; Name = "PreventHandwritingDataSharing"; Value = 1 },
    @{ Path = "HKCU:\Software\Policies\Microsoft\Assistance\Client\1.0"; Name = "NoOnlineAssist"; Value = 1 },
    @{ Path = "HKCU:\Software\Policies\Microsoft\Assistance\Client\1.0"; Name = "NoExplicitFeedback"; Value = 1 },
    @{ Path = "HKCU:\Software\Policies\Microsoft\Assistance\Client\1.0"; Name = "NoImplicitFeedback"; Value = 1 },
    # HKLM restrictions
    @{ Path = "HKLM:\Software\Microsoft\Windows\CurrentVersion\Policies\Explorer"; Name = "NoPublishingWizard"; Value = 1 },
    @{ Path = "HKLM:\Software\Microsoft\Windows\CurrentVersion\Policies\Explorer"; Name = "NoWebServices"; Value = 1 },
    @{ Path = "HKLM:\Software\Microsoft\Windows\CurrentVersion\Policies\Explorer"; Name = "NoOnlinePrintsWizard"; Value = 1 },
    @{ Path = "HKLM:\Software\Microsoft\Windows\CurrentVersion\Policies\Explorer"; Name = "NoInternetOpenWith"; Value = 1 },
    @{ Path = "HKLM:\Software\Policies\Microsoft\PCHealth\HelpSvc"; Name = "Headlines"; Value = 0 },
    @{ Path = "HKLM:\Software\Policies\Microsoft\PCHealth\HelpSvc"; Name = "MicrosoftKBSearch"; Value = 0 },
    @{ Path = "HKLM:\Software\Policies\Microsoft\PCHealth\ErrorReporting"; Name = "DoReport"; Value = 0 },
    @{ Path = "HKLM:\Software\Policies\Microsoft\Windows\Windows Error Reporting"; Name = "Disabled"; Value = 1 },
    @{ Path = "HKLM:\Software\Policies\Microsoft\Windows\Internet Connection Wizard"; Name = "ExitOnMSICW"; Value = 1 },
    @{ Path = "HKLM:\Software\Policies\Microsoft\EventViewer"; Name = "MicrosoftEventVwrDisableLinks"; Value = 1 },
    @{ Path = "HKLM:\Software\Policies\Microsoft\Windows\Registration Wizard Control"; Name = "NoRegistration"; Value = 1 },
    @{ Path = "HKLM:\Software\Policies\Microsoft\SearchCompanion"; Name = "DisableContentFileUpdates"; Value = 1 },
    @{ Path = "HKLM:\Software\Policies\Microsoft\Windows NT\Printers"; Name = "DisableHTTPPrinting"; Value = 1 },
    @{ Path = "HKLM:\Software\Policies\Microsoft\Windows NT\Printers"; Name = "DisableWebPnPDownload"; Value = 1 },
    @{ Path = "HKLM:\Software\Policies\Microsoft\Windows\HandwritingErrorReports"; Name = "PreventHandwritingErrorReports"; Value = 1 },
    @{ Path = "HKLM:\Software\Policies\Microsoft\Windows\TabletPC"; Name = "PreventHandwritingDataSharing"; Value = 1 },
    # Messaging
    @{ Path = "HKLM:\Software\Policies\Microsoft\Windows\Messaging"; Name = "AllowMessageSync"; Value = 0 },
    # Edge UI help tips + tracking
    @{ Path = "HKLM:\Software\Policies\Microsoft\Windows\EdgeUI"; Name = "DisableHelpSticker"; Value = 1 },
    @{ Path = "HKCU:\Software\Policies\Microsoft\Windows\EdgeUI"; Name = "DisableMFUTracking"; Value = 1 }
)

function Disable-InternetCommunication {
    try {
        Assert-IsAdmin
        Set-PrivacyPolicyValuesVerified -Keys $Script:WC_INTERNET_COMM_KEYS -Disable $true
        @{ status = 'disabled'; verified = $true }
    }
    catch { @{ error = $true; verified = $false; message = if ($_.Exception.Message -like 'Not changed:*') { $_.Exception.Message } else { 'Windows could not confirm all Internet communication restrictions. Administrator permission is required; refresh status before retrying.' } } }
}

function Enable-InternetCommunication {
    try {
        Assert-IsAdmin
        Set-PrivacyPolicyValuesVerified -Keys $Script:WC_INTERNET_COMM_KEYS -Disable $false
        @{ status = 'enabled'; verified = $true }
    }
    catch { @{ error = $true; verified = $false; message = if ($_.Exception.Message -like 'Not changed:*') { $_.Exception.Message } else { 'Windows could not confirm removal of all Internet communication restrictions. Administrator permission is required; refresh status before retrying.' } } }
}

function Get-InternetCommunicationStatus {
    try {
        $readback = Get-PrivacyPolicyReadback -Keys $Script:WC_INTERNET_COMM_KEYS
        @{ restricted = ($readback.keysMatched -eq $readback.keysTotal); keysMatched = $readback.keysMatched; keysTotal = $readback.keysTotal; verified = $true }
    } catch { @{ restricted = $null; keysMatched = $null; keysTotal = $Script:WC_INTERNET_COMM_KEYS.Count; verified = $false } }
}

# ============================================================================
# NVIDIA Telemetry Opt-Out
# ============================================================================

function Disable-NvidiaTelemetry {
    Assert-IsAdmin
    try {
        $keys = @(
            @{ Path = "HKLM:\SOFTWARE\NVIDIA Corporation\NvControlPanel2\Client"; Name = "OptInOrOutPreference"; Value = 0 },
            @{ Path = "HKLM:\SOFTWARE\NVIDIA Corporation\Global\FTS"; Name = "EnableRID44231"; Value = 0 },
            @{ Path = "HKLM:\SOFTWARE\NVIDIA Corporation\Global\FTS"; Name = "EnableRID64640"; Value = 0 },
            @{ Path = "HKLM:\SOFTWARE\NVIDIA Corporation\Global\FTS"; Name = "EnableRID66610"; Value = 0 },
            @{ Path = "HKLM:\SYSTEM\CurrentControlSet\Services\NvTelemetryContainer"; Name = "Start"; Value = 4 }
        )
        foreach ($k in $keys) {
            Set-RegistryValueSafe -Path $k.Path -Name $k.Name -Value $k.Value -Type DWord
        }
        # Stop NVIDIA telemetry service
        Stop-Service -Name "NvTelemetryContainer" -Force -ErrorAction SilentlyContinue
        # Disable NVIDIA telemetry tasks
        Get-ScheduledTask -TaskPath "\NvTelemetryContainer\*" -ErrorAction SilentlyContinue | Disable-ScheduledTask -ErrorAction SilentlyContinue | Out-Null
        @{ status = "disabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

function Enable-NvidiaTelemetry {
    try {
        Remove-ItemSecure -Path "HKLM:\SOFTWARE\NVIDIA Corporation\NvControlPanel2\Client" -Name "OptInOrOutPreference" -ErrorAction SilentlyContinue
        $svcPath = "HKLM:\SYSTEM\CurrentControlSet\Services\NvTelemetryContainer"
        if (Test-Path $svcPath) { Set-ItemProperty -Path $svcPath -Name "Start" -Value 2 -Type DWord -Force }
        @{ status = "enabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

# ============================================================================
# DOTNET CLI Telemetry Opt-Out (env var)
# ============================================================================

function Disable-DotnetTelemetry {
    Assert-IsAdmin
    try {
        [Environment]::SetEnvironmentVariable('DOTNET_CLI_TELEMETRY_OPTOUT', '1', 'Machine')
        [Environment]::SetEnvironmentVariable('POWERSHELL_TELEMETRY_OPTOUT', '1', 'Machine')
        @{ status = "disabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

function Enable-DotnetTelemetry {
    Assert-IsAdmin
    try {
        [Environment]::SetEnvironmentVariable('DOTNET_CLI_TELEMETRY_OPTOUT', $null, 'Machine')
        @{ status = "enabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

# ============================================================================
# WMI Autologger Disabling (DiagTrack, SQM, SetupPlatformTel)
# ============================================================================

function Disable-WMIAutologgers {
    Assert-IsAdmin
    try {
        $loggers = @("Diagtrack-Listener", "SQMLogger", "SetupPlatformTel", "CloudExperienceHostOobe", "NtfsLog")
        foreach ($logger in $loggers) {
            $path = "HKLM:\SYSTEM\CurrentControlSet\Control\WMI\Autologger\$logger"
            if (Test-Path $path) {
                Set-ItemProperty -Path $path -Name "Start" -Value 0 -Type DWord -Force
            }
        }
        @{ status = "disabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

function Enable-WMIAutologgers {
    Assert-IsAdmin
    try {
        $loggers = @("Diagtrack-Listener", "SQMLogger", "SetupPlatformTel", "CloudExperienceHostOobe", "NtfsLog")
        foreach ($logger in $loggers) {
            $path = "HKLM:\SYSTEM\CurrentControlSet\Control\WMI\Autologger\$logger"
            if (Test-Path $path) {
                Set-ItemProperty -Path $path -Name "Start" -Value 1 -Type DWord -Force
            }
        }
        @{ status = "enabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

# ============================================================================
# RSoP (Group Policy) Logging disable (improves boot time)
# ============================================================================

function Disable-RSoPLogging {
    Assert-IsAdmin
    try {
        # This stops background Group Policy refresh, which a domain PC relies on.
        if ((Get-WCDomainPolicyState).joined -ne $false) {
            throw "Not changed: this PC is on a domain, or that could not be checked. Turning this off would stop your organization's Group Policy from refreshing."
        }
        Set-RegistryValueSafe -Path "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System" -Name "DisableBkGndGroupPolicy" -Value 1 -Type DWord
        Set-RegistryValueSafe -Path "HKLM:\SOFTWARE\Policies\Microsoft\Windows\System" -Name "DisableLogonBackgroundImage" -Value 0 -Type DWord
        @{ status = "disabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

function Enable-RSoPLogging {
    Assert-IsAdmin
    try {
        Remove-ItemSecure -Path "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System" -Name "DisableBkGndGroupPolicy" -ErrorAction SilentlyContinue
        @{ status = "enabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

# ============================================================================
# Firewall Outbound Rules for Telemetry (DiagTrack, WerSvc)
# ============================================================================

function Enable-TelemetryFirewallRules {
    Assert-IsAdmin
    try {
        $rules = @(
            @{ Name = "WC_Block_DiagTrack"; DisplayName = "WinCommander: Block DiagTrack"; Program = "%SystemRoot%\System32\svchost.exe"; Service = "DiagTrack" },
            @{ Name = "WC_Block_WerSvc"; DisplayName = "WinCommander: Block WerSvc"; Program = "%SystemRoot%\System32\svchost.exe"; Service = "WerSvc" },
            @{ Name = "WC_Block_dmwappush"; DisplayName = "WinCommander: Block dmwappushservice"; Program = "%SystemRoot%\System32\svchost.exe"; Service = "dmwappushservice" }
        )
        foreach ($r in $rules) {
            Remove-NetFirewallRule -Name $r.Name -ErrorAction SilentlyContinue
            New-NetFirewallRule -Name $r.Name -DisplayName $r.DisplayName -Direction Outbound -Action Block -Program $r.Program -Service $r.Service -Enabled True -ErrorAction SilentlyContinue | Out-Null
        }
        @{ status = "enabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

function Disable-TelemetryFirewallRules {
    Assert-IsAdmin
    try {
        $rules = @("WC_Block_DiagTrack", "WC_Block_WerSvc", "WC_Block_dmwappush")
        foreach ($r in $rules) {
            Remove-NetFirewallRule -Name $r -ErrorAction SilentlyContinue
        }
        @{ status = "disabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

# ============================================================================
# Privacy: Online Speech Recognition
# ============================================================================

function Disable-OnlineSpeechRecognition {
    try {
        Set-RegistryValueSafe -Path "HKCU:\Software\Microsoft\Speech_OneCore\Settings\OnlineSpeechPrivacy" -Name "HasAccepted" -Value 0 -Type DWord
        Set-RegistryValueSafe -Path "HKLM:\SOFTWARE\Policies\Microsoft\InputPersonalization" -Name "AllowInputPersonalization" -Value 0 -Type DWord
        @{ status = "disabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

function Enable-OnlineSpeechRecognition {
    try {
        Remove-ItemSecure -Path "HKCU:\Software\Microsoft\Speech_OneCore\Settings\OnlineSpeechPrivacy" -Name "HasAccepted" -ErrorAction SilentlyContinue
        Remove-ItemSecure -Path "HKLM:\SOFTWARE\Policies\Microsoft\InputPersonalization" -Name "AllowInputPersonalization" -ErrorAction SilentlyContinue
        @{ status = "enabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

# ============================================================================
# Privacy: Inking & Typing Personalization
# ============================================================================

function Disable-InkingTypingPersonalization {
    try {
        $keys = @(
            @{ Path = "HKCU:\Software\Microsoft\InputPersonalization"; Name = "RestrictImplicitInkCollection"; Value = 1 },
            @{ Path = "HKCU:\Software\Microsoft\InputPersonalization"; Name = "RestrictImplicitTextCollection"; Value = 1 },
            @{ Path = "HKCU:\Software\Microsoft\InputPersonalization\TrainedDataStore"; Name = "HarvestContacts"; Value = 0 },
            @{ Path = "HKCU:\Software\Microsoft\Personalization\Settings"; Name = "AcceptedPrivacyPolicy"; Value = 0 },
            @{ Path = "HKLM:\SOFTWARE\Policies\Microsoft\InputPersonalization"; Name = "RestrictImplicitInkCollection"; Value = 1 },
            @{ Path = "HKLM:\SOFTWARE\Policies\Microsoft\InputPersonalization"; Name = "RestrictImplicitTextCollection"; Value = 1 }
        )
        foreach ($k in $keys) { Set-RegistryValueSafe -Path $k.Path -Name $k.Name -Value $k.Value -Type DWord }
        @{ status = "disabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

function Enable-InkingTypingPersonalization {
    try {
        $removals = @(
            @{ Path = "HKCU:\Software\Microsoft\InputPersonalization"; Name = "RestrictImplicitInkCollection" },
            @{ Path = "HKCU:\Software\Microsoft\InputPersonalization"; Name = "RestrictImplicitTextCollection" },
            @{ Path = "HKCU:\Software\Microsoft\InputPersonalization\TrainedDataStore"; Name = "HarvestContacts" },
            @{ Path = "HKLM:\SOFTWARE\Policies\Microsoft\InputPersonalization"; Name = "RestrictImplicitInkCollection" },
            @{ Path = "HKLM:\SOFTWARE\Policies\Microsoft\InputPersonalization"; Name = "RestrictImplicitTextCollection" }
        )
        foreach ($r in $removals) { Remove-ItemSecure -Path $r.Path -Name $r.Name -ErrorAction SilentlyContinue }
        @{ status = "enabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

# ============================================================================
# Privacy: HTTP Accept Language Opt-Out
# ============================================================================

function Disable-HttpAcceptLanguageOptOut {
    try {
        Set-RegistryValueSafe -Path "HKCU:\Control Panel\International\User Profile" -Name "HttpAcceptLanguageOptOut" -Value 1 -Type DWord
        @{ status = "disabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

function Enable-HttpAcceptLanguageOptOut {
    try {
        Remove-ItemSecure -Path "HKCU:\Control Panel\International\User Profile" -Name "HttpAcceptLanguageOptOut" -ErrorAction SilentlyContinue
        @{ status = "enabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

# ============================================================================
# Privacy: Diagnostic Data Viewer + Feedback Frequency
# ============================================================================

function Disable-DiagnosticDataViewer {
    try {
        Set-RegistryValueSafe -Path "HKLM:\SOFTWARE\Policies\Microsoft\Windows\DataCollection" -Name "DisableDiagnosticDataViewer" -Value 1 -Type DWord
        @{ status = "disabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

function Enable-DiagnosticDataViewer {
    try {
        Remove-ItemSecure -Path "HKLM:\SOFTWARE\Policies\Microsoft\Windows\DataCollection" -Name "DisableDiagnosticDataViewer" -ErrorAction SilentlyContinue
        @{ status = "enabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

function Set-FeedbackFrequencyNever {
    try {
        Set-RegistryValueSafe -Path "HKCU:\Software\Microsoft\Siuf\Rules" -Name "NumberOfSIUFInPeriod" -Value 0 -Type DWord
        Set-RegistryValueSafe -Path "HKCU:\Software\Microsoft\Siuf\Rules" -Name "PeriodInNanoSeconds" -Value 0 -Type DWord
        @{ status = "never" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

function Reset-FeedbackFrequency {
    try {
        Remove-ItemSecure -Path "HKCU:\Software\Microsoft\Siuf\Rules" -Name "NumberOfSIUFInPeriod" -ErrorAction SilentlyContinue
        Remove-ItemSecure -Path "HKCU:\Software\Microsoft\Siuf\Rules" -Name "PeriodInNanoSeconds" -ErrorAction SilentlyContinue
        @{ status = "reset" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

# ============================================================================
# Privacy: Wi-Fi Sense
# ============================================================================

function Disable-WiFiSense {
    try {
        $keys = @(
            @{ Path = "HKLM:\SOFTWARE\Microsoft\PolicyManager\default\WiFi\AllowWiFiHotSpotReporting"; Name = "Value"; Value = 0 },
            @{ Path = "HKLM:\SOFTWARE\Microsoft\PolicyManager\default\WiFi\AllowAutoConnectToWiFiSenseHotspots"; Name = "Value"; Value = 0 },
            @{ Path = "HKLM:\SOFTWARE\Microsoft\WcmSvc\wifinetworkmanager\config"; Name = "AutoConnectAllowedOEM"; Value = 0 }
        )
        foreach ($k in $keys) { Set-RegistryValueSafe -Path $k.Path -Name $k.Name -Value $k.Value -Type DWord }
        @{ status = "disabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

function Enable-WiFiSense {
    try {
        Remove-ItemSecure -Path "HKLM:\SOFTWARE\Microsoft\PolicyManager\default\WiFi\AllowWiFiHotSpotReporting" -Name "Value" -ErrorAction SilentlyContinue
        Remove-ItemSecure -Path "HKLM:\SOFTWARE\Microsoft\PolicyManager\default\WiFi\AllowAutoConnectToWiFiSenseHotspots" -Name "Value" -ErrorAction SilentlyContinue
        @{ status = "enabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

# ============================================================================
# Privacy: Cross-Device Resume (CDP)
# ============================================================================

function Disable-CrossDeviceResume {
    try {
        Set-RegistryValueSafe -Path "HKLM:\SOFTWARE\Policies\Microsoft\Windows\System" -Name "EnableCdp" -Value 0 -Type DWord
        Set-RegistryValueSafe -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\CDP" -Name "RomeSdkChannelUserAuthzPolicy" -Value 0 -Type DWord
        Set-RegistryValueSafe -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\CDP" -Name "CdpSessionUserAuthzPolicy" -Value 0 -Type DWord
        @{ status = "disabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

function Enable-CrossDeviceResume {
    try {
        Remove-ItemSecure -Path "HKLM:\SOFTWARE\Policies\Microsoft\Windows\System" -Name "EnableCdp" -ErrorAction SilentlyContinue
        Remove-ItemSecure -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\CDP" -Name "RomeSdkChannelUserAuthzPolicy" -ErrorAction SilentlyContinue
        Remove-ItemSecure -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\CDP" -Name "CdpSessionUserAuthzPolicy" -ErrorAction SilentlyContinue
        @{ status = "enabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

# ============================================================================
# Privacy: Bulk Capability Permissions (all non-essential → Deny)
# ============================================================================

function Disable-BulkCapabilityPermissions {
    Assert-IsAdmin
    try {
        $capabilities = @(
            "location", "webcam", "microphone", "userNotificationListener",
            "activity", "userAccountInformation", "contacts", "appointments",
            "phoneCall", "phoneCallHistory", "email", "userDataTasks", "chat",
            "radios", "bluetoothSync", "appDiagnostics",
            "documentsLibrary", "picturesLibrary", "videosLibrary", "broadFileSystemAccess",
            "gazeInput"
        )
        $roots = @(
            "HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore",
            "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore"
        )
        foreach ($root in $roots) {
            foreach ($cap in $capabilities) {
                $path = Join-Path $root $cap
                Set-RegistryValueSafe -Path $path -Name "Value" -Value "Deny" -Type String
            }
        }
        @{ status = "denied"; count = $capabilities.Count }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

function Enable-BulkCapabilityPermissions {
    Assert-IsAdmin
    try {
        $capabilities = @(
            "location", "webcam", "microphone", "userNotificationListener",
            "activity", "userAccountInformation", "contacts", "appointments",
            "phoneCall", "phoneCallHistory", "email", "userDataTasks", "chat",
            "radios", "bluetoothSync", "appDiagnostics",
            "documentsLibrary", "picturesLibrary", "videosLibrary", "broadFileSystemAccess",
            "gazeInput"
        )
        $roots = @(
            "HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore",
            "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore"
        )
        foreach ($root in $roots) {
            foreach ($cap in $capabilities) {
                $path = Join-Path $root $cap
                Set-RegistryValueSafe -Path $path -Name "Value" -Value "Allow" -Type String
            }
        }
        @{ status = "allowed" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

# ============================================================================
# Privacy: Sync Settings (all off)
# ============================================================================

function Disable-SyncSettings {
    try {
        $keys = @(
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\SettingSync"; Name = "SyncPolicy"; Value = 5 },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\SettingSync\Groups\Accessibility"; Name = "Enabled"; Value = 0 },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\SettingSync\Groups\AppSync"; Name = "Enabled"; Value = 0 },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\SettingSync\Groups\BrowserSettings"; Name = "Enabled"; Value = 0 },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\SettingSync\Groups\Credentials"; Name = "Enabled"; Value = 0 },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\SettingSync\Groups\Language"; Name = "Enabled"; Value = 0 },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\SettingSync\Groups\Personalization"; Name = "Enabled"; Value = 0 },
            @{ Path = "HKCU:\Software\Microsoft\Windows\CurrentVersion\SettingSync\Groups\Windows"; Name = "Enabled"; Value = 0 }
        )
        foreach ($k in $keys) { Set-RegistryValueSafe -Path $k.Path -Name $k.Name -Value $k.Value -Type DWord }
        @{ status = "disabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

function Enable-SyncSettings {
    try {
        Remove-ItemSecure -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\SettingSync" -Name "SyncPolicy" -ErrorAction SilentlyContinue
        $groups = @("Accessibility", "AppSync", "BrowserSettings", "Credentials", "Language", "Personalization", "Windows")
        foreach ($g in $groups) {
            Remove-ItemSecure -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\SettingSync\Groups\$g" -Name "Enabled" -ErrorAction SilentlyContinue
        }
        @{ status = "enabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

# ============================================================================
# Privacy: Advertising ID Full Nuke
# ============================================================================

function Disable-AdvertisingID {
    try {
        # Disable the advertising ID entirely
        Set-RegistryValueSafe -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo" -Name "Enabled" -Value 0 -Type DWord
        # Delete the actual advertising ID value
        Remove-ItemSecure -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo" -Name "Id" -ErrorAction SilentlyContinue
        # HKCU+HKLM policy — triggers "Managed by your organization" in Settings > Privacy > General
        foreach ($p in @("HKCU:\SOFTWARE\Policies\Microsoft\Windows\AdvertisingInfo", "HKLM:\SOFTWARE\Policies\Microsoft\Windows\AdvertisingInfo")) {
            Set-RegistryValueSafe -Path $p -Name "DisabledByGroupPolicy" -Value 1 -Type DWord
        }
        @{ status = "disabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

function Enable-AdvertisingID {
    try {
        Set-RegistryValueSafe -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\AdvertisingInfo" -Name "Enabled" -Value 1 -Type DWord
        # Remove policy keys from both hives so Settings banner disappears
        foreach ($p in @("HKCU:\SOFTWARE\Policies\Microsoft\Windows\AdvertisingInfo", "HKLM:\SOFTWARE\Policies\Microsoft\Windows\AdvertisingInfo")) {
            Remove-ItemSecure -Path $p -Name "DisabledByGroupPolicy" -ErrorAction SilentlyContinue
        }
        @{ status = "enabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

# ============================================================================
# Privacy: Tailored Experiences (diagnostic data-based personalization)
# ============================================================================

function Disable-TailoredExperiences {
    try {
        Set-RegistryValueSafe -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Privacy" -Name "TailoredExperiencesWithDiagnosticDataEnabled" -Value 0 -Type DWord
        Set-RegistryValueSafe -Path "HKCU:\Software\Policies\Microsoft\Windows\CloudContent" -Name "DisableTailoredExperiencesWithDiagnosticData" -Value 1 -Type DWord
        Set-RegistryValueSafe -Path "HKLM:\SOFTWARE\Policies\Microsoft\Windows\CloudContent" -Name "DisableTailoredExperiencesWithDiagnosticData" -Value 1 -Type DWord
        Set-RegistryValueSafe -Path "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\CPSS\DevicePolicy\TailoredExperiencesWithDiagnosticDataEnabled" -Name "DefaultValue" -Value 0 -Type DWord
        @{ status = "disabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

function Enable-TailoredExperiences {
    try {
        Remove-ItemSecure -Path "HKCU:\Software\Microsoft\Windows\CurrentVersion\Privacy" -Name "TailoredExperiencesWithDiagnosticDataEnabled" -ErrorAction SilentlyContinue
        Remove-ItemSecure -Path "HKCU:\Software\Policies\Microsoft\Windows\CloudContent" -Name "DisableTailoredExperiencesWithDiagnosticData" -ErrorAction SilentlyContinue
        Remove-ItemSecure -Path "HKLM:\SOFTWARE\Policies\Microsoft\Windows\CloudContent" -Name "DisableTailoredExperiencesWithDiagnosticData" -ErrorAction SilentlyContinue
        # 4th key Disable-TailoredExperiences sets — was previously left applied.
        Remove-ItemSecure -Path "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\CPSS\DevicePolicy\TailoredExperiencesWithDiagnosticDataEnabled" -Name "DefaultValue" -ErrorAction SilentlyContinue
        @{ status = "enabled" }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

# ============================================================================
# Privacy: Office Click-to-Run Logging Disable
# ============================================================================

$Script:WC_OFFICE_LOGGING_KEYS = @(
    @{ Path = 'HKLM:\SOFTWARE\Policies\Microsoft\Office\16.0\osm'; Name = 'Enablelogging'; Value = 0 },
    @{ Path = 'HKLM:\SOFTWARE\Policies\Microsoft\Office\16.0\osm'; Name = 'EnableUpload'; Value = 0 },
    @{ Path = 'HKLM:\SOFTWARE\Policies\Microsoft\Office\15.0\osm'; Name = 'Enablelogging'; Value = 0 },
    @{ Path = 'HKLM:\SOFTWARE\Policies\Microsoft\Office\15.0\osm'; Name = 'EnableUpload'; Value = 0 },
    @{ Path = 'HKLM:\SOFTWARE\Microsoft\Office\ClickToRun\Configuration'; Name = 'DisableLogManagement'; Value = 1 }
)

function Get-OfficeTelemetryTasks {
    @(Get-ScheduledTask -ErrorAction Stop | Where-Object {
        $_.TaskPath -eq '\Microsoft\Office\' -and $_.TaskName -match 'OfficeTelemetry|Telemetry'
    })
}

# Office setup writes these values. Key existence alone proves nothing:
# Disable-OfficeLogging itself creates ...\ClickToRun\Configuration.
$Script:WC_OFFICE_INSTALL_MARKERS = @(
    @{ Path = 'HKLM:\SOFTWARE\Microsoft\Office\ClickToRun\Configuration'; Name = 'ProductReleaseIds' },
    @{ Path = 'HKLM:\SOFTWARE\Microsoft\Office\15.0\ClickToRun\Configuration'; Name = 'ProductReleaseIds' },
    @{ Path = 'HKLM:\SOFTWARE\Microsoft\Office\16.0\Common\InstallRoot'; Name = 'Path' },
    @{ Path = 'HKLM:\SOFTWARE\Microsoft\Office\15.0\Common\InstallRoot'; Name = 'Path' },
    @{ Path = 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Office\16.0\Common\InstallRoot'; Name = 'Path' },
    @{ Path = 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Office\15.0\Common\InstallRoot'; Name = 'Path' }
)

function Test-OfficeInstalled {
    foreach ($marker in $Script:WC_OFFICE_INSTALL_MARKERS) {
        $item = Get-ItemProperty -LiteralPath $marker.Path -ErrorAction SilentlyContinue
        if ($null -ne $item -and $null -ne $item.PSObject.Properties[$marker.Name] -and "$($item.($marker.Name))" -ne '') { return $true }
    }
    $false
}

function Get-OfficeLoggingStatus {
    try {
        # Without Office there is no Office logging to report or change.
        if (-not (Test-OfficeInstalled)) { return @{ disabled = $null; notApplicable = $true; verified = $true } }
        $readback = Get-PrivacyPolicyReadback -Keys $Script:WC_OFFICE_LOGGING_KEYS
        $enabledTasks = @(Get-OfficeTelemetryTasks | Where-Object { $_.State -ne 'Disabled' })
        @{ disabled = ($readback.keysMatched -eq $readback.keysTotal -and $enabledTasks.Count -eq 0); verified = $true }
    } catch { @{ disabled = $null; verified = $false } }
}

function Set-OfficeLoggingVerified {
    param([Parameter(Mandatory = $true)][bool]$Disable)
    $tasks = @(Get-OfficeTelemetryTasks)
    Set-PrivacyPolicyValuesVerified -Keys $Script:WC_OFFICE_LOGGING_KEYS -Disable $Disable
    foreach ($task in $tasks) {
        if ($Disable) {
            Disable-ScheduledTask -TaskPath $task.TaskPath -TaskName $task.TaskName -ErrorAction Stop | Out-Null
        } else {
            Enable-ScheduledTask -TaskPath $task.TaskPath -TaskName $task.TaskName -ErrorAction Stop | Out-Null
        }
        $readback = Get-ScheduledTask -TaskPath $task.TaskPath -TaskName $task.TaskName -ErrorAction Stop
        if ($null -eq $readback -or (($readback.State -eq 'Disabled') -ne $Disable)) {
            throw 'Windows did not confirm the Office telemetry task change.'
        }
    }
    $registry = Get-PrivacyPolicyReadback -Keys $Script:WC_OFFICE_LOGGING_KEYS
    if (($Disable -and $registry.keysMatched -ne $registry.keysTotal) -or
        (-not $Disable -and $registry.keysAbsent -ne $registry.keysTotal)) {
        throw 'Windows did not retain the Office logging policy change.'
    }
}

function Disable-OfficeLogging {
    try {
        Assert-IsAdmin
        # Writing Office policy keys on a PC without Office changes nothing
        # useful and leaves policy behind for a later Office install.
        if (-not (Test-OfficeInstalled)) {
            return @{ status = 'notApplicable'; notApplicable = $true; verified = $true; message = 'Microsoft Office is not installed, so there is no Office logging to turn off.' }
        }
        Set-OfficeLoggingVerified -Disable $true
        @{ status = 'disabled'; verified = $true }
    }
    catch { @{ error = $true; verified = $false; message = if ($_.Exception.Message -like 'Not changed:*') { $_.Exception.Message } else { 'Windows could not confirm all Office logging settings and telemetry tasks. Administrator permission is required; refresh status before retrying.' } } }
}

function Enable-OfficeLogging {
    try {
        Assert-IsAdmin
        Set-OfficeLoggingVerified -Disable $false
        @{ status = 'enabled'; verified = $true }
    }
    catch { @{ error = $true; verified = $false; message = if ($_.Exception.Message -like 'Not changed:*') { $_.Exception.Message } else { 'Windows could not confirm restoration of Office logging settings and telemetry tasks. Administrator permission is required; refresh status before retrying.' } } }
}

# ============================================================================
# Privacy: Diagnostic Event Tracing (ETW Sessions) Disable
# ============================================================================
#
# KT: Apply / Probe / dead-code lists used to disagree on which ETW autologgers
# count as "diagnostic tracing". The probe in tweaks/system.ps1 was checking
# WdiContextLog but Apply never touched it — Windows re-enables WdiContextLog
# on sleep/wake (it's tied to DPS), which made the toggle "go off after some
# time" even though everything Apply did touch stayed off. Keep this list as
# the single source of truth and mirror it in tweaks/system.ps1's probe.

$Script:WC_DIAG_ETW_LOGGERS = @(
    'SleepStudy',
    'WiFiSession',
    'WdiContextLog',
    'WdiAutologger',
    'Kernel-Processor-Power',
    'UserModePowerService',
    'NBIFace',
    'RadioMgr',
    'Diagtrack-Listener',
    'LwtNetLog'
)

$Script:WC_DIAG_ETW_TASKS = @(
    @{ Path = '\Microsoft\Windows\Power Efficiency Diagnostics'; Name = 'AnalyzeSystem' },
    @{ Path = '\Microsoft\Windows\DiskDiagnostic'; Name = 'Microsoft-Windows-DiskDiagnosticDataCollector' }
)

# ============================================================================
# KT: Most ETW Autologger keys under HKLM\SYSTEM\...\WMI\Autologger\<NAME> are
# owned by NT SERVICE\TrustedInstaller and grant Administrators only ReadKey.
# A plain `Set-ItemProperty -Force` from an admin shell fails with "Requested
# registry access is not allowed" — the previous implementation swallowed that
# error via -EA SilentlyContinue and reported success anyway, so the toggle
# would appear to work and then revert on the next probe.
#
# To actually write `Start=0`, we have to:
#   1. Enable SeTakeOwnership / SeRestore / SeBackup in our token (admins
#      have these privileges by default but Windows leaves them disabled).
#   2. Take ownership as Administrators.
#   3. Add an Administrators FullControl access rule.
#   4. Write Start.
#   5. Restore the original ACL (which puts the owner back to TrustedInstaller
#      and removes our temporary rule).
# We stop short of re-locking when we can't capture the original ACL — but
# in practice Get-Acl always succeeds when Test-Path does.
# ============================================================================

function _WC-EnsureTokenPrivileges {
    if ($Script:WC_TOKEN_PRIVILEGES_ENABLED) { return }

    if (-not ('WC.TokenPriv' -as [type])) {
        Add-Type -ErrorAction Stop -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
namespace WC {
    public static class TokenPriv {
        [StructLayout(LayoutKind.Sequential, Pack = 1)]
        public struct TokPriv1Luid { public int Count; public long Luid; public int Attr; }
        const int SE_PRIVILEGE_ENABLED    = 0x00000002;
        const int TOKEN_QUERY             = 0x00000008;
        const int TOKEN_ADJUST_PRIVILEGES = 0x00000020;
        [DllImport("kernel32.dll", ExactSpelling = true)]
        static extern IntPtr GetCurrentProcess();
        [DllImport("advapi32.dll", ExactSpelling = true, SetLastError = true)]
        static extern bool OpenProcessToken(IntPtr h, int acc, ref IntPtr phtok);
        [DllImport("advapi32.dll", SetLastError = true)]
        static extern bool LookupPrivilegeValue(string host, string name, ref long pluid);
        [DllImport("advapi32.dll", ExactSpelling = true, SetLastError = true)]
        static extern bool AdjustTokenPrivileges(IntPtr htok, bool disall, ref TokPriv1Luid newst, int len, IntPtr prev, IntPtr relen);
        public static bool Enable(string privilege) {
            IntPtr htok = IntPtr.Zero;
            if (!OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, ref htok)) return false;
            TokPriv1Luid tp = new TokPriv1Luid { Count = 1, Luid = 0, Attr = SE_PRIVILEGE_ENABLED };
            if (!LookupPrivilegeValue(null, privilege, ref tp.Luid)) return false;
            return AdjustTokenPrivileges(htok, false, ref tp, 0, IntPtr.Zero, IntPtr.Zero);
        }
    }
}
"@
    }

    [WC.TokenPriv]::Enable('SeTakeOwnershipPrivilege') | Out-Null
    [WC.TokenPriv]::Enable('SeRestorePrivilege')       | Out-Null
    [WC.TokenPriv]::Enable('SeBackupPrivilege')        | Out-Null

    $Script:WC_TOKEN_PRIVILEGES_ENABLED = $true
}

# Writes a DWord value to a registry key, taking ownership if needed and
# restoring the original ACL afterwards. Returns @{ ok; method; reason; error }
# so callers can report honest counts of what actually changed.
function _WC-SetAutologgerStart {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory)] [string]$Path,
        [Parameter(Mandatory)] [int]$Value
    )
    if (-not (Test-Path $Path)) { return @{ ok = $false; reason = 'missing-key' } }

    # Fast path: many keys allow admin writes outright; skip the ACL dance.
    try {
        Set-ItemProperty -Path $Path -Name 'Start' -Value $Value -Type DWord -Force -ErrorAction Stop
        $writtenValue = (Get-ItemProperty -Path $Path -ErrorAction Stop).PSObject.Properties['Start'].Value
        if ($null -eq $writtenValue -or [int]$writtenValue -ne $Value) {
            return @{ ok = $false; reason = 'write-verification-failed'; error = "Expected Start=$Value, read back $writtenValue." }
        }
        return @{ ok = $true; method = 'direct' }
    } catch {
        # Access denied — fall through to ownership takeover.
    }

    _WC-EnsureTokenPrivileges

    $admins  = New-Object System.Security.Principal.SecurityIdentifier 'S-1-5-32-544'
    $origAcl = $null

    try {
        $origAcl = Get-Acl -Path $Path -ErrorAction Stop

        # 1. Take ownership as Administrators.
        $aclTake = Get-Acl -Path $Path
        $aclTake.SetOwner($admins)
        Set-Acl -Path $Path -AclObject $aclTake -ErrorAction Stop

        # 2. Grant Administrators FullControl temporarily.
        $aclGrant = Get-Acl -Path $Path
        $rule = New-Object System.Security.AccessControl.RegistryAccessRule(
            $admins, 'FullControl', 'Allow'
        )
        $aclGrant.AddAccessRule($rule)
        Set-Acl -Path $Path -AclObject $aclGrant -ErrorAction Stop

        # 3. Write the value.
        Set-ItemProperty -Path $Path -Name 'Start' -Value $Value -Type DWord -Force -ErrorAction Stop
        $writtenValue = (Get-ItemProperty -Path $Path -ErrorAction Stop).PSObject.Properties['Start'].Value
        if ($null -eq $writtenValue -or [int]$writtenValue -ne $Value) {
            throw "Expected Start=$Value, read back $writtenValue."
        }

        # 4. Restore original ACL — this puts the owner back to TrustedInstaller
        #    and removes our temporary FullControl rule. Needs SeRestorePrivilege.
        try { Set-Acl -Path $Path -AclObject $origAcl -ErrorAction Stop } catch { }

        return @{ ok = $true; method = 'ownership-takeover' }
    } catch {
        # Best-effort restore of the original ACL if we got partway through.
        if ($origAcl) {
            try { Set-Acl -Path $Path -AclObject $origAcl -ErrorAction SilentlyContinue } catch { }
        }
        return @{ ok = $false; reason = 'access-denied'; error = $_.Exception.Message }
    }
}

function Disable-DiagnosticEventTracing {
    Assert-IsAdmin
    try {
        $touched = 0
        $failed  = 0
        $missing = 0
        $errors  = [System.Collections.Generic.List[hashtable]]::new()

        # Stopping live sessions is best effort. A service-owned session (for
        # example Diagtrack-Listener under DiagTrack) is recreated by its
        # service, so it is reported, not treated as a failed apply.
        try {
            $sessionResult = _WC-StopDiagnosticEtwSessions
        } catch {
            $sessionResult = @{ ok = $false; remaining = @(); error = $_.Exception.Message }
        }

        foreach ($logger in $Script:WC_DIAG_ETW_LOGGERS) {
            # Disable the autologger so it doesn't restart at next boot.
            $path = "HKLM:\SYSTEM\CurrentControlSet\Control\WMI\Autologger\$logger"
            $r = _WC-SetAutologgerStart -Path $path -Value 0
            if     ($r.ok)                       { $touched++ }
            elseif ($r.reason -eq 'missing-key') { $missing++ }
            else                                 {
                $failed++
                $errors.Add(@{ logger = $logger; operation = 'disable-autologger'; reason = $r.reason; error = $r.error })
            }
        }

        foreach ($t in $Script:WC_DIAG_ETW_TASKS) {
            try {
                $task = @(Get-ScheduledTask -ErrorAction Stop) | Where-Object { $_.TaskPath -eq ($t.Path + '\') -and $_.TaskName -eq $t.Name } | Select-Object -First 1
                if ($task -and "$($task.State)" -ne 'Disabled') {
                    Disable-ScheduledTask -TaskPath $t.Path -TaskName $t.Name -ErrorAction Stop | Out-Null
                }
            } catch {
                $failed++
                $errors.Add(@{ task = "$($t.Path)\$($t.Name)"; operation = 'disable-task'; error = $_.Exception.Message })
            }
        }

        $effective = Get-DiagnosticEventTracingStatus
        if ($effective.error -or -not $effective.disabled) {
            $failed++
            $errors.Add(@{ operation = 'verify-disabled'; error = if ($effective.error) { $effective.message } else { 'Windows still reports diagnostic tracing enabled.' } })
        }
        $stillRunning = @($(if ($effective.error) { $sessionResult.remaining } else { $effective.activeSessions }) | Where-Object { $_ })

        @{
            status         = if ($failed -gt 0) { 'partial' } else { 'disabled' }
            error          = ($failed -gt 0)
            message        = if ($failed -gt 0) { _WC-FormatDiagnosticTracingErrors -Action 'disabled' -Errors $errors } else { $null }
            note           = if ($failed -eq 0 -and $stillRunning.Count -gt 0) {
                "Tracing will not start again at boot. Still running now: $($stillRunning -join ', '). They stop after a restart unless the Windows service that owns them restarts them (Diagtrack-Listener follows the Telemetry setting)."
            } else { $null }
            requiresReboot = ($failed -eq 0 -and $stillRunning.Count -gt 0)
            activeSessions = @($stillRunning)
            loggersTouched = $touched
            loggersFailed  = $failed
            loggersMissing = $missing
            loggersTotal   = $Script:WC_DIAG_ETW_LOGGERS.Count
            errors         = @($errors)
            effectiveState = if ($effective.error) { $null } else { $effective }
            sessionsStopped = $sessionResult.ok
            sessionError   = $sessionResult.error
        }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

function Enable-DiagnosticEventTracing {
    Assert-IsAdmin
    try {
        $touched = 0
        $failed  = 0
        $missing = 0
        $errors  = [System.Collections.Generic.List[hashtable]]::new()
        foreach ($logger in $Script:WC_DIAG_ETW_LOGGERS) {
            $path = "HKLM:\SYSTEM\CurrentControlSet\Control\WMI\Autologger\$logger"
            $r = _WC-SetAutologgerStart -Path $path -Value 1
            if     ($r.ok)                       { $touched++ }
            elseif ($r.reason -eq 'missing-key') { $missing++ }
            else {
                $failed++
                $errors.Add(@{ logger = $logger; operation = 'enable-autologger'; reason = $r.reason; error = $r.error })
            }
        }
        foreach ($t in $Script:WC_DIAG_ETW_TASKS) {
            try {
                $task = @(Get-ScheduledTask -ErrorAction Stop) | Where-Object { $_.TaskPath -eq ($t.Path + '\') -and $_.TaskName -eq $t.Name } | Select-Object -First 1
                if ($task -and "$($task.State)" -eq 'Disabled') {
                    Enable-ScheduledTask -TaskPath $t.Path -TaskName $t.Name -ErrorAction Stop | Out-Null
                }
            } catch {
                $failed++
                $errors.Add(@{ task = "$($t.Path)\$($t.Name)"; operation = 'enable-task'; error = $_.Exception.Message })
            }
        }

        $effective = Get-DiagnosticEventTracingStatus
        if ($effective.error -or $effective.disabled) {
            $failed++
            $errors.Add(@{ operation = 'verify-enabled'; error = if ($effective.error) { $effective.message } else { 'No configured diagnostic tracing source became enabled.' } })
        }
        @{
            status         = if ($failed -gt 0) { 'partial' } else { 'enabled' }
            error          = ($failed -gt 0)
            message        = if ($failed -gt 0) { _WC-FormatDiagnosticTracingErrors -Action 'enabled' -Errors $errors } else { $null }
            loggersTouched = $touched
            loggersFailed  = $failed
            loggersMissing = $missing
            errors         = @($errors)
            effectiveState = if ($effective.error) { $null } else { $effective }
        }
    }
    catch { @{ error = $true; message = $_.Exception.Message } }
}

# The dashboard shows only `message`; without it a failed apply surfaced as
# the bare boolean `error`, which the UI rendered as "could not be confirmed".
function _WC-FormatDiagnosticTracingErrors {
    param([string]$Action, $Errors)
    $parts = @(foreach ($e in @($Errors)) {
        $subject = if ($e.logger) { "$($e.logger) autologger" } elseif ($e.task) { "task $($e.task)" } else { $e.operation }
        $detail = if ($e.error) { $e.error } elseif ($e.reason) { $e.reason } else { 'failed' }
        "${subject}: $detail"
    })
    "Diagnostic tracing was not fully $Action. " + ($parts -join '; ')
}

function _WC-GetActiveDiagnosticEtwSessions {
    $output = @(& logman query -ets 2>$null)
    if ($LASTEXITCODE -ne 0) {
        throw "Unable to read active ETW sessions with logman query -ets (exit code $LASTEXITCODE)."
    }

    $lines = $output -join "`n"
    @($Script:WC_DIAG_ETW_LOGGERS | Where-Object {
        $pattern = '(?m)^\s*' + [regex]::Escape($_) + '\s+'
        [regex]::IsMatch($lines, $pattern, [System.Text.RegularExpressions.RegexOptions]::IgnoreCase)
    })
}

function _WC-StopDiagnosticEtwSessions {
    $activeBefore = _WC-GetActiveDiagnosticEtwSessions
    foreach ($name in $activeBefore) {
        $null = & logman stop $name -ets 2>$null
    }
    $remaining = _WC-GetActiveDiagnosticEtwSessions
    @{
        ok        = ($remaining.Count -eq 0)
        active    = @($activeBefore)
        remaining = @($remaining)
    }
}

# Read-only: returns the same boolean shape the Get-HardeningStatus probe
# computes, but expressed as a standalone function so external callers (and
# debugging) don't need to re-derive the logic.
function Get-DiagnosticEventTracingStatus {
    $offCount = 0
    $present = 0
    $taskOffCount = 0
    $tasksPresent = 0
    $activeSessions = @()
    try {
        foreach ($logger in $Script:WC_DIAG_ETW_LOGGERS) {
            $path = "HKLM:\SYSTEM\CurrentControlSet\Control\WMI\Autologger\$logger"
            if (Test-Path -LiteralPath $path -ErrorAction Stop) {
                $present++
                $properties = Get-ItemProperty -LiteralPath $path -ErrorAction Stop
                $startProperty = $properties.PSObject.Properties['Start']
                $start = if ($startProperty) { $startProperty.Value } else { $null }
                if ($null -eq $start -or [int]$start -eq 0) { $offCount++ }
            } else {
                # A logger that is not configured cannot record events.
                $offCount++
            }
        }

        $installedTasks = @(Get-ScheduledTask -ErrorAction Stop)
        foreach ($taskSpec in $Script:WC_DIAG_ETW_TASKS) {
            $taskPath = $taskSpec.Path + '\'
            $task = $installedTasks | Where-Object { $_.TaskPath -eq $taskPath -and $_.TaskName -eq $taskSpec.Name } | Select-Object -First 1
            if ($task) {
                $tasksPresent++
                if ("$($task.State)" -eq 'Disabled') { $taskOffCount++ }
            } else {
                # A task absent on this Windows edition cannot create a trace.
                $taskOffCount++
            }
        }

        # Live sessions are informational. Windows services recreate their own
        # sessions (DiagTrack restarts Diagtrack-Listener even with Start=0),
        # so requiring zero sessions made the setting impossible to confirm.
        $sessionQueryError = $null
        try { $activeSessions = @(_WC-GetActiveDiagnosticEtwSessions) }
        catch { $sessionQueryError = $_.Exception.Message }

        $disabled = (
            $offCount -eq $Script:WC_DIAG_ETW_LOGGERS.Count -and
            $taskOffCount -eq $Script:WC_DIAG_ETW_TASKS.Count
        )
        @{
            disabled       = $disabled
            loggersOff     = $offCount
            loggersPresent = $present
            loggersTotal   = $Script:WC_DIAG_ETW_LOGGERS.Count
            tasksOff       = $taskOffCount
            tasksPresent   = $tasksPresent
            tasksTotal     = $Script:WC_DIAG_ETW_TASKS.Count
            sessionsActive = $activeSessions.Count
            activeSessions = $activeSessions
            sessionQueryError = $sessionQueryError
        }
    }
    catch {
        @{
            error          = $true
            message        = $_.Exception.Message
            disabled       = $null
            loggersOff     = $offCount
            loggersPresent = $present
            loggersTotal   = $Script:WC_DIAG_ETW_LOGGERS.Count
            tasksOff       = $taskOffCount
            tasksPresent   = $tasksPresent
            tasksTotal     = $Script:WC_DIAG_ETW_TASKS.Count
            sessionsActive = $activeSessions.Count
            activeSessions = $activeSessions
        }
    }
}
