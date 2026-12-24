[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$SharedExecutable,

    # A full uninstall must not retarget shortcuts to an executable that is
    # about to be removed or delete profile data.
    [switch]$Uninstall
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# Only old launch payloads/routes are touched. Per-profile store, logs,
# file-search, caches, and encrypted *.dat settings remain user-owned.

$shared = [IO.Path]::GetFullPath($SharedExecutable)
if (-not (Test-Path -LiteralPath $shared -PathType Leaf)) {
    throw "The shared WinCommander executable is missing: $shared"
}

$canonicalRunValueNames = @('WinCommander', 'WinCommander Free', 'WinCommander Pro')
$runValueNames = @($canonicalRunValueNames) + @($canonicalRunValueNames | ForEach-Object { "${_}__SystemCache"; "${_}__WC_Hidden" })
$systemProfileSids = @('S-1-5-18', 'S-1-5-19', 'S-1-5-20')
$shell = New-Object -ComObject WScript.Shell
$summary = [ordered]@{ profiles = 0; runValuesRemoved = 0; startupShortcutsRemoved = 0; shortcutsUpdated = 0; staleFilesRemoved = 0; registryHivesDeferred = 0; reparsePointsRefused = 0; failures = 0 }
# Only the account running setup may have whole legacy payload folders removed.
# In every other profile this elevated script deletes nothing but the two known
# executables, because that profile's owner controls every path below it.
$installerSid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$failureMessages = [System.Collections.Generic.List[string]]::new()

function Get-OptionalRegistryValue([string]$Path, [string]$Name) {
    if (-not (Test-Path -LiteralPath $Path)) { return $null }
    $key = Get-Item -LiteralPath $Path -ErrorAction Stop
    try {
        # REG_EXPAND_SZ must be resolved for the profile being migrated, not
        # for the administrator who supplied credentials to setup.
        return $key.GetValue($Name, $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    } finally { $key.Close() }
}

function Expand-ProfileEnvironment([string]$Value, [string]$ProfilePath) {
    if (-not [string]::IsNullOrWhiteSpace($ProfilePath)) {
        $variables = @{
            USERPROFILE = $ProfilePath
            LOCALAPPDATA = Join-Path $ProfilePath 'AppData\Local'
            APPDATA = Join-Path $ProfilePath 'AppData\Roaming'
        }
        $Value = [regex]::Replace($Value, '(?i)%(USERPROFILE|LOCALAPPDATA|APPDATA)%', {
            param($match)
            return $variables[$match.Groups[1].Value]
        })
    }
    return [Environment]::ExpandEnvironmentVariables($Value)
}

function Test-OwnedExecutablePath([AllowNull()][string]$Path, [string[]]$OwnedPaths, [string]$ProfilePath = '') {
    if ([string]::IsNullOrWhiteSpace($Path)) { return $false }
    try {
        $resolved = [IO.Path]::GetFullPath((Expand-ProfileEnvironment $Path $ProfilePath))
        return @($OwnedPaths | Where-Object { [string]::Equals($_, $resolved, [StringComparison]::OrdinalIgnoreCase) }).Count -gt 0
    } catch {
        return $false
    }
}

function Test-OwnedExecutableCommand([AllowNull()][string]$Command, [string[]]$OwnedPaths, [string]$ProfilePath = '') {
    if ([string]::IsNullOrWhiteSpace($Command)) { return $false }
    $expanded = (Expand-ProfileEnvironment $Command $ProfilePath).Trim()
    $match = [regex]::Match($expanded, '^\s*(?:"(?<path>[^"]+)"|(?<path>[^\s]+))(?=\s|$)')
    return $match.Success -and (Test-OwnedExecutablePath $match.Groups['path'].Value $OwnedPaths $ProfilePath)
}

function Remove-OwnedRunValues([string[]]$Paths, [string[]]$OwnedPaths, [string]$ProfilePath = '') {
    $removed = 0
    foreach ($path in $Paths) {
        foreach ($name in $runValueNames) {
            $value = Get-OptionalRegistryValue $path $name
            if ($null -ne $value -and (Test-OwnedExecutableCommand ([string]$value) $OwnedPaths $ProfilePath)) {
                Remove-ItemProperty -LiteralPath $path -Name $name -ErrorAction Stop
                $removed++
            }
        }
    }
    return $removed
}

# Another account controls everything inside its profile, so a junction or
# symbolic link there could redirect this elevated script anywhere. Every
# component from the trust root down to the target is checked immediately
# before each operation, and the operation is refused if any is a reparse
# point. Returns $false when the path does not exist.
function Test-NoReparsePoint([string]$TrustRoot, [string]$Path) {
    $root = [IO.Path]::GetFullPath($TrustRoot).TrimEnd('\')
    $full = [IO.Path]::GetFullPath($Path).TrimEnd('\')
    if (-not [string]::Equals($full, $root, [StringComparison]::OrdinalIgnoreCase) -and
        -not $full.StartsWith($root + '\', [StringComparison]::OrdinalIgnoreCase)) {
        throw "Path is outside its expected root: $full"
    }
    $current = $root
    $components = @($full.Substring($root.Length).Split([char]'\', [StringSplitOptions]::RemoveEmptyEntries))
    for ($index = -1; $index -lt $components.Count; $index++) {
        if ($index -ge 0) { $current = $current + '\' + $components[$index] }
        if (-not (Test-Path -LiteralPath $current)) { return $false }
        $attributes = [IO.File]::GetAttributes($current)
        if ($attributes -band [IO.FileAttributes]::ReparsePoint) {
            $script:summary.reparsePointsRefused++
            throw [IO.IOException]::new("Refused a junction or symbolic link at $current")
        }
    }
    return $true
}

# Depth-first listing that never descends into, or returns, a reparse point.
function Get-ShortcutFiles([string]$TrustRoot, [string]$Root) {
    if (-not (Test-NoReparsePoint $TrustRoot $Root)) { return }
    $pending = [Collections.Generic.Stack[string]]::new()
    $pending.Push($Root)
    while ($pending.Count -gt 0) {
        foreach ($item in @(Get-ChildItem -LiteralPath $pending.Pop() -Force -ErrorAction Stop)) {
            if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { $script:summary.reparsePointsRefused++; continue }
            if ($item.PSIsContainer) { $pending.Push($item.FullName) }
            elseif ($item.Extension -ieq '.lnk') { $item.FullName }
        }
    }
}

function Remove-OwnedStartupShortcuts([string]$TrustRoot, [string]$Root, [string[]]$OwnedPaths, [string]$ProfilePath = '') {
    $removed = 0
    foreach ($path in @(Get-ShortcutFiles $TrustRoot $Root)) {
        $shortcut = $shell.CreateShortcut($path)
        if ((Test-OwnedExecutablePath $shortcut.TargetPath $OwnedPaths $ProfilePath) -and (Test-NoReparsePoint $TrustRoot $path)) {
            Remove-Item -LiteralPath $path -Force -ErrorAction Stop
            $removed++
        }
    }
    return $removed
}

function Update-LegacyShortcuts([string]$TrustRoot, [string]$Root, [string]$StartupRoot, [string[]]$LegacyExecutables, [string]$ProfilePath = '') {
    $updated = 0
    foreach ($path in @(Get-ShortcutFiles $TrustRoot $Root)) {
        if ($path.StartsWith($StartupRoot, [StringComparison]::OrdinalIgnoreCase)) { continue }
        $shortcut = $shell.CreateShortcut($path)
        if ((Test-OwnedExecutablePath $shortcut.TargetPath $LegacyExecutables $ProfilePath) -and (Test-NoReparsePoint $TrustRoot $path)) {
            $shortcut.TargetPath = $shared
            $shortcut.WorkingDirectory = Split-Path -Parent $shared
            $shortcut.IconLocation = "$shared,0"
            $shortcut.Save()
            $updated++
        }
    }
    return $updated
}

# Bottom-up removal of the setup account's own legacy payload folder. Each
# entry is deleted individually (never Remove-Item -Recurse, which follows
# junctions on Windows PowerShell) after its full path is re-checked.
function Remove-PayloadDirectory([string]$TrustRoot, [string]$Directory) {
    if (-not (Test-NoReparsePoint $TrustRoot $Directory)) { return 0 }
    $removed = 0
    foreach ($item in @(Get-ChildItem -LiteralPath $Directory -Force -ErrorAction Stop)) {
        if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
            $script:summary.reparsePointsRefused++
            throw [IO.IOException]::new("Refused a junction or symbolic link at $($item.FullName)")
        }
        if ($item.PSIsContainer) { $removed += Remove-PayloadDirectory $TrustRoot $item.FullName; continue }
        if (Test-NoReparsePoint $TrustRoot $item.FullName) {
            Remove-Item -LiteralPath $item.FullName -Force -ErrorAction Stop
            $removed++
        }
    }
    if (Test-NoReparsePoint $TrustRoot $Directory) { Remove-Item -LiteralPath $Directory -Force -ErrorAction Stop }
    return $removed
}

function Test-ReparseRefusal([object]$Failure) {
    $exception = if ($Failure -is [System.Management.Automation.ErrorRecord]) { $Failure.Exception } else { $Failure }
    return $exception -is [IO.IOException] -and $exception.Message.StartsWith('Refused a junction or symbolic link', [StringComparison]::Ordinal)
}

function Test-ProfileHiveUnavailable([object]$Failure) {
    # A different account's NTUSER.DAT can be actively in use or protected
    # from this elevated installer. Do not take ownership or weaken its ACL
    # merely to clean an optional legacy launch value. The account's packaged
    # app cleans its own exact owned routes at its next normal launch.
    $exception = $null
    if ($Failure -is [System.Management.Automation.ErrorRecord]) {
        $exception = $Failure.Exception
    } elseif ($Failure -is [System.Exception]) {
        $exception = $Failure
    }
    while ($null -ne $exception) {
        if ($exception -is [System.UnauthorizedAccessException] -or $exception.HResult -in @(-2147024891, -2147024864)) {
            return $true
        }
        $exception = $exception.InnerException
    }
    # Some registry-provider and reg.exe errors have no usable HRESULT. These
    # are the two normal forms for a foreign hive that is unavailable now.
    return ([string]$Failure) -match '(?i)\baccess\s+(is\s+)?denied\b|\bsharing\s+violation\b|\bbeing\s+used\s+by\s+another\s+process\b'
}

function Invoke-ProfileHive($Profile, [scriptblock]$Action) {
    $sid = [string]$Profile.Sid
    $loadedRoot = "Registry::HKEY_USERS\$sid"
    try {
        if (Test-Path -LiteralPath $loadedRoot -ErrorAction Stop) {
            try {
                $null = & $Action $loadedRoot
                return $true
            } catch {
                if (Test-ProfileHiveUnavailable $_) { return $false }
                throw
            }
        }
    } catch {
        if (Test-ProfileHiveUnavailable $_) { return $false }
        throw
    }

    # Offline hive mounts can outlive a failed installer and block every retry.
    # Only use canonical Windows-loaded SID roots. Leave old temporary mounts
    # untouched; this account's normal app launch cleans its own Run values.
    return $false
}

try {
    $profiles = @(
        Get-ItemProperty -Path 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList\*' -ErrorAction Stop |
            ForEach-Object {
                $sid = [string]$_.PSChildName
                $path = [Environment]::ExpandEnvironmentVariables([string]$_.ProfileImagePath)
                if ($sid -and $sid -notin $systemProfileSids -and $path -and (Test-Path -LiteralPath $path -PathType Container)) {
                    [pscustomobject]@{ Sid = $sid; Path = [IO.Path]::GetFullPath($path) }
                }
            } |
            Sort-Object -Property Path -Unique
    )
} catch {
    throw "Could not enumerate Windows user profiles for WinCommander launch cleanup: $($_.Exception.Message)"
}

$allOwnedPaths = @($shared)
foreach ($profile in $profiles) {
    $allOwnedPaths += Join-Path $profile.Path 'AppData\Local\WinCommander\wincommander-free.exe'
    $allOwnedPaths += Join-Path $profile.Path 'AppData\Local\Programs\WinCommander\wincommander-free.exe'
}
$allOwnedPaths = @($allOwnedPaths | ForEach-Object { [IO.Path]::GetFullPath($_) } | Sort-Object -Unique)

foreach ($profile in $profiles) {
    $summary.profiles++
    $legacyRoots = @(
        (Join-Path $profile.Path 'AppData\Local\WinCommander'),
        (Join-Path $profile.Path 'AppData\Local\Programs\WinCommander')
    )
    $legacyExecutables = @($legacyRoots | ForEach-Object { Join-Path $_ 'wincommander-free.exe' })
    $ownedPaths = @($shared) + $legacyExecutables
    $startupRoot = Join-Path $profile.Path 'AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup'

    try {
        $summary.startupShortcutsRemoved += Remove-OwnedStartupShortcuts $profile.Path $startupRoot $ownedPaths $profile.Path
        if (-not $Uninstall) {
            $summary.shortcutsUpdated += Update-LegacyShortcuts $profile.Path (Join-Path $profile.Path 'Desktop') $startupRoot $legacyExecutables $profile.Path
            $summary.shortcutsUpdated += Update-LegacyShortcuts $profile.Path (Join-Path $profile.Path 'AppData\Roaming\Microsoft\Windows\Start Menu\Programs') $startupRoot $legacyExecutables $profile.Path
        }
    } catch {
        # A refused link is the profile owner's choice, not a setup failure;
        # that profile's remaining legacy shortcuts are left as they are.
        if (-not (Test-ReparseRefusal $_)) {
            $summary.failures++
            $failureMessages.Add("shortcuts for $($profile.Sid): $($_.Exception.Message)")
        }
    }

    try {
        $registryHiveCleaned = Invoke-ProfileHive $profile {
            param($hiveRoot)
            $runPaths = @(
                "$hiveRoot\Software\Microsoft\Windows\CurrentVersion\Run",
                "$hiveRoot\Software\Microsoft\Windows\CurrentVersion\RunOnce",
                "$hiveRoot\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run",
                "$hiveRoot\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\RunOnce"
            )
            $summary.runValuesRemoved += Remove-OwnedRunValues $runPaths $ownedPaths $profile.Path
            $uninstallKey = "$hiveRoot\Software\Microsoft\Windows\CurrentVersion\Uninstall\WinCommander"
            if (Test-Path -LiteralPath $uninstallKey) {
                Remove-Item -LiteralPath $uninstallKey -Recurse -Force -ErrorAction Stop
            }
        }
        if (-not $registryHiveCleaned) {
            # This is an optional migration for another account's protected
            # hive, not a reason to leave the new machine-wide app uninstalled.
            # We never take ownership or edit an inaccessible user profile.
            $summary.registryHivesDeferred++
        }
    } catch {
        $summary.failures++
        $failureMessages.Add("registry for $($profile.Sid): $($_.Exception.Message)")
    }

    # The old payload must not survive an explicit uninstall either. These are
    # exact product files only; no profile root or user data is removed here.
    foreach ($legacyRoot in $legacyRoots) {
        foreach ($legacyFile in @((Join-Path $legacyRoot 'wincommander-free.exe'), (Join-Path $legacyRoot 'uninstall.exe'))) {
            try {
                if (-not (Test-NoReparsePoint $profile.Path $legacyFile)) { continue }
                if (-not (Test-Path -LiteralPath $legacyFile -PathType Leaf)) { continue }
                Remove-Item -LiteralPath $legacyFile -Force -ErrorAction Stop
                $summary.staleFilesRemoved++
            } catch {
                if (Test-ReparseRefusal $_) { continue }
                $summary.failures++
                $failureMessages.Add("payload ${legacyFile}: $($_.Exception.Message)")
            }
        }
        # Inert data without the executable. Never walked in another account's
        # profile, where its owner could swap a folder for a link mid-walk.
        if ($profile.Sid -ne $installerSid) { continue }
        foreach ($legacyDirectory in @('resources', 'scripts')) {
            $payloadPath = Join-Path $legacyRoot $legacyDirectory
            try {
                if (-not (Test-NoReparsePoint $profile.Path $payloadPath)) { continue }
                $summary.staleFilesRemoved += Remove-PayloadDirectory $profile.Path $payloadPath
            } catch {
                if (Test-ReparseRefusal $_) { continue }
                $summary.failures++
                $failureMessages.Add("payload ${payloadPath}: $($_.Exception.Message)")
            }
        }
    }
}

$commonStartup = [Environment]::GetFolderPath([Environment+SpecialFolder]::CommonStartup)
try {
    if (-not [string]::IsNullOrWhiteSpace($commonStartup)) {
        $summary.startupShortcutsRemoved += Remove-OwnedStartupShortcuts $commonStartup $commonStartup $allOwnedPaths
    }
} catch {
    $summary.failures++
    $failureMessages.Add("common Startup folder: $($_.Exception.Message)")
}

if ($summary.failures -gt 0) {
    throw "WinCommander launch-route cleanup failed: $($failureMessages -join '; ')"
}

"WinCommander launch-route cleanup: profiles=$($summary.profiles) runValues=$($summary.runValuesRemoved) startupShortcuts=$($summary.startupShortcutsRemoved) shortcuts=$($summary.shortcutsUpdated) files=$($summary.staleFilesRemoved) deferredRegistryHives=$($summary.registryHivesDeferred) refusedLinks=$($summary.reparsePointsRefused)"
