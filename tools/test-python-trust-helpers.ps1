# Shared stand-ins for tools/test-python-trust.ps1 and tools/test-python-trust-signature.ps1 (dot-sourced).
# Get-Item, Get-Acl, Get-ChildItem, Test-Path, Get-AuthenticodeSignature and the version probe are backed
# by in-memory tables: no real ACL is read or changed, no Python is run, nothing is installed.
$ErrorActionPreference = 'Stop'
$root = Join-Path $PSScriptRoot '../src-tauri/commander-free/scripts'
$utf8 = New-Object Text.UTF8Encoding($false)
function Get-FunctionText([string]$File, [string[]]$Names) {
    $errors = $null
    $ast = [Management.Automation.Language.Parser]::ParseInput([IO.File]::ReadAllText((Resolve-Path (Join-Path $root $File)), $utf8), [ref]$null, [ref]$errors)
    if ($errors.Count) { throw ($errors | Out-String) }
    foreach ($name in $Names) {
        $found = @($ast.FindAll({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $name }, $true))
        if ($found.Count -ne 1) { throw "Expected one definition of $name, found $($found.Count)." }
        $found[0].Extent.Text
    }
}
foreach ($text in @(Get-FunctionText 'core/utils.ps1' @('ConvertFrom-X500DistinguishedName', 'Test-X500SubjectCommonName', 'Test-PathWritableOnlyByTrustedPrincipals'))) { . ([scriptblock]::Create($text)) }
foreach ($text in @(Get-FunctionText 'modules/dependencies/dependencies.ps1' @('Test-TrustedPythonExe', 'Find-Python312Exe'))) { . ([scriptblock]::Create($text)) }

$SYSTEM = 'S-1-5-18'; $ADMINS = 'S-1-5-32-544'; $USERS = 'S-1-5-32-545'; $AUTH = 'S-1-5-11'; $EVERYONE = 'S-1-1-0'
$TRUSTED_INSTALLER = 'S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464'
$APP_PACKAGES = 'S-1-15-2-1'
$STANDARD_USER = 'S-1-5-21-1111111111-2222222222-3333333333-1001'
$rights = [System.Security.AccessControl.FileSystemRights]
function New-AclRule([string]$Sid, $Rights, [string]$Inherit = 'None', [string]$Prop = 'None', [string]$Type = 'Allow') {
    # An integer is a raw access mask (generic bits cannot be built into a real rule object).
    return @{ sid = $Sid; rights = $Rights; inherit = $Inherit; prop = $Prop; type = $Type; raw = ($Rights -is [int]) }
}

