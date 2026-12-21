# ============================================================================
# APPS - UNINSTALLER MODULE
# Specialized uninstallation routines for integrated Windows apps
# ============================================================================

# Edge Stable only. WebView2 lives under Microsoft\EdgeWebView and other apps
# (WinCommander included) depend on it, so it is never searched or targeted.
function Get-EdgeBrowserInstallation {
    param([string[]]$Roots = @(
        "${env:ProgramFiles(x86)}\Microsoft\Edge\Application",
        "$env:ProgramFiles\Microsoft\Edge\Application"
    ))
    foreach ($root in @($Roots | Where-Object { $_ } | Select-Object -Unique)) {
        $executable = Join-Path $root 'msedge.exe'
        if (-not (Test-Path -LiteralPath $executable -PathType Leaf)) { continue }
        $setup = @(Get-ChildItem -Path (Join-Path $root '*\Installer\setup.exe') -ErrorAction SilentlyContinue |
            Sort-Object { $v = $null; if ([version]::TryParse($_.Directory.Parent.Name, [ref]$v)) { $v } else { [version]'0.0' } } -Descending) |
            Select-Object -First 1
        return [pscustomobject]@{
            Root       = $root
            Executable = $executable
            Setup      = if ($setup) { $setup.FullName } else { $null }
        }
    }
    return $null
}

# Edge's setup.exe refuses --force-uninstall unless Windows considers Edge
# uninstallable. The EdgeUpdateDev AllowUninstall value and a legacy-Edge stub
# executable are the two switches current setup builds honour; the experiment
# label can pin the "not uninstallable" decision. Records exactly what it
# created so Restore-EdgeUninstallOverride never deletes pre-existing state
# (on Windows 10 the SystemApps folder holds the real legacy Edge).
function Enable-EdgeUninstallOverride {
    param(
        [string]$DevKeyPath = 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdateDev',
        [string]$ClientStateKeyPath = 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\ClientState\{56EB18F8-B008-4CBD-B6D2-8C97FE7E9062}',
        [string]$StubDirectory = "$env:SystemRoot\SystemApps\Microsoft.MicrosoftEdge_8wekyb3d8bbwe"
    )
    $state = [ordered]@{
        DevKeyPath = $DevKeyPath; CreatedDevKey = $false; SetAllowUninstall = $false
        ClientStateKeyPath = $ClientStateKeyPath; ExperimentLabels = $null
        StubDirectory = $StubDirectory; CreatedStubDirectory = $false; CreatedStubFile = $false
    }
    if (-not (Test-Path -LiteralPath $DevKeyPath)) {
        New-Item -Path $DevKeyPath -Force | Out-Null
        $state.CreatedDevKey = $true
    }
    if ($null -eq (Get-ItemProperty -LiteralPath $DevKeyPath -Name 'AllowUninstall' -ErrorAction SilentlyContinue)) {
        New-ItemProperty -LiteralPath $DevKeyPath -Name 'AllowUninstall' -Value '' -PropertyType String -Force | Out-Null
        $state.SetAllowUninstall = $true
    }
    $labels = Get-ItemProperty -LiteralPath $ClientStateKeyPath -Name 'experiment_control_labels' -ErrorAction SilentlyContinue
    if ($null -ne $labels) {
        $state.ExperimentLabels = [string]$labels.experiment_control_labels
        Remove-ItemProperty -LiteralPath $ClientStateKeyPath -Name 'experiment_control_labels' -ErrorAction Stop
    }
    $stubFile = Join-Path $StubDirectory 'MicrosoftEdge.exe'
    if (-not (Test-Path -LiteralPath $StubDirectory)) {
        New-Item -ItemType Directory -Path $StubDirectory -Force | Out-Null
        $state.CreatedStubDirectory = $true
    }
    if (-not (Test-Path -LiteralPath $stubFile)) {
        New-Item -ItemType File -Path $stubFile | Out-Null
        $state.CreatedStubFile = $true
    }
    return [pscustomobject]$state
}

