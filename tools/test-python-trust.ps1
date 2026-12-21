# Checks which Python interpreters Find-Python312Exe will trust by file and folder permissions
# (owners, ACL entries, junctions, library files), against a mocked file system.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'test-python-trust-helpers.ps1')
$savedPath = $env:Path
try {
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
}
finally { $env:Path = $savedPath }
Write-Output 'Python trust fixture tests passed.'