$script:fs = @{}
$script:sigs = @{}
$script:versions = @{}
$script:probed = @()
function Get-Key([string]$Path) { $p = $Path; if ($p.Length -gt 3) { $p = $p.TrimEnd('\') }; return $p.ToLowerInvariant() }

# Mocks (script scope so the functions under test resolve them instead of the real cmdlets).
function Test-Path {
    [CmdletBinding()] param([string]$Path, [string]$LiteralPath, [string]$PathType)
    $p = if ($LiteralPath) { $LiteralPath } else { $Path }
    $entry = $script:fs[(Get-Key $p)]
    if ($null -eq $entry) { return $false }
    if ($PathType -eq 'Leaf') { return ($entry.kind -eq 'File') }
    if ($PathType -eq 'Container') { return ($entry.kind -eq 'Dir') }
    return $true
}
function Get-Item {
    [CmdletBinding()] param([string]$LiteralPath, [switch]$Force)
    $entry = $script:fs[(Get-Key $LiteralPath)]
    if ($null -eq $entry) { throw "Cannot find path '$LiteralPath'." }
    $attributes = if ($entry.kind -eq 'File') { [IO.FileAttributes]::Archive } else { [IO.FileAttributes]::Directory }
    if ($entry.reparse) { $attributes = $attributes -bor [IO.FileAttributes]::ReparsePoint }
    return [pscustomobject]@{ Attributes = $attributes; LinkType = $entry.linkType; Target = $entry.target }
}
function Get-ChildItem {
    [CmdletBinding()] param([string]$LiteralPath, [switch]$File, [switch]$Force)
    $parent = Get-Key $LiteralPath
    foreach ($key in @($script:fs.Keys)) {
        if ($script:fs[$key].kind -eq 'File' -and [IO.Path]::GetDirectoryName($key) -eq $parent) { [pscustomobject]@{ Name = [IO.Path]::GetFileName($key); FullName = $key } }
    }
}
function Get-Acl {
    [CmdletBinding()] param([string]$LiteralPath)
    $entry = $script:fs[(Get-Key $LiteralPath)]
    if ($null -eq $entry) { throw "Cannot find path '$LiteralPath'." }
    if ($entry.aclFails) { throw 'simulated ACL read failure' }
    if (@($entry.rules | Where-Object { $_.raw }).Count) {
        # Plain objects stand in for the rules, because the real classes refuse generic bits.
        $stored = @($entry.rules)
        $owner = New-Object System.Security.Principal.SecurityIdentifier($entry.owner)
        $custom = [pscustomobject]@{ Rules = $stored; Owner = $owner }
        $custom | Add-Member -MemberType ScriptMethod -Name GetOwner -Value { param($type) return $this.Owner }
        $custom | Add-Member -MemberType ScriptMethod -Name GetAccessRules -Value {
            param($explicit, $inherited, $type)
            return @($this.Rules | ForEach-Object {
                [pscustomobject]@{ AccessControlType = [System.Security.AccessControl.AccessControlType]$_.type; PropagationFlags = [System.Security.AccessControl.PropagationFlags]$_.prop; IdentityReference = (New-Object System.Security.Principal.SecurityIdentifier($_.sid)); FileSystemRights = [int]([System.Security.AccessControl.FileSystemRights]0 -bor $(if ($_.raw) { $_.rights } else { [int][System.Security.AccessControl.FileSystemRights]$_.rights })) }
            })
        }
        return $custom
    }
    $acl = if ($entry.kind -eq 'File') { New-Object System.Security.AccessControl.FileSecurity } else { New-Object System.Security.AccessControl.DirectorySecurity }
    $acl.SetOwner((New-Object System.Security.Principal.SecurityIdentifier($entry.owner)))
    $acl.SetAccessRuleProtection($true, $false)
    foreach ($r in $entry.rules) {
        $type = [System.Security.AccessControl.AccessControlType]$r.type
        $rule = New-Object System.Security.AccessControl.FileSystemAccessRule((New-Object System.Security.Principal.SecurityIdentifier($r.sid)), [System.Security.AccessControl.FileSystemRights]$r.rights, [System.Security.AccessControl.InheritanceFlags]$r.inherit, [System.Security.AccessControl.PropagationFlags]$r.prop, $type)
        $acl.AddAccessRule($rule)
    }
    return $acl
}
function Get-AuthenticodeSignature {
    [CmdletBinding()] param([string]$FilePath)
    $s = $script:sigs[(Get-Key $FilePath)]
    if ($null -eq $s) { throw 'no signature mock' }
    if ($s.fails) { throw 'simulated signature read failure' }
    $certificate = if ($null -eq $s.subject) { $null } else { [pscustomobject]@{ Subject = $s.subject } }
    return [pscustomobject]@{ Status = $s.status; SignerCertificate = $certificate }
}
function Get-PythonVersionText {
    param([string]$Exe)
    $script:probed += $Exe
    return $script:versions[(Get-Key $Exe)]
}

$pythonSubject = 'CN=Python Software Foundation, O=Python Software Foundation, L=Beaverton, S=Oregon, C=US'
function Reset-World { $script:fs = @{}; $script:sigs = @{}; $script:versions = @{}; $script:probed = @() }
function Add-Tree([string]$File, [string]$Subject = $pythonSubject, [string]$Status = 'Valid', $FileRules = $null, [string]$Version = $null) {
    $default = @((New-AclRule $SYSTEM 'FullControl'), (New-AclRule $ADMINS 'FullControl'), (New-AclRule $USERS 'ReadAndExecute, Synchronize'))
    $script:fs[(Get-Key $File)] = @{ kind = 'File'; reparse = $false; linkType = $null; target = $null; owner = $SYSTEM; rules = $(if ($FileRules) { $FileRules } else { $default }) }
    $script:sigs[(Get-Key $File)] = @{ status = $Status; subject = $Subject }
    if ($Version) { $script:versions[(Get-Key $File)] = $Version }
    $dir = [IO.Path]::GetDirectoryName($File)
    while ($dir) {
        if (-not $script:fs.ContainsKey((Get-Key $dir))) {
            $isRoot = -not [IO.Path]::GetDirectoryName($dir)
            $dirRules = $default
            if ($isRoot) {
                $dirRules = $default + @((New-AclRule $USERS 'CreateDirectories' 'ContainerInherit'), (New-AclRule $USERS 'CreateFiles' 'ContainerInherit' 'InheritOnly'), (New-AclRule $APP_PACKAGES 'ReadAndExecute, Synchronize'))
            }
            elseif ($dir -like "$env:ProgramFiles") {
                $dirRules = @((New-AclRule $TRUSTED_INSTALLER 'FullControl'), (New-AclRule $SYSTEM 'Modify, Synchronize'), (New-AclRule $ADMINS 'Modify, Synchronize'), (New-AclRule $USERS 'ReadAndExecute, Synchronize'), (New-AclRule $USERS 'ReadAndExecute' 'ContainerInherit, ObjectInherit' 'InheritOnly'))
            }
            $script:fs[(Get-Key $dir)] = @{ kind = 'Dir'; reparse = $false; linkType = $null; target = $null; owner = $(if ($dir -like "$env:ProgramFiles") { $TRUSTED_INSTALLER } else { $SYSTEM }); rules = $dirRules }
        }
        $dir = [IO.Path]::GetDirectoryName($dir)
    }
}
function Add-Rule([string]$Path, $Rule) { $e = $script:fs[(Get-Key $Path)]; $e.rules = @($e.rules) + @($Rule) }

$program = Join-Path $env:ProgramFiles 'Python312\python.exe'
$programDir = Split-Path $program -Parent
$cRoot = [IO.Path]::GetPathRoot($program)

function Expect-Found([string]$Label, [string]$Expected) {
    $script:probed = @()
    $got = Find-Python312Exe
    if ("$got" -ne $Expected) { throw "Expected '$Expected' ($Label), got '$got'." }
}
function Expect-NotTrusted([string]$Label, [string]$Exe) {
    if (Test-TrustedPythonExe $Exe) { throw "Expected the interpreter to be refused ($Label)." }
    if (@($script:probed | Where-Object { $_ -eq $Exe }).Count) { throw "An untrusted interpreter was executed ($Label)." }
}