function Restore-EdgeUninstallOverride {
    param([Parameter(Mandatory)]$State)
    if ($State.CreatedStubFile) {
        Remove-Item -LiteralPath (Join-Path $State.StubDirectory 'MicrosoftEdge.exe') -Force -ErrorAction SilentlyContinue
    }
    if ($State.CreatedStubDirectory -and -not (Get-ChildItem -LiteralPath $State.StubDirectory -Force -ErrorAction SilentlyContinue)) {
        Remove-Item -LiteralPath $State.StubDirectory -Force -ErrorAction SilentlyContinue
    }
    if ($State.CreatedDevKey) {
        Remove-Item -LiteralPath $State.DevKeyPath -Recurse -Force -ErrorAction SilentlyContinue
    }
    elseif ($State.SetAllowUninstall) {
        Remove-ItemProperty -LiteralPath $State.DevKeyPath -Name 'AllowUninstall' -ErrorAction SilentlyContinue
    }
    # Only restore the label when Edge survived; a removed Edge drops this key.
    if ($null -ne $State.ExperimentLabels -and (Test-Path -LiteralPath $State.ClientStateKeyPath)) {
        New-ItemProperty -LiteralPath $State.ClientStateKeyPath -Name 'experiment_control_labels' -Value $State.ExperimentLabels -PropertyType String -Force -ErrorAction SilentlyContinue | Out-Null
    }
}

# Chromium installer statuses that Edge's setup.exe returns as its exit code.
function Get-EdgeUninstallFailureReason {
    param([AllowNull()][Nullable[int]]$ExitCode, [switch]$TimedOut)
    if ($TimedOut) { return 'the Edge uninstaller did not finish within 10 minutes and was stopped' }
    switch ($ExitCode) {
        14 { return 'the Edge uninstaller reported insufficient rights' }
        16 { return 'Edge was still running; close every Edge window and try again' }
        20 { return 'the Edge uninstaller reported that the uninstall failed' }
        21 { return 'the Edge uninstaller cancelled the uninstall' }
    }
    return "the Edge uninstaller exited with code $ExitCode without removing Edge; Windows may be blocking Edge removal on this edition or region"
}

# Remove Microsoft Edge (Stable, system-level) and report what Windows shows
# afterwards. Success means msedge.exe is gone, not that setup.exe returned.
function Invoke-RemoveEdge {
    param([int]$SettleSeconds = 15)
    Assert-IsAdmin
    try {
        $edge = Get-EdgeBrowserInstallation
        if ($null -eq $edge) {
            return @{ status = 'not-installed'; installed = $false }
        }
        if (-not $edge.Setup) {
            return @{ error = $true; installed = $true; message = "Microsoft Edge is installed, but its uninstaller (setup.exe) was not found under $($edge.Root)." }
        }

        # Exact name: msedgewebview2 processes belong to WebView2 hosts and stay.
        Get-Process -Name 'msedge' -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue

        $override = Enable-EdgeUninstallOverride
        try {
            $run = Invoke-WcProcessWithTimeout -FilePath $edge.Setup -TimeoutSeconds 600 -Arguments @(
                '--uninstall', '--msedge', '--channel=stable', '--system-level',
                '--verbose-logging', '--force-uninstall', '--delete-profile'
            )
        }
        finally {
            Restore-EdgeUninstallOverride -State $override
        }

        # setup.exe can exit while its file deletion is still finishing.
        $deadline = (Get-Date).AddSeconds([Math]::Min([Math]::Max($SettleSeconds, 0), 15))
        while ((Get-EdgeBrowserInstallation) -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }

        if ($null -eq (Get-EdgeBrowserInstallation)) {
            return @{ status = 'removed'; installed = $false; exitCode = $run.ExitCode }
        }
        $reason = Get-EdgeUninstallFailureReason -ExitCode $run.ExitCode -TimedOut:$run.TimedOut
        return @{ error = $true; installed = $true; exitCode = $run.ExitCode; message = "Microsoft Edge is still installed: $reason." }
    }
    catch {
        return @{ error = $true; message = "Microsoft Edge could not be removed: $($_.Exception.Message)" }
    }
}

# Stops the uninstaller from deleting the user's synced folder while it runs.
# -Remove lifts it with /remove:d; /grant would leave the deny entry in place.
function Set-OneDriveDeleteGuard {
    param([string]$Path, [switch]$Remove)
    if (-not $Path -or -not (Test-Path -LiteralPath $Path)) { return }
    $administrators = '*S-1-5-32-544'
    if ($Remove) { icacls $Path /remove:d $administrators | Out-Null }
    else { icacls $Path /deny "${administrators}:(D,DC)" | Out-Null }
}

