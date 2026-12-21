# Checks which Python interpreters Find-Python312Exe will trust, against a mocked file system.
# Get-Item, Get-Acl, Test-Path, Get-AuthenticodeSignature and the version probe are stand-ins backed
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
$savedPath = $env:Path
try {
    function Expect-Found([string]$Label, [string]$Expected) {
        $script:probed = @()
        $got = Find-Python312Exe
        if ("$got" -ne $Expected) { throw "Expected '$Expected' ($Label), got '$got'." }
    }
    function Expect-NotTrusted([string]$Label, [string]$Exe) {
        if (Test-TrustedPythonExe $Exe) { throw "Expected the interpreter to be refused ($Label)." }
        if (@($script:probed | Where-Object { $_ -eq $Exe }).Count) { throw "An untrusted interpreter was executed ($Label)." }
    }

    # 1. The normal machine-wide install is accepted, and is not executed to read its version.
    Reset-World; Add-Tree $program
    Expect-Found 'machine-wide install' $program
    if ($script:probed.Count) { throw 'A fixed-location interpreter must not be executed for its version.' }

    # 2. A folder created at the drive root: Authenticated Users get Modify through inheritance.
    $rootPython = 'C:\Python312\python.exe'
    Reset-World
    $inherited = @((New-AclRule $SYSTEM 'FullControl'), (New-AclRule $ADMINS 'FullControl'), (New-AclRule $AUTH 'Modify, Synchronize'))
    Add-Tree $rootPython -FileRules $inherited
    Add-Rule 'C:\Python312' (New-AclRule $AUTH 'Modify, Synchronize' 'ContainerInherit, ObjectInherit')
    Expect-NotTrusted 'C:\Python312 writable by Authenticated Users' $rootPython
    Expect-Found 'nothing else installed' $null
    # ... and it must not hide a trusted install found later in the list.
    Add-Tree $program
    Expect-Found 'untrusted C:\Python312, trusted Program Files' $program

    # 3. One bad ACL entry anywhere on the file or its parents rejects the interpreter.
    $bad = @(
        @{ label = 'Users write on the file'; path = $program; rule = (New-AclRule $USERS 'Write') },
        @{ label = 'Users append on the file'; path = $program; rule = (New-AclRule $USERS 'AppendData') },
        @{ label = 'Everyone full control on the file'; path = $program; rule = (New-AclRule $EVERYONE 'FullControl') },
        @{ label = 'Users delete the file'; path = $program; rule = (New-AclRule $USERS 'Delete') },
        @{ label = 'Users change permissions on the file'; path = $program; rule = (New-AclRule $USERS 'ChangePermissions') },
        @{ label = 'Users take ownership of the file'; path = $program; rule = (New-AclRule $USERS 'TakeOwnership') },
        @{ label = 'a named account modifies the file'; path = $program; rule = (New-AclRule $STANDARD_USER 'Modify') },
        @{ label = 'Authenticated Users create files in its folder (library planting)'; path = $programDir; rule = (New-AclRule $AUTH 'CreateFiles') },
        @{ label = 'Users modify its folder'; path = $programDir; rule = (New-AclRule $USERS 'Modify') },
        @{ label = 'Users delete children of its folder'; path = $programDir; rule = (New-AclRule $USERS 'DeleteSubdirectoriesAndFiles') },
        @{ label = 'Users create files two levels up (a planted pyvenv.cfg redirects Python)'; path = (Split-Path $programDir -Parent); rule = (New-AclRule $USERS 'CreateFiles') },
        @{ label = 'inherit-only write for Users on the install folder (what its files inherited)'; path = $programDir; rule = (New-AclRule $USERS 'Modify' 'ContainerInherit, ObjectInherit' 'InheritOnly') },
        @{ label = 'inherit-only GenericAll for Users on the install folder'; path = $programDir; rule = (New-AclRule $USERS 268435456 'ContainerInherit, ObjectInherit' 'InheritOnly') },
        @{ label = 'raw GenericAll bit for Users on the file'; path = $program; rule = (New-AclRule $USERS 268435456) },
        @{ label = 'raw GenericWrite bit for Users on the file'; path = $program; rule = (New-AclRule $USERS 1073741824) },
        @{ label = 'Users delete children of the Program Files folder'; path = (Split-Path $programDir -Parent); rule = (New-AclRule $USERS 'DeleteSubdirectoriesAndFiles') },
        @{ label = 'Users delete children of the drive root'; path = $cRoot; rule = (New-AclRule $USERS 'DeleteSubdirectoriesAndFiles') },
        @{ label = 'Users change permissions on the drive root'; path = $cRoot; rule = (New-AclRule $USERS 'ChangePermissions') },
        @{ label = 'generic all for Users on its folder'; path = $programDir; rule = (New-AclRule $USERS 268435456) }
    )
    foreach ($case in $bad) {
        Reset-World; Add-Tree $program
        Add-Rule $case.path $case.rule
        Expect-NotTrusted $case.label $program
        Expect-Found $case.label $null
    }

    # 4. Things that must NOT disqualify a normal install.
    $good = @(
        @{ label = 'Users create folders in the Program Files folder (two levels up; a new folder cannot swap an existing one)'; path = (Split-Path $programDir -Parent); rule = (New-AclRule $USERS 'CreateDirectories') },
        @{ label = 'Users create files and folders in the drive root (three levels up)'; path = $cRoot; rule = (New-AclRule $USERS 'CreateFiles, CreateDirectories') },
        @{ label = 'Users create folders in the drive root'; path = $cRoot; rule = (New-AclRule $USERS 'CreateDirectories' 'ContainerInherit') },
        @{ label = 'inherit-only write for Users on the Program Files folder (applies to its children only)'; path = (Split-Path $programDir -Parent); rule = (New-AclRule $USERS 'Modify' 'ContainerInherit, ObjectInherit' 'InheritOnly') },
        @{ label = 'inherit-only read for Users on the install folder'; path = $programDir; rule = (New-AclRule $USERS 'ReadAndExecute' 'ContainerInherit, ObjectInherit' 'InheritOnly') },
        @{ label = 'Users read and execute on the file'; path = $program; rule = (New-AclRule $USERS 'ReadAndExecute, Synchronize') },
        @{ label = 'a Deny entry for Users'; path = $program; rule = (New-AclRule $USERS 'Write' 'None' 'None' 'Deny') },
        @{ label = 'TrustedInstaller full control'; path = $programDir; rule = (New-AclRule $TRUSTED_INSTALLER 'FullControl') }
    )
    foreach ($case in $good) {
        Reset-World; Add-Tree $program
        Add-Rule $case.path $case.rule
        Expect-Found $case.label $program
    }

    # 5. Ownership: whoever owns the file or a parent can rewrite its permissions.
    foreach ($target in @($program, $programDir, $cRoot)) {
        Reset-World; Add-Tree $program
        $script:fs[(Get-Key $target)].owner = $STANDARD_USER
        Expect-Found "standard user owns $target" $null
    }
    Reset-World; Add-Tree $program
    $script:fs[(Get-Key $programDir)].owner = $ADMINS
    Expect-Found 'Administrators own the folder' $program

    # 6. Reparse points (junctions, links) anywhere on the path are refused.
    foreach ($target in @($program, $programDir, (Split-Path $programDir -Parent))) {
        Reset-World; Add-Tree $program
        $script:fs[(Get-Key $target)].reparse = $true
        Expect-Found "reparse point at $target" $null
    }

    # 6b. A junction or symbolic link is followed: its target and the target's parents must pass too.
    $targetExe = 'D:\Runtimes\py312\python.exe'
    function Set-Junction([string]$Path, [string]$Target, [string]$Kind = 'Junction') {
        $e = $script:fs[(Get-Key $Path)]; $e.reparse = $true; $e.linkType = $Kind; $e.target = $Target
    }
    Reset-World; Add-Tree $program; Add-Tree $targetExe; Set-Junction $programDir 'D:\Runtimes\py312'
    Expect-Found 'junction to a protected folder' $program
    Reset-World; Add-Tree $program; Add-Tree $targetExe; Set-Junction $programDir '\??\D:\Runtimes\py312'
    Expect-Found 'junction with a native-prefix target' $program
    Reset-World; Add-Tree $program; Add-Tree $targetExe; Set-Junction $programDir 'D:\Runtimes\py312' 'SymbolicLink'
    Expect-Found 'symbolic link to a protected folder' $program
    foreach ($case in @(
        @{ label = 'target folder writable by Users'; path = 'D:\Runtimes\py312'; rule = (New-AclRule $USERS 'Modify') },
        @{ label = 'target parent allows deleting children'; path = 'D:\Runtimes'; rule = (New-AclRule $AUTH 'DeleteSubdirectoriesAndFiles') },
        @{ label = 'target drive root allows changing permissions'; path = 'D:\'; rule = (New-AclRule $EVERYONE 'ChangePermissions') }
    )) {
        Reset-World; Add-Tree $program; Add-Tree $targetExe; Set-Junction $programDir 'D:\Runtimes\py312'
        Add-Rule $case.path $case.rule
        Expect-Found "junction, $($case.label)" $null
    }
    Reset-World; Add-Tree $program; Add-Tree $targetExe; Set-Junction $programDir 'D:\Runtimes\py312'
    $script:fs[(Get-Key 'D:\Runtimes')].owner = $STANDARD_USER
    Expect-Found 'junction, target parent owned by a standard user' $null
    Reset-World; Add-Tree $program; Set-Junction $programDir 'D:\Missing\py312'
    Expect-Found 'junction to a missing folder' $null
    Reset-World; Add-Tree $program; Set-Junction $programDir ''
    Expect-Found 'junction without a target' $null
    Reset-World; Add-Tree $program; Set-Junction $programDir $programDir
    Expect-Found 'junction loop' $null
    Reset-World; Add-Tree $program; Add-Tree $targetExe; Set-Junction $programDir 'D:\Runtimes\py312' 'HardLink'
    Expect-Found 'unknown link type' $null

    # 6c. The folders Python imports from are checked too.
    foreach ($sub in @('Lib', 'DLLs', 'Lib\site-packages')) {
        $subPath = Join-Path $programDir $sub
        Reset-World; Add-Tree $program
        foreach ($s in @('Lib', 'DLLs', 'Lib\site-packages')) { $p = Join-Path $programDir $s; $script:fs[(Get-Key $p)] = @{ kind = 'Dir'; reparse = $false; linkType = $null; target = $null; owner = $SYSTEM; rules = @((New-AclRule $SYSTEM 'FullControl'), (New-AclRule $ADMINS 'FullControl'), (New-AclRule $USERS 'ReadAndExecute, Synchronize')) } }
        Expect-Found 'protected library folders' $program
        Add-Rule $subPath (New-AclRule $USERS 'CreateFiles')
        Expect-Found "Users can add modules to $sub" $null
        Reset-World; Add-Tree $program
        foreach ($s in @('Lib', 'DLLs', 'Lib\site-packages')) { $p = Join-Path $programDir $s; $script:fs[(Get-Key $p)] = @{ kind = 'Dir'; reparse = $false; linkType = $null; target = $null; owner = $SYSTEM; rules = @((New-AclRule $SYSTEM 'FullControl'), (New-AclRule $ADMINS 'FullControl'), (New-AclRule $USERS 'ReadAndExecute, Synchronize')) } }
        Add-Rule $subPath (New-AclRule $USERS 'CreateDirectories')
        Expect-Found "Users can add packages to $sub" $null
    }
    # 6d. Every library and startup/config file beside the interpreter is checked too.
    foreach ($extra in @('python3.dll', 'python312.dll', 'vcruntime140.dll', 'vcruntime140_1.dll', 'unexpected.dll', '_ctypes.pyd', 'python312.zip', 'python312._pth', 'pyvenv.cfg')) {
        Reset-World; Add-Tree $program
        $extraPath = Join-Path $programDir $extra
        Add-Tree $extraPath
        Expect-Found "protected $extra" $program
        Add-Rule $extraPath (New-AclRule $USERS 'Write')
        Expect-Found "$extra writable by Users" $null
    }
    Reset-World; Add-Tree $program; Add-Tree (Join-Path $programDir 'readme.txt')
    Add-Rule (Join-Path $programDir 'readme.txt') (New-AclRule $USERS 'Write')
    Expect-Found 'an unrelated file may be writable' $program

    # 6e. Only a full drive path is accepted (no drive-relative or rootless forms).
    foreach ($odd in @('python.exe', 'C:python.exe', '\Windows\python.exe', '.\python.exe', '..\python.exe')) {
        if (Test-TrustedPythonExe $odd) { throw "Path '$odd' must be refused." }
        if (Test-PathWritableOnlyByTrustedPrincipals -Path $odd) { throw "Path '$odd' must not be trusted." }
    }

    # 6f. The Program Files (x86) candidate is found (it was once built from a wrong variable name).
    $x86 = ${env:ProgramFiles(x86)}
    if ($x86) {
        Reset-World; Add-Tree (Join-Path $x86 'Python312\python.exe')
        Expect-Found 'x86 install' (Join-Path $x86 'Python312\python.exe')
    }
    # 7. Unreadable ACL, missing parent, network and device paths all fail closed.
    Reset-World; Add-Tree $program
    $script:fs[(Get-Key $programDir)].aclFails = $true
    Expect-Found 'ACL read failure' $null
    foreach ($odd in @('\\server\share\Python312\python.exe', '\\?\C:\Python312\python.exe', 'Python312\python.exe', '')) {
        if ($odd -and (Test-PathWritableOnlyByTrustedPrincipals -Path $odd)) { throw "Path '$odd' must not be trusted." }
    }
    Reset-World; Add-Tree $program
    if (Test-PathWritableOnlyByTrustedPrincipals -Path (Join-Path $programDir 'missing.exe')) { throw 'A missing file must not be trusted.' }

    # 8. The signature: valid, from the Python Software Foundation, nothing looser.
    foreach ($status in @('NotSigned', 'HashMismatch', 'NotTrusted', 'UnknownError', 'NotSupportedFileFormat', 'Incompatible')) {
        Reset-World; Add-Tree $program -Status $status
        Expect-Found "signature status $status" $null
    }
    $subjects = @(
        'CN=Python Software Foundation Example, O=Python Software Foundation, C=US',
        'CN=Example Software, O=Python Software Foundation, C=US',
        'CN=Example Software, OU=Python Software Foundation',
        'CN="Example, CN=Python Software Foundation", C=US',
        'OU="x, CN=Python Software Foundation, y", CN=Example Software',
        'O=Example\, CN=Python Software Foundation, CN=Example Software',
        'CN=Python Software Foundation, CN=Example Software',
        'CN=python software foundation, O=Python Software Foundation',
        'CN=Python Software Foundatio\6E, O=Python Software Foundation',
        'CN=Python\ Software Foundation, C=US',
        'CN="Python Software\ Foundation", C=US',
        'CN=Python Software Foundation Ltd',
        'CN=Python Software Foundatio',
        ''
    )
    foreach ($subject in $subjects) {
        Reset-World; Add-Tree $program -Subject $subject
        Expect-Found "signer '$subject'" $null
    }
    Reset-World; Add-Tree $program -Subject $null
    Expect-Found 'valid status but no signer certificate' $null
    Reset-World; Add-Tree $program
    $script:sigs[(Get-Key $program)] = @{ fails = $true }
    Expect-Found 'signature read failure' $null
    Reset-World; Add-Tree $program -Subject 'CN=Python Software Foundation, C=US'
    Expect-Found 'a different but valid Python Software Foundation subject' $program

    # 9. A per-user install in a folder its owner (a standard user) controls is refused.
    $perUser = Join-Path $env:LOCALAPPDATA 'Programs\Python\Python312\python.exe'
    Reset-World; Add-Tree $perUser -FileRules @((New-AclRule $SYSTEM 'FullControl'), (New-AclRule $ADMINS 'FullControl'), (New-AclRule $STANDARD_USER 'FullControl'))
    Expect-Found 'per-user install writable by that user' $null
    Add-Tree $program
    Expect-Found 'per-user install refused, machine-wide install used' $program

    # 10. PATH entries: same trust rules, and an untrusted file is never executed to read its version.
    $pathDir = @(([Environment]::GetEnvironmentVariable('Path', 'Machine') -split ';') | Where-Object { $_ -and $_ -notmatch 'WindowsApps' -and [IO.Path]::IsPathRooted($_) })[0]
    if (-not $pathDir) { throw 'The test needs at least one rooted directory in the machine PATH.' }
    $pathExe = Join-Path $pathDir 'python.exe'
    Reset-World; Add-Tree $pathExe -Version 'Python 3.12.8'
    Expect-Found 'trusted 3.12 on PATH' $pathExe
    if (@($script:probed | Where-Object { $_ -eq $pathExe }).Count -ne 1) { throw 'A trusted PATH interpreter should be probed once for its version.' }
    Reset-World; Add-Tree $pathExe -Version 'Python 3.13.1'
    Expect-Found 'trusted 3.13 on PATH' $null
    Reset-World; Add-Tree $pathExe -Version 'Python 3.12.8'
    Add-Rule (Split-Path $pathExe -Parent) (New-AclRule $USERS 'Modify')
    Expect-Found 'writable PATH folder' $null
    if ($script:probed.Count) { throw 'An untrusted PATH interpreter was executed.' }
    Reset-World; Add-Tree $pathExe -Version 'Python 3.12.8' -Subject 'CN=Example Software, C=US'
    Expect-Found 'wrong signer on PATH' $null
    if ($script:probed.Count) { throw 'A PATH interpreter with the wrong signer was executed.' }

    # 11. Store stubs and empty input are still refused.
    if (Test-TrustedPythonExe 'C:\Users\x\AppData\Local\Microsoft\WindowsApps\python.exe') { throw 'A WindowsApps stub must be refused.' }
    if (Test-TrustedPythonExe '') { throw 'An empty path must be refused.' }
}
finally { $env:Path = $savedPath }
Write-Output 'Python trust fixture tests passed.'
