[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$Path
)

# Setup runs this immediately before it executes a third-party installer from
# its private staging directory. Exit 0 only for a valid Authenticode
# signature chained to a trusted root and issued to Microsoft Corporation.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

try {
    $signature = Get-AuthenticodeSignature -LiteralPath $Path
} catch {
    Write-Output "Signature check failed: $($_.Exception.Message)"
    exit 2
}
if ($signature.Status -ne [System.Management.Automation.SignatureStatus]::Valid -or $null -eq $signature.SignerCertificate) {
    Write-Output "Signature is not valid: $($signature.Status)"
    exit 2
}
$subject = $signature.SignerCertificate.Subject
if ($subject -notmatch '(?:^|,\s*)CN=Microsoft Corporation(?:,|$)' -or $subject -notmatch '(?:^|,\s*)O=Microsoft Corporation(?:,|$)') {
    Write-Output "Unexpected signer: $subject"
    exit 3
}
Write-Output "Verified Microsoft signature: $subject"
exit 0