# Surgical Removal of Microsoft OneDrive
function Invoke-RemoveOneDrive {
    Assert-IsAdmin
    try {
        # 1. Protect the synced folder from the uninstaller
        Set-OneDriveDeleteGuard -Path $Env:OneDrive

        Write-Host "Uninstalling OneDrive..."
        $oneDriveSetup = @(
            "$env:SystemRoot\System32\OneDriveSetup.exe",
            "$env:SystemRoot\SysWOW64\OneDriveSetup.exe"
        ) | Where-Object { Test-Path $_ } | Select-Object -First 1
        
        if ($oneDriveSetup) {
            Start-Process $oneDriveSetup -ArgumentList '/uninstall' -Wait
        }
        
        # 2. Kill associated processes
        Write-Host "Stopping residual processes..."
        Stop-Process -Name "FileCoAuth", "OneDrive" -ErrorAction SilentlyContinue
        
        # 3. Cleanup residual folders
        $folders = @(
            "$env:LocalAppData\Microsoft\OneDrive",
            "C:\ProgramData\Microsoft OneDrive",
            "C:\OneDriveTemp"
        )
        foreach ($folder in $folders) {
            if (Test-Path $folder) { Invoke-7Erase -Path $folder -Type File }
        }
        
        # 4. Remove sidebar icon (CLSID)
        $clsidPath = "HKCU:\Software\Classes\CLSID\{018D5C66-4533-4307-9B53-224DE2ED1FE6}"
        if (Test-Path $clsidPath) { Invoke-7Erase -Path $clsidPath -Type Registry }

        Restart-Explorer -AllUsers | Out-Null
        @{ status = 'removed' }
    }
    catch {
        Restart-Explorer -AllUsers | Out-Null
        @{ error = $true; message = "Failed to remove OneDrive: $($_.Exception.Message)" }
    }
    finally {
        # 5. Lift the guard from step 1 on every exit path.
        Set-OneDriveDeleteGuard -Path $Env:OneDrive -Remove
    }
}

# Check if Microsoft Edge is installed
function Test-EdgeInstalled {
    return @{ installed = $null -ne (Get-EdgeBrowserInstallation) }
}

# Check if Microsoft OneDrive is installed
function Test-OneDriveInstalled {
    $oneDriveSetup = @(
        "$env:SystemRoot\System32\OneDriveSetup.exe",
        "$env:SystemRoot\SysWOW64\OneDriveSetup.exe"
    ) | Where-Object { Test-Path $_ } | Select-Object -First 1
    return @{ installed = $null -ne $oneDriveSetup }
}

# Returns native, locally installed icons for the integrated Windows-extra
# actions. These are deliberately resolved from the executable/AppX package,
# not downloaded or guessed from a public icon service.
function Get-DebloatWindowsIconData {
    try {
        $icons = @{}
        $edgeExe = @(
            "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe",
            "$env:ProgramFiles\Microsoft\Edge\Application\msedge.exe"
        ) | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf -ErrorAction SilentlyContinue) } | Select-Object -First 1
        if ($edgeExe) { $icons.edge = Get-WcExecutableIconData -SourcePath $edgeExe -CacheKey 'debloat-edge' }

        $oneDriveExe = @(
            "$env:LOCALAPPDATA\Microsoft\OneDrive\OneDrive.exe",
            "$env:ProgramFiles\Microsoft OneDrive\OneDrive.exe"
        ) | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf -ErrorAction SilentlyContinue) } | Select-Object -First 1
        if ($oneDriveExe) { $icons.onedrive = Get-WcExecutableIconData -SourcePath $oneDriveExe -CacheKey 'debloat-onedrive' }

        $teamsPackage = @(
            Get-AppxPackage -Name 'MSTeams' -ErrorAction SilentlyContinue
            Get-AppxPackage -Name 'MicrosoftTeams' -ErrorAction SilentlyContinue
            Get-AppxPackage -Name 'MSTeams' -AllUsers -ErrorAction SilentlyContinue
            Get-AppxPackage -Name 'MicrosoftTeams' -AllUsers -ErrorAction SilentlyContinue
        ) | Where-Object { $_ -and $_.InstallLocation } | Select-Object -First 1
        if ($teamsPackage) { $icons.teams = Get-WcAppxIconData -Package $teamsPackage }

        $copilotPackage = @(
            Get-AppxPackage -Name 'Microsoft.Copilot' -ErrorAction SilentlyContinue
            Get-AppxPackage -Name 'Microsoft.Windows.Copilot' -ErrorAction SilentlyContinue
            Get-AppxPackage -Name '*Copilot*' -ErrorAction SilentlyContinue
        ) | Where-Object { $_ -and $_.InstallLocation } | Select-Object -First 1
        if ($copilotPackage) { $icons.'copilot-ai' = Get-WcAppxIconData -Package $copilotPackage }

        return @{ icons = $icons }
    }
    catch { return @{ icons = @{} } }
}

