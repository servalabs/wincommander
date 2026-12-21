# Runs the real Test-ImDiskInstallerSignature against mocked signature results.
# No installer is downloaded or run, and no real file is signed or inspected.
$ErrorActionPreference = 'Stop'
$source = Join-Path $PSScriptRoot '../src-tauri/commander-free/scripts/core/utils.ps1'
$errors = $null
$ast = [Management.Automation.Language.Parser]::ParseFile($source, [ref]$null, [ref]$errors)
if ($errors.Count) { throw ($errors | Out-String) }
foreach ($name in @('ConvertFrom-X500DistinguishedName', 'Test-X500SubjectCommonName', 'Test-ImDiskInstallerSignature')) {
    $node = $ast.Find({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name }, $true)
    if ($null -eq $node) { throw "Missing function $name" }
    . ([scriptblock]::Create($node.Extent.Text))
}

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
# The pinned text hidden inside a longer subject must not pass.
Assert-Rejected 'pinned text after an escaped comma in another value' (New-Signature 'Valid' "O=Example\, CN=$publisher, CN=Example Software Ltd, C=SE")
Assert-Rejected 'pinned text inside a quoted value' (New-Signature 'Valid' "OU=`"x, CN=$publisher, y`", CN=Example Software Ltd, C=SE")
Assert-Rejected 'pinned text inside a quoted CN' (New-Signature 'Valid' "CN=`"Example, CN=$publisher`", C=SE")
Assert-Rejected 'pinned text with another letter in place of the accents' (New-Signature 'Valid' 'CN=LAGERKVIST TEKNISK RADGIVNING I BORAS HB, C=SE')
Assert-Rejected 'pinned text with wildcard-matched characters' (New-Signature 'Valid' 'CN=LAGERKVIST TEKNISK RXDGIVNING I BORYS HB, C=SE')
Assert-Rejected 'different case' (New-Signature 'Valid' "CN=$($publisher.ToLowerInvariant()), C=SE")
Assert-Rejected 'two common names, one pinned' (New-Signature 'Valid' "CN=$publisher, CN=Example Software Ltd, C=SE")
Assert-Rejected 'pinned CN in the same RDN as another CN' (New-Signature 'Valid' "OU=x+CN=$publisher, CN=Example Software Ltd")
Assert-Rejected 'pinned name only as an OU' (New-Signature 'Valid' "OU=$publisher, CN=Example Software Ltd")
Assert-Rejected 'trailing text after a quoted value' (New-Signature 'Valid' "CN=`"$publisher`"x, C=SE")
Assert-Rejected 'unterminated quote' (New-Signature 'Valid' "CN=`"$publisher, C=SE")
Assert-Rejected 'malformed subject' (New-Signature 'Valid' "CN$publisher")
Assert-Rejected 'unparseable bytes value' (New-Signature 'Valid' 'CN=#0C0141, C=SE')
Assert-Rejected 'empty subject' (New-Signature 'Valid' '')

# A backslash is never decoded: a literal backslash sequence must not read as another letter.
Assert-Rejected 'hex escape for the accents' (New-Signature 'Valid' 'CN=LAGERKVIST TEKNISK R\C3\85DGIVNING I BOR\C3\85S HB, C=SE')
Assert-Rejected 'escaped space' (New-Signature 'Valid' "CN=LAGERKVIST\ TEKNISK R${a}DGIVNING I BOR${a}S HB, C=SE")
Assert-Rejected 'backslash in a quoted CN' (New-Signature 'Valid' "CN=`"\$publisher`", C=SE")

# Other valid spellings of the same CN are accepted.
# Shape of a real extended-validation subject: unknown attribute types are written as OID.<dotted>.
Assert-Accepted 'real-world subject with OID attribute types' (New-Signature 'Valid' ("CN=$publisher, O=$publisher, STREET=Example Street 1, L=Bor${a}s, S=V$([char]0x00E4)stra G$([char]0x00F6)taland, C=SE, OID.1.3.6.1.4.1.311.60.2.1.3=SE, SERIALNUMBER=000000-0000, OID.2.5.4.15=Private Organization"))
Assert-Accepted 'CN written as an OID' (New-Signature 'Valid' "OID.2.5.4.3=$publisher, C=SE")
Assert-Rejected 'two CNs, one as an OID' (New-Signature 'Valid' "CN=$publisher, OID.2.5.4.3=Example Software Ltd")
Assert-Accepted 'quoted CN' (New-Signature 'Valid' "CN=`"$publisher`", C=SE")
Assert-Accepted 'semicolon separated' (New-Signature 'Valid' "O=Example; CN=$publisher; C=SE")
Assert-Accepted 'no spaces after commas' (New-Signature 'Valid' "O=Example,CN=$publisher,C=SE")
Assert-Accepted 'decomposed accents' (New-Signature 'Valid' ("CN=" + $publisher.Replace([string][char]0x00C5, "A$([char]0x030A)") + ', C=SE'))

# The parser itself.
$parsed = ConvertFrom-X500DistinguishedName 'CN="A, B", O="C, D"+OU=E, C=SE'
if ($parsed.Count -ne 4 -or $parsed[0].Value -ne 'A, B' -or $parsed[1].Value -ne 'C, D' -or $parsed[2].Type -ne 'OU' -or $parsed[1].Rdn -ne $parsed[2].Rdn -or $parsed[3].Rdn -ne ($parsed[2].Rdn + 1)) { throw 'Subject parsing is wrong.' }
if ($null -ne (ConvertFrom-X500DistinguishedName 'CN=a\6E, C=SE')) { throw 'A backslash must be rejected.' }
if ($null -ne (ConvertFrom-X500DistinguishedName 'CN=a,')) { throw 'A trailing comma must be rejected.' }
if ($null -ne (ConvertFrom-X500DistinguishedName $null)) { throw 'A null subject must be rejected.' }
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