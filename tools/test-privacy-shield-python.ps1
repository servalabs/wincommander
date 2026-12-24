# Checks which Python Privacy Shield starts (Resolve-PythonPath), elevated and not, against the
# mocked file system and registry: no real ACL is read, no Python is run, nothing is installed.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'test-python-trust-helpers.ps1')
foreach ($text in @(Get-FunctionText 'modules/privacy/privacy_shield.ps1' @('Resolve-PythonPath'))) { . ([scriptblock]::Create($text)) }

$script:elevated = $false
$script:registry = @{}
function Test-IsAdmin { return $script:elevated }
function Get-ItemProperty {
    [CmdletBinding()] param([string]$Path, [string]$Name)
    if ($script:registry.ContainsKey($Path)) { return [pscustomobject]@{ '(default)' = $script:registry[$Path] } }
}

# A file a standard user can change, which the installer's trust check refuses.
$writable = @((New-AclRule $SYSTEM 'FullControl'), (New-AclRule $STANDARD_USER 'Modify, Synchronize'))
function Add-UserPython([string]$File, [string]$Version = 'Python 3.12.10') { Add-Tree $File -FileRules $writable -Version $Version }
function New-World([bool]$Elevated) { Reset-World; $script:registry = @{}; $script:elevated = $Elevated }
function Expect-Python([string]$Label, $Expected) {
    $script:probed = @()
    $got = Resolve-PythonPath
    if ("$got" -ne "$Expected") { throw "Expected '$Expected' ($Label, elevated=$($script:elevated)), got '$got'." }
}
function Expect-NotExecuted([string]$Label, [string]$Exe) {
    if (@($script:probed | Where-Object { $_ -eq $Exe }).Count) { throw "An untrusted interpreter was executed ($Label)." }
}

$perUser = "$env:LOCALAPPDATA\Programs\Python\Python312\python.exe"
$hkcuKey = 'HKCU:\SOFTWARE\Python\PythonCore\3.12\InstallPath'
$registryExe = 'D:\UserPython\python.exe'
$pathDir = @([Environment]::GetEnvironmentVariable('Path', 'Machine') -split ';' |
        Where-Object { $_ -match '^[A-Za-z]:\\' -and $_ -notmatch 'WindowsApps' })[0]
$pathExe = Join-Path $pathDir 'python.exe'

$savedPath = $env:Path
try {
    foreach ($elevated in @($false, $true)) {
        # The installer's interpreter wins over a per-user one, which is not even executed.
        New-World $elevated
        Add-Tree $program
        Add-UserPython $perUser
        Expect-Python 'machine-wide and per-user' $program
        Expect-NotExecuted 'machine-wide and per-user' $perUser
        if ((Find-Python312Exe) -ne (Resolve-PythonPath)) { throw 'The detector and the installer chose different interpreters.' }

        New-World $elevated
        Expect-Python 'nothing installed' $null
    }

    # Only an interpreter the installer refuses: used by a non-elevated run, never by an elevated one.
    $cases = @(
        @{ label = 'per-user folder'; exe = $perUser; key = $null },
        @{ label = 'per-user registry entry'; exe = $registryExe; key = $hkcuKey },
        @{ label = 'PATH entry'; exe = $pathExe; key = $null }
    )
    # A missing 32-bit Program Files variable means there is no such folder to test.
    if (${env:ProgramFiles(x86)}) {
        $x86 = Join-Path ${env:ProgramFiles(x86)} 'Python312\python.exe'
        $cases += @{ label = 'Program Files (x86)'; exe = $x86; key = $null }
        New-World $true
        Add-Tree $x86
        Expect-Python 'trusted x86 install' $x86
    }
    foreach ($case in $cases) {
        foreach ($elevated in @($false, $true)) {
            New-World $elevated
            Add-UserPython $case.exe
            if ($case.key) {
                $script:fs[(Get-Key $case.key)] = @{ kind = 'Dir' }
                $script:registry[$case.key] = Split-Path $case.exe -Parent
            }
            if ($elevated) {
                Expect-Python $case.label $null
                Expect-NotExecuted $case.label $case.exe
            }
            else { Expect-Python $case.label $case.exe }
        }
    }

    # Still 3.12 only.
    New-World $false
    Add-UserPython $perUser 'Python 3.13.1'
    Expect-Python 'per-user 3.13' $null
}
finally { $env:Path = $savedPath }

# The import probe and the launch both ignore PYTHON* variables and the working directory.
$source = [IO.File]::ReadAllText((Join-Path $root 'modules/privacy/privacy_shield.ps1'))
if ($source -notmatch "& \`$pythonExe -E -P -c 'import mediapipe") { throw 'The import probe must run with -E -P.' }
if ($source -notmatch '\$pythonArgs = @\(\s+"-E", "-P",\s+"-",') { throw 'The detector launch must run with -E -P.' }
Write-Output 'Privacy Shield Python selection tests passed.'