# ============================================================================
# NEW: Microsoft Teams Removal
# ============================================================================

function Remove-MicrosoftTeams {
    Assert-IsAdmin
    try {
        $removed = $false

        # 1. Remove new Teams (MSIX / AppX)
        Get-AppxPackage -Name "MSTeams" -AllUsers -ErrorAction SilentlyContinue | ForEach-Object {
            Remove-AppxPackage -Package $_.PackageFullName -AllUsers -ErrorAction SilentlyContinue
            $removed = $true
        }
        Get-AppxPackage -Name "MicrosoftTeams" -AllUsers -ErrorAction SilentlyContinue | ForEach-Object {
            Remove-AppxPackage -Package $_.PackageFullName -AllUsers -ErrorAction SilentlyContinue
            $removed = $true
        }

        # 2. Deprovision to block reinstall
        Get-AppxProvisionedPackage -Online -ErrorAction SilentlyContinue |
            Where-Object { $_.PackageName -like "MSTeams*" -or $_.PackageName -like "MicrosoftTeams*" } |
            ForEach-Object {
                Remove-AppxProvisionedPackage -Online -PackageName $_.PackageName -ErrorAction SilentlyContinue | Out-Null
                $removed = $true
            }

        # 3. Remove classic Teams (machine-wide installer)
        $teamsPath = "${env:ProgramFiles(x86)}\Microsoft\Teams\Update.exe"
        if (Test-Path $teamsPath) {
            Start-Process $teamsPath -ArgumentList '--uninstall -s' -Wait -NoNewWindow -ErrorAction SilentlyContinue
            $removed = $true
        }

        # 4. Remove per-user classic Teams
        $localTeams = "$env:LOCALAPPDATA\Microsoft\Teams\Update.exe"
        if (Test-Path $localTeams) {
            Start-Process $localTeams -ArgumentList '--uninstall -s' -Wait -NoNewWindow -ErrorAction SilentlyContinue
            $removed = $true
        }

        # 5. Add deprovisioning registry keys
        $deprovBase = "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Appx\AppxAllUserStore\Deprovisioned"
        @("MSTeams_8wekyb3d8bbwe", "MicrosoftTeams_8wekyb3d8bbwe") | ForEach-Object {
            $dp = "$deprovBase\$_"
            if (!(Test-Path $dp)) { New-Item -Path $dp -Force | Out-Null }
        }

        # 6. Prevent Teams from reinstalling via Chat icon policy. Last, so a
        # Group Policy refusal does not skip the steps above.
        $chatPath = "HKLM:\SOFTWARE\Policies\Microsoft\Windows\Windows Chat"
        Set-RegistryValueSafe -Path $chatPath -Name "ChatIcon" -Value 3 -Type DWord

        @{ status = if ($removed) { 'removed' } else { 'not_found' } }
    }
    catch {
        @{ error = $true; message = "Failed to remove Teams: $($_.Exception.Message)" }
    }
}

# ============================================================================
# APPX DEBLOAT
# Lists, removes, restores, and deprovisions Store/MSIX apps locally in Free.
# ============================================================================

function Test-AppxPackageHasInstalledUser {
    param([Parameter(Mandatory = $true)]$Package)
    foreach ($info in @($Package.PackageUserInformation)) {
        $state = $null
        try { $state = [string]$info.InstallState } catch {}
        if ($state -eq "Installed") { return $true }
        $text = [string]$info
        if ($text -match ":\s*Installed\s*$") { return $true }
    }
    return $false
}

function Get-InstalledAppxInventory {
    try {
        $provisioned = @{}
        try {
            Get-AppxProvisionedPackage -Online -ErrorAction SilentlyContinue | ForEach-Object {
                if ($_.DisplayName) { $provisioned[$_.DisplayName] = $_ }
            }
        } catch {}

        $installed = @{}
        Get-AppxPackage -ErrorAction SilentlyContinue | ForEach-Object {
            if ($_.Name) { $installed[$_.Name] = $_ }
        }
        try {
            Get-AppxPackage -AllUsers -ErrorAction SilentlyContinue | ForEach-Object {
                if (-not $_.Name -or $installed.ContainsKey($_.Name)) { return }
                if ((Test-AppxPackageHasInstalledUser -Package $_) -or $provisioned.ContainsKey($_.Name)) {
                    $installed[$_.Name] = $_
                }
            }
        } catch {}

        $apps = @($installed.Values | Sort-Object Name | ForEach-Object {
            @{
                name            = $_.Name
                packageFullName = $_.PackageFullName
                version         = [string]$_.Version
                publisher       = $_.Publisher
                isProvisioned   = $provisioned.ContainsKey($_.Name)
                iconData        = Get-WcAppxIconData -Package $_
            }
        })

        foreach ($name in ($provisioned.Keys | Sort-Object)) {
            if ($installed.ContainsKey($name)) { continue }
            $pkg = $provisioned[$name]
            $apps += @{
                name            = $name
                packageFullName = $pkg.PackageName
                version         = [string]$pkg.Version
                publisher       = $pkg.PublisherId
                isProvisioned   = $true
                iconData        = $null
            }
        }
        return @{ apps = $apps }
    }
    catch {
        return @{ error = $true; message = "Get-InstalledAppxInventory failed: $($_.Exception.Message)" }
    }
}

