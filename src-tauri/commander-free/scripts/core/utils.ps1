# ============================================================================
# CORE UTILITIES
# Shared functions used across all modules
# ============================================================================

function Test-IsAdmin {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Assert-IsAdmin {
    # KT: Must NOT emit anything to the pipeline on success — bare callers like
    # `Assert-IsAdmin` (used at the top of nearly every module function) would
    # otherwise leak `$true` into the function's pipeline output, and the
    # router serializes everything emitted as `[true, {...}]`. Frontend then
    # sees `data` as an array and `data.totals` / `data.rows` come back
    # undefined. Throw on failure (router's outer catch turns it into the
    # standard error envelope), return void on success.
    if (-not (Test-IsAdmin)) {
        throw "Administrator privileges required."
    }
}

# Windows releases do not expose one stable WMI field for the *active* Kernel
# DMA Protection state.  Some expose KernelDMAProtection (2 means active),
# while others only expose capability information.  Keep "not reported" as
# unknown instead of turning it into a false "off" result that Fix All can
# never repair from Windows.
function Get-KernelDMAProtectionObservation {
    try {
        $deviceGuard = Get-CimInstance -ClassName Win32_DeviceGuard -Namespace root\Microsoft\Windows\DeviceGuard -ErrorAction Stop
        if ($null -eq $deviceGuard) {
            return @{ actuallyActive = $null; observable = $false; firmwareCapable = $null }
        }
        $activeProperty = $deviceGuard.PSObject.Properties['KernelDMAProtection']
        $firmwareCapable = $null
        if ($deviceGuard.PSObject.Properties['AvailableSecurityProperties']) {
            $available = @($deviceGuard.AvailableSecurityProperties)
            # Win32_DeviceGuard documents 3 as DMA protection availability.
            $firmwareCapable = [bool]($available -contains 3)
        }
        if ($null -eq $activeProperty -or $null -eq $activeProperty.Value) {
            return @{ actuallyActive = $null; observable = $false; firmwareCapable = $firmwareCapable }
        }
        return @{ actuallyActive = [bool]($activeProperty.Value -eq 2); observable = $true; firmwareCapable = $firmwareCapable }
    }
    catch {
        return @{ actuallyActive = $null; observable = $false; firmwareCapable = $null }
    }
}

# Every WinCommander task lives in this admin/SYSTEM-only folder under a name
# that states what it does. 3.6.x used compact SM-* names under the
# \System Maintenance\ folder; those are only read or removed, never created.
$script:WinCommanderTaskPath = '\WinCommander\'
$script:LegacySystemMaintenanceTaskPath = '\System Maintenance\'
$script:WinCommanderTaskFolderSddl = 'D:P(A;CI;FA;;;BA)(A;OI;0x1f019f;;;BA)(A;CI;FA;;;SY)(A;OI;0x1f019f;;;SY)(A;OICI;FR;;;AU)(A;OICIIO;FA;;;CO)'

function Initialize-WinCommanderTaskFolder {
    $service = New-Object -ComObject Schedule.Service
    $service.Connect()
    $folderPath = $script:WinCommanderTaskPath.TrimEnd('\')
    try { $folder = $service.GetFolder($folderPath) } catch { $folder = $null }
    # A pre-existing folder may carry a standard user's permissive ACL.
    if ($null -eq $folder) { [void]$service.GetFolder('\').CreateFolder($folderPath.TrimStart('\'), $script:WinCommanderTaskFolderSddl) }
    else { $folder.SetSecurityDescriptor($script:WinCommanderTaskFolderSddl, 0) }
}

# Registry-write helper used across modules. Previously lived in
# privacy/telemetry.ps1 — but tweaks/system.ps1, tweaks/security.ps1
# and privacy/cleanup.ps1 also call it. Since modules are loaded one
# at a time per command, callers from those other modules saw
#   "The term 'Set-RegistryValueSafe' is not recognized..."
# (e.g. Enable-SvcHostSplit / Disable-SvcHostSplit). Defining it in
# core/utils.ps1 (which is always loaded) fixes the breakage for every
# call site without touching the callers themselves.
function Set-RegistryValueSafe {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][string]$Name,
        [Parameter(Mandatory = $true)][AllowNull()]$Value,
        [ValidateSet("DWord", "String", "QWord", "Binary", "MultiString", "ExpandString")]
        [string]$Type = "DWord"
    )
    Assert-WCNotDomainPolicy -Path $Path -Name $Name
    if (!(Test-Path $Path)) { New-Item -Path $Path -Force | Out-Null }
    Set-ItemProperty -Path $Path -Name $Name -Value $Value -Type $Type -Force
}

# Plain delete behind the same guard. Policy values are removed with this one.
function Remove-RegistryValueGuarded {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][string]$Name
    )
    Assert-WCNotDomainPolicy -Path $Path -Name $Name
    Remove-ItemProperty -LiteralPath $Path -Name $Name -Force -ErrorAction SilentlyContinue
}

# On a domain-joined PC a Group Policy Object can own a registry policy value.
# Writing it flips back at the next policy refresh; deleting it drops the
# organization's setting until then. Refuse instead, and refuse when ownership
# cannot be read: an unreadable answer is never treated as "not managed".
$script:WCDomainPolicyState = $null

# Asked only when WMI cannot say: netapi32 reads the join state held on this PC,
# without contacting a domain controller. $null means still unknown.
function Get-WCLocalJoinState {
    try {
        if (-not ('WinCommander.JoinApi' -as [type])) {
            Add-Type -Namespace WinCommander -Name JoinApi -ErrorAction Stop -MemberDefinition @'
[DllImport("netapi32.dll")]
public static extern int NetGetJoinInformation(IntPtr server, out IntPtr name, out int status);
[DllImport("netapi32.dll")]
public static extern int NetApiBufferFree(IntPtr buffer);
'@
        }
        $name = [IntPtr]::Zero
        $status = 0
        if ([WinCommander.JoinApi]::NetGetJoinInformation([IntPtr]::Zero, [ref]$name, [ref]$status) -ne 0) { return $null }
        [void][WinCommander.JoinApi]::NetApiBufferFree($name)
        # NETSETUP_JOIN_STATUS: 1 unjoined, 2 workgroup, 3 domain, 0 unknown.
        if ($status -eq 3) { return $true }
        if ($status -eq 1 -or $status -eq 2) { return $false }
    }
    catch {}
    return $null
}

function Get-WCDomainPolicyState {
    if ($null -ne $script:WCDomainPolicyState) { return $script:WCDomainPolicyState }
    $state = @{ joined = $null; scopes = @{} }
    try {
        $computer = Get-CimInstance -ClassName Win32_ComputerSystem -OperationTimeoutSec 5 -ErrorAction Stop
        if ($null -ne $computer.PartOfDomain) { $state.joined = [bool]$computer.PartOfDomain }
    }
    catch {}
    if ($null -eq $state.joined) { $state.joined = Get-WCLocalJoinState }
    $script:WCDomainPolicyState = $state
    return $state
}

