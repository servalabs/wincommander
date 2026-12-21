# Checks which Python interpreters Find-Python312Exe will trust by signature and location
# (signer subject, per-user installs, PATH entries, Store stubs), against a mocked file system.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'test-python-trust-helpers.ps1')
$savedPath = $env:Path
try {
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
Write-Output 'Python trust signature fixture tests passed.'