function Remove-AppxByName {
    param([Parameter(Mandatory = $true)][string]$Name)
    if ([string]::IsNullOrWhiteSpace($Name)) {
        return @{ error = $true; status = "invalid_name"; message = "Remove-AppxByName requires a non-empty package name." }
    }
    Assert-IsAdmin
    try {
        $attempted = $false
        $errors = New-Object System.Collections.Generic.List[string]
        $seenPackages = @{}

        Get-AppxPackage -Name $Name -ErrorAction SilentlyContinue | ForEach-Object {
            if ($_.PackageFullName) { $seenPackages[$_.PackageFullName] = $_ }
            try {
                Remove-AppxPackage -Package $_.PackageFullName -ErrorAction Stop
                $attempted = $true
            }
            catch {
                $errors.Add("current-user:$($_.PackageFullName): $($_.Exception.Message)")
            }
        }

        Get-AppxPackage -AllUsers -Name $Name -ErrorAction SilentlyContinue | ForEach-Object {
            if ($_.PackageFullName) { $seenPackages[$_.PackageFullName] = $_ }
            try {
                Remove-AppxPackage -Package $_.PackageFullName -AllUsers -ErrorAction Stop
                $attempted = $true
            }
            catch {
                $errors.Add("all-users:$($_.PackageFullName): $($_.Exception.Message)")
            }
        }

        Get-AppxProvisionedPackage -Online -ErrorAction SilentlyContinue |
            Where-Object { $_.DisplayName -eq $Name -or $_.PackageName -like "$Name*" } |
            ForEach-Object {
                try {
                    Remove-AppxProvisionedPackage -Online -PackageName $_.PackageName -ErrorAction Stop | Out-Null
                    $attempted = $true
                }
                catch {
                    $errors.Add("provisioned:$($_.PackageName): $($_.Exception.Message)")
            }
        }

        # KT: Some inbox apps remain in an all-users "Staged" state under
        # S-1-5-18 even after normal removal. Retry exact PackageFullName
        # values gathered before deprovisioning so we do not report success
        # while Get-AppxPackage -AllUsers still sees the staged package.
        foreach ($pkg in $seenPackages.Keys) {
            if ([string]::IsNullOrWhiteSpace($pkg)) { continue }
            try {
                Remove-AppxPackage -Package $pkg -AllUsers -ErrorAction Stop
                $attempted = $true
            }
            catch {
                $errors.Add("staged:${pkg}: $($_.Exception.Message)")
            }
        }

        $remainingInstalled = @()
        Get-AppxPackage -Name $Name -ErrorAction SilentlyContinue | ForEach-Object {
            $remainingInstalled += $_.PackageFullName
        }
        try {
            Get-AppxPackage -AllUsers -Name $Name -ErrorAction SilentlyContinue | ForEach-Object {
                if (
                    (Test-AppxPackageHasInstalledUser -Package $_) -and
                    $remainingInstalled -notcontains $_.PackageFullName
                ) {
                    $remainingInstalled += $_.PackageFullName
                }
            }
        } catch {}

        $remainingProvisioned = @()
        Get-AppxProvisionedPackage -Online -ErrorAction SilentlyContinue |
            Where-Object { $_.DisplayName -eq $Name -or $_.PackageName -like "$Name*" } |
            ForEach-Object { $remainingProvisioned += $_.PackageName }

        if ($remainingInstalled.Count -gt 0 -or $remainingProvisioned.Count -gt 0) {
            return @{
                error                = $true
                status               = "failed"
                name                 = $Name
                message              = "AppX package '$Name' is still present after removal."
                attempted            = $attempted
                errors               = @($errors)
                remainingInstalled   = @($remainingInstalled)
                remainingProvisioned = @($remainingProvisioned)
            }
        }

        @{ status = if ($attempted) { "removed" } else { "not_found" }; name = $Name; errors = @($errors) }
    }
    catch {
        @{ error = $true; message = "Remove-AppxByName failed for '$Name': $($_.Exception.Message)" }
    }
}