function Get-WCDomainPolicyScope {
    # HKLM, HKCU, or the SID of another account whose hive is under HKEY_USERS.
    param([Parameter(Mandatory = $true)][ValidatePattern('^(HKLM|HKCU|S-1-5-21(-\d+)+)$')][string]$Hive)
    $state = Get-WCDomainPolicyState
    if ($state.scopes.ContainsKey($Hive)) { return $state.scopes[$Hive] }
    $scope = @{ readable = $false; owners = @{} }
    $namespace = 'root\rsop\computer'
    if ($Hive -ne 'HKLM') {
        $sid = if ($Hive -eq 'HKCU') { [Security.Principal.WindowsIdentity]::GetCurrent().User.Value } else { $Hive }
        $namespace = 'root\rsop\user\' + ($sid -replace '-', '_')
    }
    try {
        # Windows records applied policy only while this logging is on.
        $logging = Get-ItemProperty -LiteralPath 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\System' -Name 'RSoPLogging' -ErrorAction SilentlyContinue
        if ($logging -and $logging.RSoPLogging -eq 0) { throw 'Group Policy result logging is turned off.' }
        $gpoNames = @{}
        foreach ($gpo in @(Get-CimInstance -Namespace $namespace -ClassName RSOP_GPO -OperationTimeoutSec 5 -ErrorAction Stop)) {
            $gpoNames[[string]$gpo.id] = [string]$gpo.name
        }
        foreach ($row in @(Get-CimInstance -Namespace $namespace -ClassName RSOP_RegistryPolicySetting -Filter 'precedence=1' -OperationTimeoutSec 5 -ErrorAction Stop)) {
            $gpoId = [string]$row.GPOID
            if ($gpoId -eq 'LocalGPO') { continue }
            $owner = if ($gpoNames[$gpoId]) { $gpoNames[$gpoId] } else { $gpoId }
            $scope.owners[(([string]$row.registryKey).Trim('\') + '|' + [string]$row.valueName).ToLowerInvariant()] = $owner
        }
        $scope.readable = $true
    }
    catch {
        # A user that no Group Policy has been applied to has no result namespace.
        if ($Hive -ne 'HKLM' -and [string]$_.Exception.NativeErrorCode -eq 'InvalidNamespace') { $scope.readable = $true }
    }
    $state.scopes[$Hive] = $scope
    return $scope
}

function Assert-WCNotDomainPolicy {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [string]$Name,
        [switch]$Subtree
    )
    if ($Path -notmatch '\\Policies(\\|$)') { return }
    if ($Path -notmatch '^(?:Microsoft\.PowerShell\.Core\\)?(?:Registry::)?(HKLM|HKEY_LOCAL_MACHINE|HKCU|HKEY_CURRENT_USER|HKEY_USERS):?\\(.+)$') { return }
    $rootName = $Matches[1]
    $subKey = $Matches[2].Trim('\')
    $hive = if ($rootName -in @('HKLM', 'HKEY_LOCAL_MACHINE')) { 'HKLM' } else { 'HKCU' }
    $shownKey = "$hive\$subKey"
    if ($rootName -eq 'HKEY_USERS') {
        # Another account's hive, loaded directly or mounted by WinCommander.
        # The default profile and service accounts receive no domain user policy.
        if ($subKey -notmatch '^(?:WinCommander-)?(S-1-5-21(?:-\d+)+)\\(.+)$') { return }
        $hive = $Matches[1]
        $shownKey = "HKEY_USERS\$subKey"
        $subKey = $Matches[2]
    }
    $key = $subKey.ToLowerInvariant()
    if ((Get-WCDomainPolicyState).joined -eq $false) { return }
    # Callers that pass -ErrorAction SilentlyContinue would otherwise swallow the
    # refusal and carry on to the write.
    $ErrorActionPreference = 'Stop'

    $scope = Get-WCDomainPolicyScope -Hive $hive
    if (-not $scope.readable) {
        throw "Not changed: WinCommander could not read this PC's Group Policy results, so it cannot tell whether your organization controls this setting."
    }
    $owner = $null
    if ($Subtree) {
        foreach ($entry in $scope.owners.GetEnumerator()) {
            $ownedKey = ([string]$entry.Key).Split('|')[0]
            if ($ownedKey -eq $key -or $ownedKey.StartsWith($key + '\')) { $owner = $entry.Value; break }
        }
    }
    else {
        $owner = $scope.owners[$key + '|' + ([string]$Name).ToLowerInvariant()]
        # A row without a value name means the policy manages the whole key.
        if (-not $owner) { $owner = $scope.owners[$key + '|'] }
    }
    if ($owner) {
        throw "Not changed: your organization's Group Policy '$owner' controls this setting ($shownKey)."
    }
}

function Get-ParentProcessPath {
    try {
        $parentPid = (Get-CimInstance Win32_Process -Filter "ProcessId = $PID").ParentProcessId
        return (Get-Process -Id $parentPid).MainModule.FileName
    }
    catch {
        return $null
    }
}

function ConvertTo-JsonOutput {
    param([object]$InputObject)
    
    if ($null -eq $InputObject) {
        return "{}"
    }
    
    try {
        $json = $InputObject | ConvertTo-Json -Depth 10 -Compress
        Write-Output $json
    }
    catch {
        $fallback = @{
            error   = $true
            message = "JSON conversion failed: $($_.Exception.Message)"
            raw     = $InputObject.ToString()
        }
        Write-Output ($fallback | ConvertTo-Json -Compress)
    }
}

function Split-ListParam {
    param([object]$Value)
    if ($null -eq $Value) { return @() }
    if ($Value -is [System.Array]) { return $Value }
    $stringValue = [string]$Value
    if ([string]::IsNullOrWhiteSpace($stringValue)) { return @() }
    return $stringValue -split '\s*,\s*' | Where-Object { $_ -ne '' }
}

# Runs an external installer/uninstaller under a hard deadline and returns its
# exit code. Output is captured rather than inherited: a grandchild that
# inherits this host's stdout keeps the backend's JSON pipe open after the
# script returns, which turns a finished step into a whole-command timeout.
# With -WaitingProbe, seconds in which the probe reports the child as waiting
# for another process (e.g. an install lock) do not count against
# -TimeoutSeconds; -MaxWallSeconds then caps the total including that wait.
function Invoke-WcProcessWithTimeout {
    param(
        [Parameter(Mandatory)][string]$FilePath,
        [string[]]$Arguments = @(),
        [Parameter(Mandatory)][int]$TimeoutSeconds,
        [scriptblock]$WaitingProbe = $null,
        [int]$MaxWallSeconds = 0,
        [int]$PollMilliseconds = 1000
    )
    $argLine = (@($Arguments) | ForEach-Object {
        if ($_ -eq '') { '""' }
        elseif ($_ -match '[\s"]') { '"' + ($_ -replace '"', '\"') + '"' }
        else { $_ }
    }) -join ' '

    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $FilePath
    $psi.Arguments = $argLine
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true

    $process = [System.Diagnostics.Process]::Start($psi)
    # Windows PowerShell only reports ExitCode reliably once the handle is cached.
    $null = $process.Handle
    $outTask = $process.StandardOutput.ReadToEndAsync()
    $errTask = $process.StandardError.ReadToEndAsync()

    $limit = [double][Math]::Max(1, $TimeoutSeconds)
    $wallLimit = if ($MaxWallSeconds -gt 0) { [double]$MaxWallSeconds } else { [double]::MaxValue }
    $poll = if ($WaitingProbe) { [Math]::Max(50, $PollMilliseconds) } else { [int]($limit * 1000) }
    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    $active = 0.0; $waiting = 0.0; $last = 0.0; $wasWaiting = $false
    while (-not $process.WaitForExit($poll)) {
        $now = $clock.Elapsed.TotalSeconds
        $wasWaiting = [bool]($WaitingProbe -and (& $WaitingProbe $process.Id))
        if ($wasWaiting) { $waiting += $now - $last } else { $active += $now - $last }
        $last = $now
        if ($active -ge $limit -or $now -ge $wallLimit) {
            try { & taskkill.exe /F /T /PID $process.Id 2>&1 | Out-Null } catch {}
            try { $process.Kill() } catch {}
            return [pscustomobject]@{
                ExitCode = $null; TimedOut = $true; Output = ''
                ActiveSeconds = [int]$active; WaitingSeconds = [int]$waiting
                # Stopped by the wall cap while still waiting: its own work never started.
                StoppedWhileWaiting = ($active -lt $limit -and $wasWaiting)
            }
        }
    }
    # Bounded: a detached grandchild can hold the pipes open after the exit.
    [System.Threading.Tasks.Task]::WaitAll([System.Threading.Tasks.Task[]]@($outTask, $errTask), 2000) | Out-Null
    $output = (@($outTask, $errTask) | Where-Object { $_.IsCompleted } | ForEach-Object { $_.Result }) -join "`n"
    return [pscustomobject]@{
        ExitCode = $process.ExitCode; TimedOut = $false; Output = $output.Trim()
        ActiveSeconds = [int]$active; WaitingSeconds = [int]$waiting; StoppedWhileWaiting = $false
    }
}

# ── Trust helpers for third-party executables ────────────────────────────────
# Splits the text form of a certificate subject (as .NET and Windows write it:
# comma separated, a value with special characters in double quotes with the
# quote doubled) into its attributes: one { Type; Value; Rdn } object each;
# '+' joins attributes of one RDN. Returns $null for anything it does not fully
# understand, so callers fail closed. Neither Windows nor .NET writes backslash
# escapes into a subject, so a backslash anywhere is refused rather than
# decoded: decoding would let a literal "\6E" in a name read as the letter n.
function ConvertFrom-X500DistinguishedName {
    param([AllowNull()][AllowEmptyString()][string]$Subject)

    if ([string]::IsNullOrWhiteSpace($Subject) -or $Subject.Contains('\')) { return $null }
    $attributes = New-Object System.Collections.Generic.List[object]
    $length = $Subject.Length
    $i = 0
    $rdn = 0
    while ($true) {
        while ($i -lt $length -and $Subject[$i] -eq ' ') { $i++ }
        $typeStart = $i
        while ($i -lt $length -and $Subject[$i] -ne '=') {
            if (',;+"'.Contains([string]$Subject[$i])) { return $null }
            $i++
        }
        if ($i -ge $length) { return $null }
        $type = $Subject.Substring($typeStart, $i - $typeStart).Trim()
        if ($type -notmatch '^(?:[A-Za-z][A-Za-z0-9-]*|(?:OID\.)?[0-9]+(?:\.[0-9]+)*)$') { return $null }
        $i++
        while ($i -lt $length -and $Subject[$i] -eq ' ') { $i++ }

        $value = New-Object System.Text.StringBuilder
        if ($i -lt $length -and $Subject[$i] -eq '"') {
            $i++
            $closed = $false
            while ($i -lt $length) {
                $c = $Subject[$i]
                if ($c -eq '"') {
                    if ($i + 1 -lt $length -and $Subject[$i + 1] -eq '"') { [void]$value.Append('"'); $i += 2; continue }
                    $i++
                    $closed = $true
                    break
                }
                [void]$value.Append($c)
                $i++
            }
            if (-not $closed) { return $null }
            while ($i -lt $length -and $Subject[$i] -eq ' ') { $i++ }
            if ($i -lt $length -and -not ',;+'.Contains([string]$Subject[$i])) { return $null }
        }
        else {
            while ($i -lt $length) {
                $c = $Subject[$i]
                if (',;+'.Contains([string]$c)) { break }
                if ($c -eq '"') { return $null }
                [void]$value.Append($c)
                $i++
            }
            $value.Length = $value.ToString().TrimEnd(' ').Length
        }

        $attributes.Add([pscustomobject]@{ Type = $type; Value = $value.ToString(); Rdn = $rdn })
        if ($i -ge $length) { break }
        if ($Subject[$i] -ne '+') { $rdn++ }
        $i++
    }
    return , $attributes.ToArray()
}

# True only when the subject has exactly one common-name (CN) attribute and its
# value equals the expected name exactly (ordinal, case sensitive, Unicode
# composition normalised). No substring or pattern matching, so a longer name,
# a name inside another attribute, or a second CN can never pass.
function Test-X500SubjectCommonName {
    param(
        [AllowNull()][AllowEmptyString()][string]$Subject,
        [Parameter(Mandatory = $true)][string]$ExpectedCommonName
    )

    $attributes = ConvertFrom-X500DistinguishedName -Subject $Subject
    if ($null -eq $attributes) { return $false }
    $names = @($attributes | Where-Object { $_.Type -ieq 'CN' -or $_.Type -match '^(?:OID\.)?2\.5\.4\.3$' })
    if ($names.Count -ne 1) { return $false }
    $form = [Text.NormalizationForm]::FormC
    return [string]::Equals($names[0].Value.Normalize($form), $ExpectedCommonName.Normalize($form), [StringComparison]::Ordinal)
}

# True when a file can be trusted not to change under a privileged caller: the
# file and every parent directory are owned by, and writable only by, SYSTEM,
# Administrators or TrustedInstaller. Any other principal (Users, Authenticated
# Users, Everyone, or a named account) holding a right that can change the
# item's content, delete it, delete it through its parent, or change its
# permissions or owner makes the answer $false; so does a missing item, a
# network path, a reparse point other than a junction or symbolic link, or
# anything unreadable. A junction or symbolic link is followed: its target and
# the target's parents must pass the same check. Creating a NEW entry in a
# directory cannot swap an existing item, so create-only rights are ignored on
# directories three or more levels above the file, and creating a folder is
# ignored two levels up; creating a file still counts there and in the file's
# own directory (a planted library, or a pyvenv.cfg that redirects Python).
function Test-PathWritableOnlyByTrustedPrincipals {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [int]$StartDepth = 0,
        [int]$LinkDepth = 0
    )

    try {
        if ($LinkDepth -gt 4) { return $false }
        if ($Path -notmatch '^[A-Za-z]:\\') { return $false }
        $full = [IO.Path]::GetFullPath($Path)
        if (-not ($full -match '^[A-Za-z]:\\')) { return $false }
        $trusted = @(
            'S-1-5-18', 'S-1-5-32-544',
            'S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464',
            'S-1-3-0'
        )
        # WriteData(create file), AppendData(create folder), DeleteSubdirectoriesAndFiles,
        # Delete, ChangePermissions, TakeOwnership, GenericAll, GenericWrite.
        $replaceMask = 0x2 -bor 0x4 -bor 0x40 -bor 0x10000 -bor 0x40000 -bor 0x80000 -bor 0x10000000 -bor 0x40000000
        $ancestorMask = $replaceMask -band (-bnot (0x2 -bor 0x4))
        $current = $full
        $depth = $StartDepth
        while ($current) {
            $item = Get-Item -LiteralPath $current -Force -ErrorAction Stop
            if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) {
                $target = @($item.Target)[0]
                if (@('Junction', 'SymbolicLink') -notcontains [string]$item.LinkType -or [string]::IsNullOrWhiteSpace([string]$target)) { return $false }
                $target = ([string]$target) -replace '^\\\?\?\\', ''
                if (-not [IO.Path]::IsPathRooted($target)) { $target = Join-Path ([IO.Path]::GetDirectoryName($current)) $target }
                if (-not (Test-PathWritableOnlyByTrustedPrincipals -Path $target -StartDepth $depth -LinkDepth ($LinkDepth + 1))) { return $false }
            }
            $acl = Get-Acl -LiteralPath $current -ErrorAction Stop
            $owner = $acl.GetOwner([System.Security.Principal.SecurityIdentifier])
            if ($null -eq $owner -or $owner.Value -notin $trusted) { return $false }
            # depth 0 = the file, 1 = its folder, 2 = that folder's parent (Python also reads
            # pyvenv.cfg there, so creating a FILE still counts), 3 and up = other ancestors.
            $mask = if ($depth -le 1) { $replaceMask } elseif ($depth -eq 2) { $replaceMask -band (-bnot 0x4) } else { $ancestorMask }
            foreach ($rule in @($acl.GetAccessRules($true, $true, [System.Security.Principal.SecurityIdentifier]))) {
                if ($rule.AccessControlType -ne 'Allow') { continue }
                # An inherit-only entry does not apply to the folder itself, but for the file's own
                # folder it describes what its existing children inherited, so it still counts there.
                if ($depth -gt 1 -and ($rule.PropagationFlags -band [System.Security.AccessControl.PropagationFlags]::InheritOnly)) { continue }
                if ($rule.IdentityReference.Value -in $trusted) { continue }
                if ([int]$rule.FileSystemRights -band $mask) { return $false }
            }
            $current = [IO.Path]::GetDirectoryName($current)
            $depth++
        }
        return $true
    }
    catch { return $false }
}

# The installer runs elevated (often as SYSTEM) and hands this interpreter the
# pinned package set, and Privacy Shield may run it elevated, so an interpreter
# is used only when a standard user could not have planted or altered it: the
# file and every parent directory are
# writable only by SYSTEM, Administrators or TrustedInstaller, and the file
# carries a valid Authenticode signature from the Python Software Foundation.
# Anything else counts as "Python not found", and the existing install path
# (a machine-wide install) takes over.
function Test-TrustedPythonExe {
    param([string]$Exe)
    if ([string]::IsNullOrWhiteSpace($Exe)) { return $false }
    # A full drive path only: a drive-relative or rootless path would resolve differently
    # for the checks and for the launch.
    if ($Exe -notmatch '^[A-Za-z]:\\') { return $false }
    if ($Exe -match 'WindowsApps') { return $false }
    if (-not (Test-Path -LiteralPath $Exe -PathType Leaf -ErrorAction SilentlyContinue)) { return $false }
    try {
        if (-not (Test-PathWritableOnlyByTrustedPrincipals -Path $Exe)) { return $false }
        # The interpreter also imports from these folders next to it.
        $installDir = [IO.Path]::GetDirectoryName($Exe)
        foreach ($sub in @('Lib', 'DLLs', 'Lib\site-packages')) {
            $dir = Join-Path $installDir $sub
            if ((Test-Path -LiteralPath $dir -PathType Container -ErrorAction SilentlyContinue) -and
                -not (Test-PathWritableOnlyByTrustedPrincipals -Path $dir -StartDepth 1)) { return $false }
        }
        # Every library, extension module and startup/config file beside the interpreter.
        foreach ($item in @(Get-ChildItem -LiteralPath $installDir -File -Force -ErrorAction Stop |
                Where-Object { $_.Name -match '\.(dll|pyd|zip|_pth)$' -or $_.Name -ieq 'pyvenv.cfg' })) {
            if (-not (Test-PathWritableOnlyByTrustedPrincipals -Path $item.FullName)) { return $false }
        }
        $signature = Get-AuthenticodeSignature -FilePath $Exe -ErrorAction Stop
        if ($null -eq $signature -or $signature.Status -ne 'Valid' -or $null -eq $signature.SignerCertificate) { return $false }
        return [bool](Test-X500SubjectCommonName -Subject $signature.SignerCertificate.Subject -ExpectedCommonName 'Python Software Foundation')
    }
    catch { return $false }
}

function Get-PythonVersionText {
    param([string]$Exe)
    try { return (& $Exe --version 2>&1 | Out-String) } catch { return '' }
}

function Find-Python312Exe {
    # Refresh PATH to catch new installs
    $env:Path = [System.Environment]::GetEnvironmentVariable("Path", "Machine") + ";" + [System.Environment]::GetEnvironmentVariable("Path", "User")

    # Helper: validate an exe is a trusted, real Python 3.12.x (not Store stub,
    # not 3.13+). The trust check runs BEFORE the exe is executed.
    function Test-IsPython312 {
        param([string]$Exe)
        if (-not (Test-TrustedPythonExe $Exe)) { return $false }
        return ((Get-PythonVersionText $Exe) -match 'Python (3\.12\.\d+)')
    }

    # 1. Check well-known Python 3.12 install directories first. These paths
    # contain "Python312" verbatim, so the version is implicit and the exe is
    # not spawned just to read it; it must still pass the trust check.
    $fixedCandidates = @(
        "$env:LOCALAPPDATA\Programs\Python\Python312\python.exe",
        "$env:ProgramFiles\Python312\python.exe",
        "${env:ProgramFiles(x86)}\Python312\python.exe",
        "C:\Python312\python.exe"
    )
    foreach ($c in $fixedCandidates) {
        if (Test-TrustedPythonExe $c) { return $c }
    }

    # 2. Walk PATH entries looking for a python.exe that reports 3.12. Only
    # here do we need the subprocess — paths like C:\Python\ don't reveal
    # the version, so we have to ask the binary itself.
    foreach ($dir in ($env:Path -split ';')) {
        if ([string]::IsNullOrWhiteSpace($dir)) { continue }
        if ($dir -match 'WindowsApps') { continue }
        if ($dir -notmatch '^[A-Za-z]:\\') { continue }
        $candidate = Join-Path $dir 'python.exe'
        if (Test-IsPython312 $candidate) { return $candidate }
    }

    return $null
}

# ── RAM-disk engine installer (shared by vault/ramdisks.ps1 and
# dependencies/dependencies.ps1; both modules load independently, so the
# shared code lives in core). ─────────────────────────────────────────────
# Verifies that a downloaded installer carries a valid Authenticode signature
# from the expected publisher. Returns $null when acceptable, otherwise a
# user-facing error string. Fails closed on any problem.
function Test-ImDiskInstallerSignature {
    param([Parameter(Mandatory = $true)][string]$Path)

    # Subject CN of the signer on https://www.ltr-data.se/files/imdiskinst.exe,
    # confirmed from a real download (Authenticode status Valid, 2026-11-19).
    # Compared exactly against the parsed CN (never a pattern or substring). Built
    # from code points so the file's encoding cannot change the letters.
    $expectedSignerName = 'LAGERKVIST TEKNISK R' + [char]0x00C5 + 'DGIVNING I BOR' + [char]0x00C5 + 'S HB'

    try {
        $signature = Get-AuthenticodeSignature -FilePath $Path -ErrorAction Stop
    } catch {
        return "Could not verify the installer signature: $($_.Exception.Message)"
    }
    $signer = if ($signature.SignerCertificate) { $signature.SignerCertificate.Subject } else { '' }
    if ($signature.Status -ne 'Valid' -or -not (Test-X500SubjectCommonName -Subject $signer -ExpectedCommonName $expectedSignerName)) {
        return 'The downloaded RAM Disk Engine installer does not have a valid signature from the expected publisher. It was not run.'
    }
    return $null
}

# Third-party installers are downloaded, verified and run from a fresh,
# randomly named directory that only SYSTEM and Administrators can open, never
# from %TEMP%, which the same user can rewrite without elevation between the
# signature check and execution. Standard users cannot list or rename entries
# in %WINDIR%\Temp, and the result is refused unless it is a new, ordinary
# directory with exactly this ACL. Callers remove it when they are done.
function New-WinCommanderPrivateStagingDirectory {
    $windows = [Environment]::GetFolderPath([Environment+SpecialFolder]::Windows)
    $path = Join-Path (Join-Path $windows 'Temp') ('WinCommander-' + [Guid]::NewGuid().ToString('N'))
    if (Test-Path -LiteralPath $path) { throw 'The private staging directory already exists.' }
    $trusted = @('S-1-5-18', 'S-1-5-32-544')
    $security = New-Object System.Security.AccessControl.DirectorySecurity
    $security.SetAccessRuleProtection($true, $false)
    foreach ($sid in $trusted) {
        $security.AddAccessRule((New-Object System.Security.AccessControl.FileSystemAccessRule(
            (New-Object System.Security.Principal.SecurityIdentifier($sid)),
            'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow')))
    }
    [void][IO.Directory]::CreateDirectory($path, $security)
    $item = Get-Item -LiteralPath $path -Force
    $acl = Get-Acl -LiteralPath $path
    $owner = $acl.GetOwner([System.Security.Principal.SecurityIdentifier]).Value
    $currentSid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $foreignRules = @($acl.GetAccessRules($true, $true, [System.Security.Principal.SecurityIdentifier]) |
        Where-Object { $_.IdentityReference.Value -notin $trusted })
    if (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or -not $acl.AreAccessRulesProtected -or
        $foreignRules.Count -gt 0 -or $owner -notin ($trusted + $currentSid)) {
        throw 'The private staging directory could not be verified.'
    }
    return $path
}

# Downloads (HTTPS only), signature-verifies, and runs the upstream installer.
# Returns @{ ok = $true } or @{ ok = $false; error = '<message>' }. The caller
# decides how to report the result and polls for driver registration.
function Install-ImDiskEngineFromUpstream {
    $url = 'https://www.ltr-data.se/files/imdiskinst.exe'
    $stagingDir = $null
    $lastError = $null

    try {
        try { $stagingDir = New-WinCommanderPrivateStagingDirectory }
        catch { return @{ ok = $false; error = "Could not prepare a private download folder: $($_.Exception.Message)" } }
        $tmpExe = Join-Path $stagingDir 'imdiskinst.exe'
        $tmpDir = Join-Path $stagingDir 'extracted'
        try {
            [Net.ServicePointManager]::SecurityProtocol = `
                [Net.SecurityProtocolType]::Tls12 -bor [Net.SecurityProtocolType]::Tls13
        } catch {
            [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
        }

        # Attempt A: Invoke-WebRequest (some upstream hosts gate on User-Agent).
        try {
            $oldPref = $ProgressPreference
            $ProgressPreference = 'SilentlyContinue'
            try {
                Invoke-WebRequest -Uri $url -OutFile $tmpExe -UseBasicParsing `
                    -MaximumRedirection 15 -UserAgent 'Wget/1.21.3' -TimeoutSec 600 -ErrorAction Stop
            } finally { $ProgressPreference = $oldPref }
        } catch { $lastError = $_.Exception.Message }

        # Attempt B: BITS fallback for restrictive proxies.
        if (-not (Test-Path -LiteralPath $tmpExe) -or (Get-Item -LiteralPath $tmpExe).Length -lt 100000) {
            try {
                Remove-Item -LiteralPath $tmpExe -Force -ErrorAction SilentlyContinue
                Import-Module BitsTransfer -ErrorAction Stop
                Start-BitsTransfer -Source $url -Destination $tmpExe -ErrorAction Stop
            } catch { $lastError = $_.Exception.Message }
        }

        if (-not (Test-Path -LiteralPath $tmpExe)) {
            return @{ ok = $false; error = "Could not download the RAM Disk Engine installer. Check internet connectivity or proxy settings.$(if ($lastError) { ' (' + $lastError + ')' })" }
        }
        $size = (Get-Item -LiteralPath $tmpExe).Length
        if ($size -lt 100000) {
            return @{ ok = $false; error = "Downloaded file too small ($size bytes)." }
        }

        # Authenticity gate: nothing below runs unless the signature is valid
        # and from the expected publisher.
        $sigError = Test-ImDiskInstallerSignature -Path $tmpExe
        if ($sigError) { return @{ ok = $false; error = $sigError } }

        # Verified: strip Mark-of-the-Web so SmartScreen does not block the
        # now-trusted installer.
        try {
            Unblock-File -LiteralPath $tmpExe -ErrorAction SilentlyContinue
            $adsPath = $tmpExe + ':Zone.Identifier'
            if (Test-Path -LiteralPath $adsPath) {
                Remove-Item -LiteralPath $adsPath -Force -ErrorAction SilentlyContinue
            }
        } catch {}

        # IExpress self-extract without running the embedded command:
        #   /T:<dir> extract destination, /C extract only, /Q quiet.
        # Then run the payload's install.cmd with the args the GUI would use
        # (/64 selects the 64-bit driver, /hide suppresses the window).
        New-Item -ItemType Directory -Path $tmpDir | Out-Null
        $silentOk = $false
        try {
            $extractProc = Start-Process -FilePath $tmpExe `
                -ArgumentList @("/T:$tmpDir", '/C', '/Q') `
                -Wait -PassThru -WindowStyle Hidden -ErrorAction Stop
            $installCmd = Join-Path $tmpDir 'install.cmd'
            if ($extractProc.ExitCode -eq 0 -and (Test-Path -LiteralPath $installCmd)) {
                $cmdExe = Join-Path ([Environment]::SystemDirectory) 'cmd.exe'
                $cmdProc = Start-Process -FilePath $cmdExe `
                    -ArgumentList @('/c', "`"$installCmd`"", '/64', '/hide') `
                    -WorkingDirectory $tmpDir -Wait -PassThru -WindowStyle Hidden -ErrorAction Stop
                if ($cmdProc.ExitCode -eq 0) { $silentOk = $true }
                else { $lastError = "install.cmd exited with code $($cmdProc.ExitCode)" }
            }
        } catch {
            $lastError = "Silent install failed: $($_.Exception.Message)"
        }

        # Fallback: launch the verified installer GUI (single small dialog).
        if (-not $silentOk) {
            try {
                $proc = Start-Process -FilePath $tmpExe -Wait -PassThru -ErrorAction Stop
                if ($proc.ExitCode -ne 0) {
                    return @{ ok = $false; error = "Installer exited with code $($proc.ExitCode).$(if ($lastError) { ' Previous: ' + $lastError })" }
                }
            } catch {
                return @{ ok = $false; error = "Installer could not start: $($_.Exception.Message)" }
            }
        }
        return @{ ok = $true }
    }
    finally {
        # Admin-only directory: no user can have placed a link inside it.
        if ($stagingDir) { Remove-Item -LiteralPath $stagingDir -Recurse -Force -ErrorAction SilentlyContinue }
    }
}

# Everything's Winget package installs the GUI/service only.  The search UI
# talks to the publisher's separate ES command-line executable, which has no
# Winget package. Keep an elevated copy in WinCommander's shared binary folder
# or use the publisher-recommended per-user command location.
function Install-EverythingSearchCli {
    $machineTarget = Join-Path $env:ProgramData 'WinCommander\bin\es.exe'
    # WindowsApps is managed by Windows App Execution Aliases. A copied binary
    # there can vanish or be shadowed after an app update, so it is not durable.
    $userTarget = Join-Path $env:LOCALAPPDATA 'WinCommander\bin\es.exe'
    $legacyUserTarget = Join-Path $env:LOCALAPPDATA 'Microsoft\WindowsApps\es.exe'
    foreach ($existing in @($machineTarget, $userTarget, $legacyUserTarget)) {
        if (Test-Path -LiteralPath $existing -PathType Leaf) { return $existing }
    }

    $arch = switch ([System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString()) {
        'Arm64' { 'ARM64' }
        'X86'   { 'x86' }
        default { 'x64' }
    }
    $version = '1.1.0.37'
    $uri = "https://www.voidtools.com/ES-$version.$arch.zip"
    $scratch = Join-Path ([System.IO.Path]::GetTempPath()) "WinCommander-ES-$PID-$([Guid]::NewGuid().ToString('N'))"
    $archive = "$scratch.zip"
    # Keep elevated installs shared. A standard parent uses its own durable
    # WinCommander data directory, which survives WindowsApps alias refreshes.
    $target = if (Test-IsAdmin) { $machineTarget } else { $userTarget }
    $targetDir = Split-Path -Parent $target

    try {
        New-Item -ItemType Directory -Path $targetDir -Force -ErrorAction Stop | Out-Null
        Invoke-WebRequest -Uri $uri -OutFile $archive -UseBasicParsing -ErrorAction Stop
        Expand-Archive -LiteralPath $archive -DestinationPath $scratch -Force -ErrorAction Stop
        $cli = Get-ChildItem -LiteralPath $scratch -Filter 'es.exe' -File -Recurse -ErrorAction Stop | Select-Object -First 1
        if (-not $cli) { throw 'The official Everything CLI archive did not contain es.exe.' }
        $signature = Get-AuthenticodeSignature -FilePath $cli.FullName -ErrorAction Stop
        $signer = if ($signature.SignerCertificate) { $signature.SignerCertificate.Subject } else { '' }
        if ($signature.Status -ne 'Valid' -or $signer -notmatch '(?:^|,\s*)CN=voidtools PTY LTD(?:,|$)') {
            throw 'The Everything CLI does not have a valid voidtools signature.'
        }
        Copy-Item -LiteralPath $cli.FullName -Destination $target -Force -ErrorAction Stop
        if (-not (Test-Path -LiteralPath $target -PathType Leaf)) { throw 'Everything CLI installation did not complete.' }
        return $target
    }
    finally {
        Remove-Item -LiteralPath $archive -Force -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $scratch -Recurse -Force -ErrorAction SilentlyContinue
    }
}

# ── Local application-icon resolution ─────────────────────────────────────
# Debloat must show the icon Windows actually associates with an installed
# package/program, without using a network icon service.  These helpers are in
# core because the AppX and BCU inventory modules run independently.
function Get-WcIconCachePath {
    param([Parameter(Mandatory = $true)][string]$Key)
    $base = if ($env:LOCALAPPDATA) { $env:LOCALAPPDATA } else { [System.IO.Path]::GetTempPath() }
    $dir = Join-Path $base 'WinCommander\icon-cache'
    New-Item -ItemType Directory -Force -Path $dir -ErrorAction SilentlyContinue | Out-Null
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try {
        $bytes = [System.Text.Encoding]::UTF8.GetBytes($Key)
        $digest = ($sha.ComputeHash($bytes) | ForEach-Object { $_.ToString('x2') }) -join ''
        return (Join-Path $dir "$digest.png")
    }
    finally {
        $sha.Dispose()
    }
}

function Get-WcImageDataUri {
    param([Parameter(Mandatory = $true)][string]$ImagePath)
    try {
        if (-not (Test-Path -LiteralPath $ImagePath -PathType Leaf -ErrorAction SilentlyContinue)) { return $null }
        $mime = switch ([System.IO.Path]::GetExtension($ImagePath).ToLowerInvariant()) {
            '.png'  { 'image/png' }
            '.jpg'  { 'image/jpeg' }
            '.jpeg' { 'image/jpeg' }
            '.gif'  { 'image/gif' }
            '.webp' { 'image/webp' }
            default { $null }
        }
        if (-not $mime) { return $null }
        $bytes = [System.IO.File]::ReadAllBytes($ImagePath)
        return "data:$mime;base64,$([Convert]::ToBase64String($bytes))"
    }
    catch { return $null }
}

function Get-WcExecutableIconData {
    param(
        [Parameter(Mandatory = $true)][string]$SourcePath,
        [string]$CacheKey = $SourcePath
    )
    try {
        $path = [Environment]::ExpandEnvironmentVariables($SourcePath.Trim())
        if ($path.StartsWith([string][char]34)) {
            $end = $path.IndexOf([char]34, 1)
            if ($end -gt 1) { $path = $path.Substring(1, $end - 1) }
        }
        else {
            $path = $path -replace ',\s*-?\d+\s*$', ''
        }
        $path = $path.Trim([char]34, [char]32)
        if (-not (Test-Path -LiteralPath $path -PathType Leaf -ErrorAction SilentlyContinue)) { return $null }

        # Some programs register a PNG directly; preserve that exact source.
        $image = Get-WcImageDataUri -ImagePath $path
        if ($image) { return $image }

        $cache = Get-WcIconCachePath -Key $CacheKey
        if (Test-Path -LiteralPath $cache -PathType Leaf -ErrorAction SilentlyContinue) {
            return Get-WcImageDataUri -ImagePath $cache
        }

        Add-Type -AssemblyName System.Drawing -ErrorAction SilentlyContinue
        $icon = [System.Drawing.Icon]::ExtractAssociatedIcon($path)
        if ($null -eq $icon -and [System.IO.Path]::GetExtension($path).ToLowerInvariant() -eq '.ico') {
            $icon = New-Object System.Drawing.Icon($path)
        }
        if ($null -eq $icon) { return $null }
        try {
            $bitmap = $icon.ToBitmap()
            try { $bitmap.Save($cache, [System.Drawing.Imaging.ImageFormat]::Png) }
            finally { $bitmap.Dispose() }
        }
        finally { $icon.Dispose() }
        return Get-WcImageDataUri -ImagePath $cache
    }
    catch { return $null }
}

function Get-WcAppxIconData {
    param([Parameter(Mandatory = $true)]$Package)
    try {
        $installLocation = [string]$Package.InstallLocation
        if ([string]::IsNullOrWhiteSpace($installLocation) -or -not (Test-Path -LiteralPath $installLocation -PathType Container -ErrorAction SilentlyContinue)) { return $null }
        $manifestPath = Join-Path $installLocation 'AppxManifest.xml'
        if (-not (Test-Path -LiteralPath $manifestPath -PathType Leaf -ErrorAction SilentlyContinue)) { return $null }
        [xml]$manifest = Get-Content -LiteralPath $manifestPath -Raw -ErrorAction Stop
        $visual = $manifest.SelectSingleNode("/*[local-name()='Package']/*[local-name()='Applications']/*[local-name()='Application']/*[local-name()='VisualElements']")
        if (-not $visual) { return $null }
        $logo = @('Square44x44Logo', 'Square150x150Logo', 'Logo') |
            ForEach-Object { $visual.GetAttribute($_) } |
            Where-Object { -not [string]::IsNullOrWhiteSpace($_) } |
            Select-Object -First 1
        if (-not $logo) { return $null }

        $relative = $logo -replace '/', '\\'
        $direct = Join-Path $installLocation $relative.TrimStart('\\')
        $selected = if (Test-Path -LiteralPath $direct -PathType Leaf -ErrorAction SilentlyContinue) { Get-Item -LiteralPath $direct } else { $null }
        if (-not $selected) {
            $dir = Split-Path -Parent $direct
            $stem = [System.IO.Path]::GetFileNameWithoutExtension($direct)
            if (Test-Path -LiteralPath $dir -PathType Container -ErrorAction SilentlyContinue) {
                $selected = Get-ChildItem -LiteralPath $dir -File -ErrorAction SilentlyContinue |
                    Where-Object { $_.BaseName -like "$stem*" -and $_.Extension -match '^\.(png|jpg|jpeg|gif|webp)$' } |
                    Sort-Object @{ Expression = { if ($_.Name -match 'scale-200') { 0 } elseif ($_.Name -match 'scale-150') { 1 } else { 2 } } }, Length -Descending |
                    Select-Object -First 1
            }
        }
        if (-not $selected) { return $null }
        return Get-WcImageDataUri -ImagePath $selected.FullName
    }
    catch { return $null }
}

function Resolve-DataPath {
    param([string]$RelativePath)
    
    # Build candidates from PSScriptRoot
    $scriptDir = $PSScriptRoot
    $candidates = @()

    # Direct path from script location (skip if $PSScriptRoot is empty — stdin execution)
    if (-not [string]::IsNullOrWhiteSpace($scriptDir)) {
        $candidates += (Join-Path $scriptDir $RelativePath)
    }
    
    # Walk up the directory tree (up to 5 levels)
    $currentParent = if ([string]::IsNullOrWhiteSpace($scriptDir)) { $null } else { $scriptDir }
    for ($i = 0; $i -lt 5; $i++) {
        if ([string]::IsNullOrWhiteSpace($currentParent)) { break }
        
        try {
            $parent = Split-Path -Parent $currentParent -ErrorAction Stop
            if (-not $parent) { break }
            $currentParent = $parent
        }
        catch { break }

        $candidates += (Join-Path $currentParent $RelativePath)
        $candidates += (Join-Path $currentParent "resources\$RelativePath")
        $candidates += (Join-Path $currentParent "bin\$RelativePath")
        $candidates += (Join-Path $currentParent "public\$RelativePath")
    }

    # Also check relative to the main process executable (Release build handling)
    try {
        $parentProc = Get-ParentProcessPath
        if ($parentProc) {
            $exeDir = Split-Path -Parent $parentProc
            $candidates += (Join-Path $exeDir $RelativePath)
            $candidates += (Join-Path $exeDir "resources\$RelativePath")
            $candidates += (Join-Path $exeDir "_up_\resources\$RelativePath")
        }
    }
    catch {}
    
    # Check each candidate
    foreach ($candidate in $candidates) {
        if (Test-Path $candidate -ErrorAction SilentlyContinue) {
            return (Resolve-Path $candidate).Path
        }
    }
    
    return $null
}


function Test-ExplorerShellAvailable {
    # Server Core has no Explorer process or taskbar. Let unknown future values
    # through so a new Desktop Experience SKU is not falsely rejected.
    try {
        $installationType = (Get-ItemProperty -Path 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion' -Name 'InstallationType' -ErrorAction Stop).InstallationType
        return $installationType -notmatch 'Server Core|ServerCore'
    }
    catch { return $true }
}

function Restart-Explorer {
    param([switch]$AllUsers)

    # Explorer is the interactive user's shell. Terminating by image name would
    # disrupt every RDS desktop and Windows does not guarantee it will recreate
    # an administrator-started shell in another session. Keep this historical
    # command name for its IPC callers, but issue a non-destructive notification.
    try {
        Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class WinCommanderShellRefresh {
    [DllImport("shell32.dll")]
    public static extern void SHChangeNotify(int wEventId, uint uFlags, IntPtr item1, IntPtr item2);

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern IntPtr SendMessageTimeout(
        IntPtr hWnd, uint message, UIntPtr wParam, string lParam,
        uint flags, uint timeout, out UIntPtr result);
}
'@ -ErrorAction SilentlyContinue
        [WinCommanderShellRefresh]::SHChangeNotify(0x08000000, 0x1000, [IntPtr]::Zero, [IntPtr]::Zero)
        [UIntPtr]$result = [UIntPtr]::Zero
        [WinCommanderShellRefresh]::SendMessageTimeout(
            [IntPtr]0xffff, 0x001A, [UIntPtr]::Zero, 'Environment', 0x0002, 1000, [ref]$result
        ) | Out-Null
        return @{
            status = 'refresh_requested'
            requiresSignOut = [bool]$AllUsers
            warning = if ($AllUsers) {
                'Changes were written for user profiles. Existing RDS and console sessions apply them when each user signs out and back in.'
            } else {
                $null
            }
        }
    }
    catch {
        return @{
            status = 'refresh_deferred'
            requiresSignOut = [bool]$AllUsers
            warning = if ($AllUsers) {
                "Changes were written for user profiles. Existing RDS and console sessions apply them when each user signs out and back in. Shell notification failed: $($_.Exception.Message)"
            } else {
                $_.Exception.Message
            }
        }
    }
}

function Set-AllUserExplorerDword {
    param(
        [Parameter(Mandatory = $true)][string]$SubKey,
        [Parameter(Mandatory = $true)][string]$Name,
        [Parameter(Mandatory = $true)][int]$Value,
        [switch]$Remove
    )

    Assert-IsAdmin
    $profileList = Get-ChildItem 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList' -ErrorAction Stop |
        ForEach-Object {
            $sid = $_.PSChildName
            $profile = Get-ItemProperty -LiteralPath $_.PSPath -Name ProfileImagePath -ErrorAction SilentlyContinue
            if ($sid -notin @('S-1-5-18', 'S-1-5-19', 'S-1-5-20') -and $profile.ProfileImagePath) {
                [pscustomobject]@{ Sid = $sid; Path = [Environment]::ExpandEnvironmentVariables($profile.ProfileImagePath) }
            }
        }
    $profilesDirectory = (Get-ItemProperty -LiteralPath 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion\ProfileList' -Name ProfilesDirectory -ErrorAction SilentlyContinue).ProfilesDirectory
    if ($profilesDirectory) {
        $defaultProfile = Join-Path ([Environment]::ExpandEnvironmentVariables($profilesDirectory)) 'Default'
        $profileList = @($profileList) + [pscustomobject]@{ Sid = 'DefaultUser'; Path = $defaultProfile }
    }

    $updated = 0
    foreach ($profile in $profileList) {
        $root = "Registry::HKEY_USERS\$($profile.Sid)"
        $temporaryHive = $false
        if (-not (Test-Path -LiteralPath $root)) {
            $ntUser = Join-Path $profile.Path 'NTUSER.DAT'
            if (-not (Test-Path -LiteralPath $ntUser)) { continue }
            & reg.exe load "HKU\WinCommander-$($profile.Sid)" $ntUser 2>$null | Out-Null
            if ($LASTEXITCODE -ne 0) { continue }
            $root = "Registry::HKEY_USERS\WinCommander-$($profile.Sid)"
            $temporaryHive = $true
        }

        try {
            $path = Join-Path $root $SubKey
            if ($Remove) {
                Remove-RegistryValueGuarded -Path $path -Name $Name
            } else {
                Assert-WCNotDomainPolicy -Path $path -Name $Name
                if (-not (Test-Path -LiteralPath $path)) { New-Item -Path $path -Force | Out-Null }
                Set-ItemProperty -LiteralPath $path -Name $Name -Value $Value -Type DWord -Force
            }
            $updated++
        }
        finally {
            if ($temporaryHive) { & reg.exe unload "HKU\WinCommander-$($profile.Sid)" 2>$null | Out-Null }
        }
    }
    return $updated
}

# Writes one HKCU DWORD for the calling user, or for every profile plus the
# Default profile when Fix All runs with the all-users scope (-AllUsers).
function Set-UserExplorerDword {
    param(
        [Parameter(Mandatory = $true)][string]$SubKey,
        [Parameter(Mandatory = $true)][string]$Name,
        [int]$Value,
        [switch]$Remove,
        [switch]$AllUsers
    )
    if ($AllUsers) {
        return Set-AllUserExplorerDword -SubKey $SubKey -Name $Name -Value $Value -Remove:$Remove
    }
    $path = "HKCU:\$SubKey"
    if ($Remove) {
        Remove-RegistryValueGuarded -Path $path -Name $Name
    } else {
        # Not Set-RegistryValueSafe: a write Windows refuses must throw here.
        Assert-WCNotDomainPolicy -Path $path -Name $Name
        if (-not (Test-Path $path)) { New-Item -Path $path -Force | Out-Null }
        Set-ItemProperty -Path $path -Name $Name -Value $Value -Type DWord -Force -ErrorAction Stop
    }
    return 1
}

function Test-UserDwordEntries {
    param([array]$Entries)
    foreach ($entry in $Entries) {
        $item = Get-ItemProperty -Path "HKCU:\$($entry.SubKey)" -Name $entry.Name -ErrorAction SilentlyContinue
        if ($null -eq $item -or $item.($entry.Name) -ne $entry.Value) { return $false }
    }
    return $true
}

# The taskbar, search and consumer-features actions and both status probes
# (Get-HardeningStatus, Get-WCSystemProbe) share these lists so a status can
# only report what the action itself writes. Restore $null removes the value.
function Get-TaskbarDebloatEntries {
    $advanced = 'Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced'
    @(
        @{ SubKey = $advanced; Name = 'ShowTaskViewButton'; Value = 0; Restore = 1 }
        @{ SubKey = $advanced; Name = 'TaskbarDa'; Value = 0; Restore = $null }   # Widgets button
        @{ SubKey = $advanced; Name = 'TaskbarMn'; Value = 0; Restore = $null }   # Chat button
        @{ SubKey = 'Software\Microsoft\Windows\CurrentVersion\Search'; Name = 'SearchboxTaskbarMode'; Value = 0; Restore = 2 }
        @{ SubKey = 'Software\Policies\Microsoft\Windows\Explorer'; Name = 'HidePeopleBar'; Value = 1; Restore = $null }
        @{ SubKey = 'Software\Microsoft\Windows\CurrentVersion\Policies\Explorer'; Name = 'HideSCAMeetNow'; Value = 1; Restore = $null }
    )
}

# Machine policies written by earlier Taskbar Debloat versions. They removed
# Widgets for every user and locked the Settings switches, so they are removed
# when they still hold the value WinCommander wrote.
function Get-LegacyTaskbarMachinePolicies {
    @(
        @{ Path = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\Windows Feeds'; Name = 'EnableFeeds'; Value = 0 }
        @{ Path = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\Windows Chat'; Name = 'ChatIcon'; Value = 3 }
        @{ Path = 'HKLM:\SOFTWARE\Policies\Microsoft\Dsh'; Name = 'AllowNewsAndInterests'; Value = 0 }
    )
}

function Test-TaskbarDebloated {
    return (Test-UserDwordEntries -Entries (Get-TaskbarDebloatEntries))
}

# Windows 11 web results in Search need the per-user policy as well as
# BingSearchEnabled; BingSearchEnabled alone only covers older builds.
function Get-BingSearchEntries {
    @(
        @{ SubKey = 'Software\Microsoft\Windows\CurrentVersion\Search'; Name = 'BingSearchEnabled'; Value = 0; Restore = 1 }
        @{ SubKey = 'Software\Policies\Microsoft\Windows\Explorer'; Name = 'DisableSearchBoxSuggestions'; Value = 1; Restore = $null }
    )
}

function Test-BingSearchDisabled {
    return (Test-UserDwordEntries -Entries (Get-BingSearchEntries))
}

# Per-user ContentDeliveryManager switches that stop Windows silently
# installing promoted apps. They work on every edition, unlike the
# DisableWindowsConsumerFeatures policy (Enterprise and Education only).
function Get-ConsumerFeatureEntries {
    $cdm = 'Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager'
    @('SilentInstalledAppsEnabled', 'PreInstalledAppsEnabled', 'PreInstalledAppsEverEnabled', 'OemPreInstalledAppsEnabled') |
        ForEach-Object { @{ SubKey = $cdm; Name = $_; Value = 0; Restore = 1 } }
}

function Test-ConsumerFeaturesPolicyEdition {
    $edition = (Get-ItemProperty -Path 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion' -Name 'EditionID' -ErrorAction SilentlyContinue).EditionID
    return [bool]("$edition" -match '^(Enterprise|Education|IoTEnterprise)')
}

function Test-ConsumerFeaturesDisabled {
    if (Test-UserDwordEntries -Entries (Get-ConsumerFeatureEntries)) { return $true }
    $policy = Get-ItemProperty -Path 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\CloudContent' -Name 'DisableWindowsConsumerFeatures' -ErrorAction SilentlyContinue
    return [bool](($null -ne $policy) -and $policy.DisableWindowsConsumerFeatures -eq 1 -and (Test-ConsumerFeaturesPolicyEdition))
}

function Schedule-SSDOptimization {
    <#
    .SYNOPSIS
        Issues TRIM (ReTrim) on the specified drive, immediately or deferred via a Scheduled Task.
    .DESCRIPTION
        When -Immediate is specified (the interactive/lockdown erase path), runs
        Optimize-Volume -ReTrim synchronously on SSD/NVMe volumes so freed blocks
        are flushed to the controller before the session ends — closing the
        forensic window that existed with the old deferred approach.
        When -Immediate is not specified (legacy/background callers), falls back to
        the original deferred Scheduled Task at the next 30-minute boundary.
        Either path is a no-op for HDD/Unknown media types.
    #>
    param(
        [Parameter(Mandatory = $true)]
        [string]$DriveLetter,
        # KT: Immediate=$true = synchronous ReTrim now (interactive erase path).
        # Immediate=$false = deferred Scheduled Task (preserved for any callers
        # that explicitly want deferred behaviour; the auto-erase scheduled path
        # does not call this function at all, so its semantics are unaffected).
        [switch]$Immediate
    )

    $drive = $DriveLetter.TrimEnd(':').TrimEnd('\')

    # Media-type gate: only TRIM SSD/NVMe; skip HDD/Unknown (ReTrim is pointless there).
    $isSSD = $false
    try {
        $vol = Get-Volume -DriveLetter $drive -ErrorAction SilentlyContinue
        if ($vol) {
            $partition = Get-Partition -DriveLetter $drive -ErrorAction SilentlyContinue
            if ($partition) {
                $disk = Get-Disk -Number $partition.DiskNumber -ErrorAction SilentlyContinue
                if ($disk) {
                    $physDisk = Get-PhysicalDisk -ErrorAction SilentlyContinue |
                        Where-Object { $_.DeviceId -eq $disk.Number }
                    if ($physDisk -and $physDisk.MediaType -in @('SSD', 'NVMe')) {
                        $isSSD = $true
                    }
                }
            }
        }
    } catch {}
    if (-not $isSSD) { return }

    if ($Immediate) {
        # Synchronous ReTrim — blocks until the controller has processed the
        # hint, so freed blocks are unrecoverable before this call returns.
        try {
            Optimize-Volume -DriveLetter $drive -ReTrim -ErrorAction SilentlyContinue
        } catch {}
        return
    }

    # Deferred path (legacy behaviour): schedule at next 30-minute boundary.
    $taskName = "WinCommander SSD Trim $drive"
    $now = Get-Date
    if ($now.Minute -lt 30) {
        $targetTime = $now.Date.AddHours($now.Hour).AddMinutes(30)
    } else {
        $targetTime = $now.Date.AddHours($now.Hour + 1)
    }

    $action = New-ScheduledTaskAction -Execute "powershell.exe" -Argument "-NoProfile -WindowStyle Hidden -Command `"Optimize-Volume -DriveLetter $drive -ReTrim`""
    $trigger = New-ScheduledTaskTrigger -Once -At ($targetTime.ToString("HH:mm"))
    $principal = New-ScheduledTaskPrincipal -UserId "NT AUTHORITY\SYSTEM" -LogonType ServiceAccount -RunLevel Highest
    $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -StartWhenAvailable -DeleteExpiredTaskAfter (New-TimeSpan -Minutes 1)

    try {
        $existing = Get-ScheduledTask -TaskPath $script:WinCommanderTaskPath -TaskName $taskName -ErrorAction SilentlyContinue
        if (-not $existing) { $existing = Get-ScheduledTask -TaskPath $script:LegacySystemMaintenanceTaskPath -TaskName "SM-TR-$drive" -ErrorAction SilentlyContinue }
        if ($existing) { return }
        Initialize-WinCommanderTaskFolder
        Register-ScheduledTask -TaskPath $script:WinCommanderTaskPath -TaskName $taskName -Description "WinCommander SSD Trim: one-time TRIM of drive $drive after secure deletion." -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Force -ErrorAction Stop | Out-Null
    } catch {}
}

function _WC-EnsureTokenPrivileges {
    # Admin tokens carry SeTakeOwnership / SeRestore / SeBackup but Windows
    # leaves them disabled. A plain Get-Acl / Set-Acl on an HKLM\SYSTEM key
    # that grants admins only ReadKey will fail with "unauthorized
    # operation" until these are turned on. Idempotent; the C# type is
    # cached and the enable calls are no-ops after the first invocation.
    # Duplicates the helper in privacy/telemetry.ps1 so privacy/cleanup
    # can take ownership without depending on the telemetry module being
    # loaded.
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

function _WC-RemoveRegKeyOwnershipAware {
    # Secure-erase + delete a registry subtree, taking ownership where admins
    # only have ReadKey (e.g. HKLM\SYSTEM\...\bam\State\UserSettings\<SID>).
    # Fast path first — most keys don't need the ACL dance.
    # NOTE: does NOT handle PnP device-instance keys whose hidden Properties
    # subkey is kernel-protected (USBSTOR\*, USB\*, BTHENUM\*). Use
    # `pnputil /remove-device` for those.
    param([Parameter(Mandatory)][string]$Path)

    if (-not (Test-Path $Path)) { return $true }

    try {
        Invoke-7Erase -Path $Path -Type Registry
        if (-not (Test-Path $Path)) { return $true }
    } catch {}

    _WC-EnsureTokenPrivileges
    $admins = New-Object System.Security.Principal.SecurityIdentifier 'S-1-5-32-544'

    # Walk the subtree, take ownership + grant FullControl on every key
    # (deepest-first so the root takeover doesn't get blocked by a child
    # the kernel re-locked while we were enumerating).
    $all = @()
    try {
        $all = @(Get-ChildItem -LiteralPath $Path -Recurse -ErrorAction SilentlyContinue | ForEach-Object { $_.PSPath })
    } catch {}
    $all += $Path
    $all = $all | Sort-Object -Property { ($_ -split '\\').Count } -Descending

    foreach ($p in $all) {
        try {
            $acl = Get-Acl -Path $p -ErrorAction Stop
            $acl.SetOwner($admins)
            Set-Acl -Path $p -AclObject $acl -ErrorAction Stop
            $aclGrant = Get-Acl -Path $p
            $rule = New-Object System.Security.AccessControl.RegistryAccessRule(
                $admins, 'FullControl',
                'ContainerInherit,ObjectInherit', 'None', 'Allow')
            $aclGrant.AddAccessRule($rule)
            Set-Acl -Path $p -AclObject $aclGrant -ErrorAction Stop
        } catch {}
    }

    try { Invoke-7Erase -Path $Path -Type Registry } catch {}
    return (-not (Test-Path $Path))
}

function Test-WCShredFailureSilenced {
    # Callers that pass -ErrorAction SilentlyContinue to Remove-ItemSecure asked
    # for a best-effort erase; honour that for an erase that did not take, but
    # never for other refusals (Group Policy, a missing file).
    param([Parameter(Mandatory = $true)]$ErrorRecord)
    return ($ErrorRecord.Exception.Data['WCShredFailed'] -eq $true -and $ErrorActionPreference -in @('SilentlyContinue', 'Ignore'))
}
function Remove-ItemSecure {
    <#
    .SYNOPSIS
        A secure drop-in replacement for Remove-Item and Remove-ItemProperty that uses Invoke-7Erase.
    .DESCRIPTION
        This function identifies if the target is a file, folder, registry key, or registry property
        and routes it to the secure Invoke-7Erase function.
    #>
    param(
        [Parameter(Mandatory = $true, ValueFromPipeline = $true, ValueFromPipelineByPropertyName = $true)]
        [string[]]$Path,
        [string]$Name, # For registry properties
        [switch]$Recurse,
        [switch]$Force,
        [string]$Filter,
        [string]$Include,
        [string]$Exclude,
        [Parameter(ValueFromRemainingArguments=$true)]
        $RemainingArgs
    )

    foreach ($p in $Path) {
        if ($Name) {
            # Registry property erase
            try { Invoke-7Erase -Path $p -Type "RegistryProperty" -Name $Name }
            catch { if (Test-WCShredFailureSilenced $_) { continue }; throw }
            continue
        }

        $item = Get-Item -LiteralPath $p -Force -ErrorAction SilentlyContinue
        if (-not $item) { continue }

        $type = "File"
        if ($item.PSIsContainer) {
            if ($item.PSProvider.Name -eq "Registry") { $type = "Registry" }
            else { $type = "File" } # Invoke-7Erase handles directories under "File" type
        }
        elseif ($item.PSProvider.Name -eq "Registry") {
            $type = "Registry"
        }

        # Use original input path ($p) — $item.FullName is empty for registry keys
        try { Invoke-7Erase -Path $p -Type $type }
        catch { if (Test-WCShredFailureSilenced $_) { continue }; throw }
    }
}

# ── Shred policy (script-scope) ────────────────────────────────────────────
# Set-ShredPolicy writes these; Invoke-7Erase reads them.
# Defaults: 1 pass, media-aware OFF (so multi-pass runs on SSD by default).
if ($null -eq $script:WC_SHRED_PASSES)        { $script:WC_SHRED_PASSES        = 1     }
if ($null -eq $script:WC_SHRED_MEDIA_AWARE)   { $script:WC_SHRED_MEDIA_AWARE   = $false }

function Set-ShredPolicy {
    <#
    .SYNOPSIS
        Persist the shred-pass count and media-aware flag for Invoke-7Erase.
    .DESCRIPTION
        Called at PS startup when shredPasses / shredMediaAwareEnabled are configured.
        Both values live as script-scoped vars so every subsequent Invoke-7Erase call
        in the same session honours the configured policy without extra args.
    .PARAMETER Passes
        Number of overwrite passes (1–7). Default 1.
    .PARAMETER MediaAware
        When $true, forces Passes=1 for SSD/NVMe targets (multi-pass is wear without gain).
    #>
    param(
        [ValidateRange(1, 7)]
        [int]$Passes = 1,
        [bool]$MediaAware = $false
    )
    $script:WC_SHRED_PASSES      = $Passes
    $script:WC_SHRED_MEDIA_AWARE = $MediaAware
    return @{ status = "ok"; passes = $Passes; mediaAware = $MediaAware }
}

function ConvertTo-WCRegistryProviderPath {
    # Accepts HKCU:\, HKLM:\, HKCR:\, HKU:\, HKCC:\ (also with no backslash after
    # the colon), Registry::HKEY_*\, Registry::HKLM\ and
    # Microsoft.PowerShell.Core\Registry::HKEY_*\ (what .PSPath returns). Returns
    # the canonical Registry::HKEY_*\subkey form, which needs no PSDrive. A path
    # that does not start with a registry root is returned unchanged.
    param([Parameter(Mandatory = $true)][string]$Path)
    $roots = @{ HKCU = 'HKEY_CURRENT_USER'; HKLM = 'HKEY_LOCAL_MACHINE'; HKCR = 'HKEY_CLASSES_ROOT'; HKU = 'HKEY_USERS'; HKCC = 'HKEY_CURRENT_CONFIG' }
    $p = ($Path -replace '^Microsoft\.PowerShell\.Core\\', '') -replace '^Registry::', ''
    if ($p -match '^(HKCU|HKLM|HKCR|HKU|HKCC)(?::\\?|\\|$)(.*)$') { return 'Registry::' + $roots[$Matches[1]] + '\' + $Matches[2] }
    if ($p -match '^(HKEY_[A-Za-z_]+)(?:\\(.*))?$') { return 'Registry::' + $Matches[1].ToUpperInvariant() + '\' + $Matches[2] }
    return $Path
}

function New-WCShredFailure {
    # Tagged so Remove-ItemSecure can tell "this erase did not take" from the
    # Group Policy refusal, which must always propagate.
    param([Parameter(Mandatory = $true)][string]$Message)
    $exception = [System.InvalidOperationException]::new($Message)
    $exception.Data['WCShredFailed'] = $true
    return $exception
}

function Assert-WCRegistryKeyNotHiveRoot {
    # Defence in depth behind the path checks: a hive root's name has no backslash.
    param([Parameter(Mandatory = $true)]$Key)
    if ($Key.Name -notlike '*\*') {
        $name = $Key.Name
        $Key.Close()
        throw "Refusing to erase a registry hive root: $name"
    }
}

function Get-WCRegistryKeyIfPresent {
    # Opens a key read-only. $null means the key is absent; any other failure
    # (access denied, bad path) throws so a protected key is not mistaken for a
    # deleted one.
    param([Parameter(Mandatory = $true)][string]$Path)
    $key = Get-Item -LiteralPath $Path -ErrorAction SilentlyContinue -ErrorVariable getError
    if ($null -ne $key) { return $key }
    if ($getError -and $getError[0].CategoryInfo.Category -ne 'ObjectNotFound') {
        throw (New-WCShredFailure "Could not open registry key '$Path': $($getError[0].Exception.Message)")
    }
    return $null
}

function Invoke-7Erase {
    <#
    .SYNOPSIS
        Securely clears files, registry keys, or registry properties using configurable passes.
    .DESCRIPTION
        Secure-erase with a configurable RNG-overwrite pass count and MFT/directory-entry
        obfuscation. Default is a SINGLE durable RNG-overwrite pass (NIST SP 800-88: one
        pass clears conventional magnetic media; flash storage defeats extra passes via
        FTL indirection regardless of count) — not a multi-pass DoD 5220.22-M protocol.
        - Files: RNG overwrite (Passes count, default 1) + GUID rename before deletion
        - Directories: Recursive subdirectory renaming + file clearing + parent GUID rename
        - Registry: Native type-aware erasing using GetValueKind() for precision
        TRIM behaviour: at the outermost call boundary, each touched SSD/NVMe drive letter
        is ReTrimmed exactly once, synchronously, before the function returns.
        Pass count: defaults to $script:WC_SHRED_PASSES (set by Set-ShredPolicy; default 1,
        user-configurable up to 7 — extra passes buy nothing on flash and are wear only).
        Media-aware: when $script:WC_SHRED_MEDIA_AWARE is $true AND the target volume is
        SSD/NVMe, Passes is forced to 1 — multi-pass on flash is wear without forensic gain.
        NOTE: the -Passes parameter overrides the script-scope default for callers that
        need a one-off count (e.g. the registry property path below).
    #>
    param(
        [Parameter(Mandatory = $true)]
        [string]$Path,
        [Parameter(Mandatory = $false)]
        [ValidateSet("File", "Registry", "RegistryProperty", "Folder")]
        [string]$Type = "File",
        [string]$Name, # Only for RegistryProperty
        [ValidateRange(1, 7)]
        [int]$Passes = $script:WC_SHRED_PASSES
    )

    if ($Type -eq 'RegistryProperty' -and $Name) { Assert-WCNotDomainPolicy -Path $Path -Name $Name }
    elseif ($Type -eq 'Registry') { Assert-WCNotDomainPolicy -Path $Path -Subtree }

    # Track recursion depth so we issue TRIM exactly once per outermost erase
    # operation — not once per file in a directory walk.
    if ($null -eq $script:WC_7ERASE_DEPTH) { $script:WC_7ERASE_DEPTH = 0 }
    $isOutermost = ($script:WC_7ERASE_DEPTH -eq 0)
    if ($isOutermost) { $script:WC_TRIM_DRIVES = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase) }
    $script:WC_7ERASE_DEPTH++

    # Collect affected drive letters for synchronous TRIM at outermost return
    if ($Type -eq "File" -or $Type -eq "Folder") {
        $drive = (Split-Path -Path $Path -Qualifier)
        if ($drive) { [void]$script:WC_TRIM_DRIVES.Add($drive) }
    }

    # Media-aware gate: when enabled, cap passes to 1 on SSD/NVMe volumes.
    # Multi-pass overwrite on flash storage only wears the cells — the
    # controller's FTL means the old sectors may not be overwritten at all,
    # so additional passes give no forensic benefit while burning P/E cycles.
    if ($script:WC_SHRED_MEDIA_AWARE -and ($Type -eq "File" -or $Type -eq "Folder")) {
        $driveLetter = (Split-Path -Path $Path -Qualifier).TrimEnd(':').TrimEnd('\')
        if ($driveLetter) {
            try {
                $vol = Get-Volume -DriveLetter $driveLetter -ErrorAction SilentlyContinue
                if ($vol) {
                    $part = Get-Partition -DriveLetter $driveLetter -ErrorAction SilentlyContinue
                    if ($part) {
                        $disk = Get-Disk -Number $part.DiskNumber -ErrorAction SilentlyContinue
                        if ($disk) {
                            $phys = Get-PhysicalDisk -ErrorAction SilentlyContinue |
                                Where-Object { $_.DeviceId -eq $disk.Number }
                            if ($phys -and $phys.MediaType -in @('SSD', 'NVMe')) {
                                $Passes = 1
                            }
                        }
                    }
                }
            } catch {}
        }
    }

    # Wrap erase body so depth counter and TRIM flush run on every exit path
    # (return, throw, or fall-through).
    try {
        if ($Type -eq "Registry" -or $Type -eq "RegistryProperty") {
            # A registry ProviderPath ("HKEY_CURRENT_USER\...") carries no provider
            # prefix, so no registry cmdlet can resolve it again. Keep a form they can.
            $Path = ConvertTo-WCRegistryProviderPath -Path $Path
            if ($Path -notmatch '^Registry::HKEY_[A-Z_]+\\') { throw "Not a registry path: $Path" }
            $subPath = ($Path -replace '^Registry::HKEY_[A-Z_]+\\', '').TrimEnd('\')
            if ($subPath -eq '') { throw "Refusing to erase a registry hive root: $Path" }
            if (@($subPath -split '\\' | Where-Object { $_ -in @('', '.', '..') }).Count -gt 0) {
                throw "Refusing a registry path with empty or relative segments: $Path"
            }
            $Path = $Path.TrimEnd('\')
            # The guard at the top saw the caller's spelling; HKU:\<sid>\..., HKCU:Software\...
            # and Registry::HKLM\... only become recognisable once normalised.
            if ($Type -eq 'RegistryProperty' -and $Name) { Assert-WCNotDomainPolicy -Path $Path -Name $Name }
            elseif ($Type -eq 'Registry') { Assert-WCNotDomainPolicy -Path $Path -Subtree }
        }
        else {
            # Convert to provider path — use -LiteralPath so brackets/wildcards in
            # folder names are not expanded, causing silent early return with no deletion.
            $resolved = Resolve-Path -LiteralPath $Path -ErrorAction SilentlyContinue
            if (-not $resolved) { throw "Path not found: $Path" }
            $Path = $resolved.ProviderPath
        }

        $rng = [System.Security.Cryptography.RandomNumberGenerator]::Create()

        if ($Type -eq "File") {
            $file = Get-Item -LiteralPath $Path -Force -ErrorAction SilentlyContinue
            if ($null -eq $file) { throw "Item not found: $Path" }

            if ($file.PSIsContainer) {
                # PHASE 1: Erase all files recursively
                Get-ChildItem -LiteralPath $Path -Recurse -Force | Where-Object { -not $_.PSIsContainer } | ForEach-Object {
                    Invoke-7Erase -Path $_.FullName -Type "File"
                }

                # PHASE 2: Obfuscate subdirectory names (deepest first to avoid path conflicts)
                Get-ChildItem -LiteralPath $Path -Recurse -Force -Directory |
                Sort-Object -Property FullName -Descending |
                ForEach-Object {
                    $guid = [Guid]::NewGuid().ToString()
                    try {
                        Rename-Item -LiteralPath $_.FullName -NewName $guid -Force -ErrorAction SilentlyContinue
                    }
                    catch {}
                }

                # PHASE 3: Obfuscate parent directory name and delete
                $guid = [Guid]::NewGuid().ToString()
                $parent = Split-Path $Path
                if (Rename-Item -LiteralPath $Path -NewName $guid -Force -ErrorAction SilentlyContinue -PassThru) {
                    $Path = Join-Path $parent $guid
                }

                # Release the file handles opened by the per-file wipe above
                # before attempting removal — otherwise the first Remove-Item
                # races the .NET finalizers and fails intermittently.
                [GC]::Collect(); [GC]::WaitForPendingFinalizers(); Start-Sleep -Milliseconds 150

                # Escalating retry loop: Remove-Item -> .NET Delete (extended
                # \\?\ path beats the 260-char MAX_PATH limit) -> cmd rd. Up to
                # 4 rounds absorbs transient Defender/Explorer locks. Only throw
                # if the folder is STILL on disk after every fallback, so the UI
                # never shows a green checkmark over an un-shredded folder.
                $clean = $Path.TrimEnd('\')
                $long  = if ($clean -like '\\?\*') { $clean } else { '\\?\' + $clean }
                $tries = 0
                while ((Test-Path -LiteralPath $Path) -and ($tries -lt 4)) {
                    $tries++
                    try { Remove-Item -LiteralPath $Path -Recurse -Force -ErrorAction Stop } catch {}
                    if (Test-Path -LiteralPath $Path) { try { [System.IO.Directory]::Delete($long, $true) } catch {} }
                    if (Test-Path -LiteralPath $Path) { & cmd /c "rd /s /q `"$clean`"" *>$null }
                    if (Test-Path -LiteralPath $Path) { Start-Sleep -Milliseconds 250 }
                }
                if (Test-Path -LiteralPath $Path) {
                    throw "Could not delete folder '$Path' after $tries attempts (locked file, deny ACL, or in-use handle)."
                }
                return @{ status = "ok"; deleted = $true; type = "folder" }
            }

            $size = $file.Length
            if ($size -gt 0) {
                $filestream = $null
                try {
                    $filestream = [System.IO.File]::Open($Path, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Write, [System.IO.FileShare]::None)
                    for ($i = 0; $i -lt $Passes; $i++) {
                        $buffer = New-Object byte[] 65536
                        $written = 0
                        while ($written -lt $size) {
                            $toWrite = [Math]::Min($buffer.Length, $size - $written)
                            $rng.GetBytes($buffer)
                            $filestream.Write($buffer, 0, $toWrite)
                            $written += $toWrite
                        }
                        $filestream.Position = 0
                        # Flush($true) = FlushFileBuffers so the overwrite bytes
                        # actually reach the disk before the GUID-rename + delete.
                        # A bare .Flush() only empties the .NET buffer to the OS
                        # cache, which may coalesce passes and never physically
                        # write — defeating the point of the overwrite.
                        $filestream.Flush($true)
                    }
                }
                catch {}
                finally {
                    if ($null -ne $filestream) {
                        $filestream.Close()
                        $filestream.Dispose()
                    }
                }
            }

            # Obfuscate MFT entry: Rename to GUID before deletion
            $randomName = [Guid]::NewGuid().ToString()
            $parent = Split-Path $Path
            if (Rename-Item -LiteralPath $Path -NewName $randomName -Force -ErrorAction SilentlyContinue -PassThru) {
                $Path = Join-Path $parent $randomName
            }
            try {
                Remove-Item -LiteralPath $Path -Force -ErrorAction Stop
            } catch {
                throw "Could not delete file '$Path': $($_.Exception.Message)"
            }
            return @{ status = "ok"; deleted = $true; type = "file" }
        }
        elseif ($Type -eq "Registry") {
            $item = Get-WCRegistryKeyIfPresent -Path $Path
            if ($null -eq $item) { return }
            Assert-WCRegistryKeyNotHiveRoot -Key $item
            try { $valueNames = @($item.GetValueNames()) } finally { $item.Close() }

            # One stubborn value or subkey must not stop its siblings being erased;
            # the read-back below decides whether the erase worked.
            $lastError = $null

            # Overwrite all values in this key
            foreach ($valName in $valueNames) {
                try { Invoke-7Erase -Path $Path -Type "RegistryProperty" -Name $valName }
                catch { $lastError = $_.Exception.Message }
            }

            # Recursively erase subkeys
            foreach ($child in @(Get-ChildItem -LiteralPath $Path -ErrorAction SilentlyContinue)) {
                try { Invoke-7Erase -Path $child.PSPath -Type "Registry" }
                catch { $lastError = $_.Exception.Message }
            }

            Remove-Item -LiteralPath $Path -Recurse -Force -ErrorAction SilentlyContinue
            # Read back independently of the cmdlets above, which are silenced.
            if ($null -ne (Get-WCRegistryKeyIfPresent -Path $Path)) {
                $detail = if ($lastError) { " ($lastError)" } else { '' }
                throw (New-WCShredFailure "Shred failed - registry key still present: $Path$detail")
            }
        }
        elseif ($Type -eq "RegistryProperty") {
            if (-not $Name) { return }

            # Read the kind from the key itself so every path spelling works
            # and the overwrite keeps the value's type.
            $regKey = Get-WCRegistryKeyIfPresent -Path $Path
            if ($null -eq $regKey) { return }
            Assert-WCRegistryKeyNotHiveRoot -Key $regKey
            try {
                if (@($regKey.GetValueNames()) -notcontains $Name) { return }
                $valueKind = [string]$regKey.GetValueKind($Name)
            }
            finally { $regKey.Close() }

            if ($valueKind -notin @('String', 'ExpandString', 'Binary', 'DWord', 'MultiString', 'QWord')) { $valueKind = 'String' }

            for ($i = 0; $i -lt $Passes; $i++) {
                $randomValue = $null
                switch ($valueKind) {
                    'DWord' {
                        $bytes = [Byte[]]::new(4)
                        $rng.GetBytes($bytes)
                        $randomValue = [BitConverter]::ToInt32($bytes, 0)
                    }
                    'QWord' {
                        $bytes = [Byte[]]::new(8)
                        $rng.GetBytes($bytes)
                        $randomValue = [BitConverter]::ToInt64($bytes, 0)
                    }
                    'Binary' {
                        $randomValue = New-Object byte[] 64
                        $rng.GetBytes($randomValue)
                    }
                    'MultiString' {
                        $randomValue = @([Guid]::NewGuid().ToString(), [Guid]::NewGuid().ToString())
                    }
                    Default {
                        # String or ExpandString
                        $randomValue = [Guid]::NewGuid().ToString()
                    }
                }
                # An overwrite that fails must not stop the delete; the read-back decides.
                Set-ItemProperty -LiteralPath $Path -Name $Name -Value $randomValue -Type $valueKind -ErrorAction SilentlyContinue
            }

            Remove-ItemProperty -LiteralPath $Path -Name $Name -Force -ErrorAction SilentlyContinue
            $after = Get-WCRegistryKeyIfPresent -Path $Path
            if ($null -ne $after) {
                try { $stillThere = @($after.GetValueNames()) -contains $Name } finally { $after.Close() }
                if ($stillThere) { throw (New-WCShredFailure "Shred failed - registry value still present: $Path [$Name]") }
            }
        }
    }
    finally {
        $script:WC_7ERASE_DEPTH--
        # At the outermost call boundary, synchronously TRIM every touched
        # SSD/NVMe drive exactly once — closing the forensic window.
        if ($isOutermost) {
            foreach ($d in @($script:WC_TRIM_DRIVES)) {
                Schedule-SSDOptimization -DriveLetter $d -Immediate
            }
            $script:WC_TRIM_DRIVES = $null
            $script:WC_7ERASE_DEPTH = $null
        }
    }
}
