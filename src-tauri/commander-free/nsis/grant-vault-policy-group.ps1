[CmdletBinding()]
param()

# Adds the account that is running setup to the local Vault policy group by
# SID. The group is optional delegation: failures are reported, never fatal.
# A direct membership is required because a nested Administrators group is
# deny-only in a non-elevated UAC token.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$groupName = 'WinCommander Vault Policy Administrators'
try {
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User
    # A setup run by the service (silent update) has no person to delegate to.
    if ($sid.Value -in @('S-1-5-18', 'S-1-5-19', 'S-1-5-20')) {
        Write-Output "Vault policy group membership skipped for service account $($sid.Value)."
        exit 0
    }
    $group = Get-LocalGroup -Name $groupName -ErrorAction Stop
    try {
        # -Member takes a SID string; a SecurityIdentifier object is rejected.
        Add-LocalGroupMember -SID $group.SID -Member $sid.Value -ErrorAction Stop
        Write-Output "Vault policy group membership granted to $($sid.Value)."
    } catch {
        if ([string]$_.FullyQualifiedErrorId -notlike 'MemberExists,*' -and $_.Exception.GetType().Name -ne 'MemberExistsException') { throw }
        Write-Output "Vault policy group already contains $($sid.Value)."
    }
    exit 0
} catch {
    Write-Output "Vault policy group membership was not granted: $($_.Exception.Message)"
    exit 1
}
