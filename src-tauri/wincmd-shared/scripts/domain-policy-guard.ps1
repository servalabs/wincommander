# Group Policy ownership guard, copied from commander-free/scripts/core/utils.ps1
# because the shared modules run without Free's encrypted core. Edit utils.ps1
# first; tools/tests/domain-policy-shared.test.ps1 fails when the copies differ.
$script:WCDomainPolicyState = $null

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