function Restore-AppxByName {
    param([Parameter(Mandatory = $true)][string]$Name)
    Assert-IsAdmin
    try {
        $restored = $false
        Get-AppxPackage -AllUsers -Name $Name -ErrorAction SilentlyContinue | ForEach-Object {
            $manifest = Join-Path $_.InstallLocation "AppXManifest.xml"
            if (Test-Path -LiteralPath $manifest) {
                Add-AppxPackage -DisableDevelopmentMode -Register $manifest -ErrorAction Continue
                $restored = $true
            }
        }
        @{ status = if ($restored) { "restored" } else { "not_found" }; name = $Name }
    }
    catch {
        @{ error = $true; message = "Restore-AppxByName failed for '$Name': $($_.Exception.Message)" }
    }
}

function Set-AppxDeprovisioned {
    param([Parameter(Mandatory = $true)][string]$Name)
    Assert-IsAdmin
    try {
        $removed = $false
        Get-AppxProvisionedPackage -Online -ErrorAction SilentlyContinue |
            Where-Object { $_.DisplayName -eq $Name -or $_.PackageName -like "$Name*" } |
            ForEach-Object {
                Remove-AppxProvisionedPackage -Online -PackageName $_.PackageName -ErrorAction Continue | Out-Null
                $removed = $true
            }
        @{ status = if ($removed) { "deprovisioned" } else { "not_found" }; name = $Name }
    }
    catch {
        @{ error = $true; message = "Set-AppxDeprovisioned failed for '$Name': $($_.Exception.Message)" }
    }
}

function Get-TeamsStatus {
    try {
        # Check current user first (no elevation required)
        $msix = Get-AppxPackage -Name "MSTeams" -ErrorAction SilentlyContinue
        $legacy = Get-AppxPackage -Name "MicrosoftTeams" -ErrorAction SilentlyContinue
        # Also try -AllUsers if running elevated (fails silently otherwise)
        if (-not $msix) { $msix = Get-AppxPackage -Name "MSTeams" -AllUsers -ErrorAction SilentlyContinue }
        if (-not $legacy) { $legacy = Get-AppxPackage -Name "MicrosoftTeams" -AllUsers -ErrorAction SilentlyContinue }
        # Classic desktop installer
        $classicPath = "${env:ProgramFiles(x86)}\Microsoft\Teams\current\Teams.exe"
        $hasClassic = Test-Path $classicPath
        # Per-user install
        $hasLocalUser = Test-Path "$env:LOCALAPPDATA\Microsoft\Teams\Update.exe"
        # KT: Windows 11 pre-registers the "MicrosoftTeams"/"MSTeams" (Chat icon)
        # AppX package on essentially every machine by default, whether or not
        # the user ever opened it - a bare Get-AppxPackage match can't tell that
        # empty default shell apart from a real install (this is why Office-only
        # machines were reporting Teams as "installed" with nothing to remove).
        # A genuinely-used client has its app payload actually downloaded under
        # InstallLocation (100+ MB); the untouched default shell is only a
        # manifest + a small stub. Require a real-app-sized footprint before
        # counting the AppX match as an actual install.
        $hasRealMsix = (Test-AppxPackageHasRealPayload $msix) -or (Test-AppxPackageHasRealPayload $legacy)
        @{ installed = ($hasRealMsix -or $hasClassic -or $hasLocalUser) }
    }
    catch {
        @{ installed = $false }
    }
}

# Distinguishes a real, downloaded AppX install from Windows 11's default
# pre-registered shell package (manifest-only, a few hundred KB) by checking
# the on-disk footprint under InstallLocation. See Get-TeamsStatus above.
function Test-AppxPackageHasRealPayload {
    param($Packages)
    foreach ($pkg in @($Packages)) {
        if (-not $pkg -or -not $pkg.InstallLocation) { continue }
        if (-not (Test-Path $pkg.InstallLocation)) { continue }
        $size = (Get-ChildItem -LiteralPath $pkg.InstallLocation -Recurse -File -ErrorAction SilentlyContinue |
            Measure-Object -Property Length -Sum).Sum
        if ($size -gt 20MB) { return $true }
    }
    return $false
}
