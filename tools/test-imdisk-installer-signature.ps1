# Runs the real Test-ImDiskInstallerSignature against mocked signature results.
# No installer is downloaded or run, and no real file is signed or inspected.
$ErrorActionPreference = 'Stop'
$source = Join-Path $PSScriptRoot '../src-tauri/commander-free/scripts/core/utils.ps1'
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile($source, [ref]$null, [ref]$errors)
if ($errors.Count) { throw ($errors | Out-String) }
$node = $ast.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq 'Test-ImDiskInstallerSignature' }, $true)
if ($null -eq $node) { throw 'Missing function Test-ImDiskInstallerSignature' }
. ([scriptblock]::Create($node.Extent.Text))

# Written with code points so the file stays plain ASCII under Windows PowerShell 5.1.
$a = [string][char]0x00C5
$publisher = "LAGERKVIST TEKNISK R${a}DGIVNING I BOR${a}S HB"
$script:mock = $null
function Get-AuthenticodeSignature {
    [CmdletBinding()]
    param([Parameter(Mandatory = $true)][string]$FilePath)
    if ($script:mock -is [scriptblock]) { return (& $script:mock) }
    return $script:mock
}
function New-Signature([string]$Status, $Subject) {
    $certificate = if ($null -eq $Subject) { $null } else { [pscustomobject]@{ Subject = $Subject } }
    return [pscustomobject]@{ Status = $Status; SignerCertificate = $certificate }
}
function Assert-Accepted([string]$Label, $Signature) {
    $script:mock = $Signature
    $result = Test-ImDiskInstallerSignature -Path 'C:\mock\imdiskinst.exe'
    if ($null -ne $result) { throw "Expected acceptance ($Label), got: $result" }
}
function Assert-Rejected([string]$Label, $Signature) {
    $script:mock = $Signature
    $result = Test-ImDiskInstallerSignature -Path 'C:\mock\imdiskinst.exe'
    if ([string]::IsNullOrWhiteSpace($result)) { throw "Expected rejection ($Label)." }
}

Assert-Accepted 'pinned CN first' (New-Signature 'Valid' "CN=$publisher, O=$publisher, L=Bor${a}s, C=SE")
Assert-Accepted 'pinned CN last' (New-Signature 'Valid' "O=Example, C=SE, CN=$publisher")
Assert-Accepted 'pinned CN only' (New-Signature 'Valid' "CN=$publisher")

Assert-Rejected 'other publisher' (New-Signature 'Valid' 'CN=Example Software Ltd, O=Example Software Ltd, C=SE')
Assert-Rejected 'pinned name only in O=' (New-Signature 'Valid' "CN=Example Software Ltd, O=$publisher, C=SE")
Assert-Rejected 'pinned name with a prefix' (New-Signature 'Valid' "CN=Fake $publisher, C=SE")
Assert-Rejected 'pinned name with a suffix' (New-Signature 'Valid' "CN=$publisher Ltd, C=SE")
Assert-Rejected 'pinned name inside another attribute' (New-Signature 'Valid' "OU=XCN=$publisher, C=SE")
Assert-Rejected 'empty subject' (New-Signature 'Valid' '')
Assert-Rejected 'no signer certificate' (New-Signature 'Valid' $null)
foreach ($status in @('NotSigned', 'HashMismatch', 'NotTrusted', 'UnknownError', 'NotSupportedFileFormat', 'Incompatible')) {
    Assert-Rejected "status $status with the pinned CN" (New-Signature $status "CN=$publisher, C=SE")
}
Assert-Rejected 'no signature object at all' $null
Assert-Rejected 'signature without status' ([pscustomobject]@{ SignerCertificate = [pscustomobject]@{ Subject = "CN=$publisher" } })

$script:mock = { throw 'simulated read failure' }
$result = Test-ImDiskInstallerSignature -Path 'C:\mock\imdiskinst.exe'
if ($result -notlike 'Could not verify the installer signature:*') { throw "A read failure must fail closed, got: $result" }

$script:mock = New-Signature 'NotSigned' $null
$result = Test-ImDiskInstallerSignature -Path 'C:\mock\imdiskinst.exe'
if ($result -notlike '*It was not run.*') { throw 'The rejection must say the installer was not run.' }

Write-Output 'ImDisk installer signature fixture tests passed.'