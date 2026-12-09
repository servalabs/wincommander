# Invoke-7Erase must really remove registry values and keys, whichever way the
# path is spelled, and must say so when it cannot. Touches only one throwaway
# HKCU:\Software\WC_EraseTest_<guid> key, removed in the finally block.
param([string]$UtilsPath = (Join-Path $PSScriptRoot '../../src-tauri/commander-free/scripts/core/utils.ps1'))
$ErrorActionPreference = 'Stop'
. $UtilsPath

# Wrappers so a test can make the real delete cmdlets do nothing, and count overwrites.
$script:blockDelete = $false
$script:overwrites = 0
function Remove-Item {
    [CmdletBinding()] param([string]$LiteralPath, [switch]$Recurse, [switch]$Force)
    if ($script:blockDelete) { return }
    Microsoft.PowerShell.Management\Remove-Item @PSBoundParameters
}
function Remove-ItemProperty {
    [CmdletBinding()] param([string]$LiteralPath, [string]$Name, [switch]$Force)
    if ($script:blockDelete) { return }
    Microsoft.PowerShell.Management\Remove-ItemProperty @PSBoundParameters
}
function Set-ItemProperty {
    [CmdletBinding()] param([string]$LiteralPath, [string]$Name, $Value, [string]$Type)
    $script:overwrites++
    Microsoft.PowerShell.Management\Set-ItemProperty @PSBoundParameters
}

$root = 'HKCU:\Software\WC_EraseTest_' + [Guid]::NewGuid().ToString('N')
if ($root -cnotmatch '^HKCU:\\Software\\WC_EraseTest_[0-9a-f]{32}$') { throw 'Unsafe test key.' }
$native = $root -replace '^HKCU:', 'Registry::HKEY_CURRENT_USER'
$originals = @{
    TestString = 'plain text value'
    TestDword  = [int]123456789
    TestBinary = [byte[]](1..32)
    TestMulti  = [string[]]@('first line', 'second line')
    TestExpand = '%TEMP%\wc-erase-test'
}
$script:failures = 0
function Assert-That([bool]$Condition, [string]$Message) {
    if ($Condition) { Write-Output "PASS: $Message" } else { Write-Output "FAIL: $Message"; $script:failures++ }
}
function Assert-Throws([scriptblock]$Action, [string]$Pattern, [string]$Message) {
    $text = $null
    try { & $Action } catch { $text = $_.Exception.Message }
    Assert-That ($null -ne $text -and $text -match $Pattern) $Message
}
function New-Fixture {
    $null = New-Item -Path $root -Force
    $null = New-Item -Path "$root\Child\Grandchild" -Force
    $key = Get-Item -LiteralPath $root
    $writable = $key.OpenSubKey('', $true)
    try {
        $writable.SetValue('TestString', $originals.TestString, 'String')
        $writable.SetValue('TestDword', $originals.TestDword, 'DWord')
        $writable.SetValue('TestBinary', $originals.TestBinary, 'Binary')
        $writable.SetValue('TestMulti', $originals.TestMulti, 'MultiString')
        $writable.SetValue('TestExpand', $originals.TestExpand, 'ExpandString')
    }
    finally { $writable.Close(); $key.Close() }
    Microsoft.PowerShell.Management\Set-ItemProperty -LiteralPath "$root\Child" -Name 'ChildValue' -Value 'child data'
    Microsoft.PowerShell.Management\Set-ItemProperty -LiteralPath "$root\Child\Grandchild" -Name 'DeepValue' -Value 7 -Type DWord
}
function Remove-Fixture {
    if (Test-Path -LiteralPath $root) { Microsoft.PowerShell.Management\Remove-Item -LiteralPath $root -Recurse -Force }
}
function Test-ValuePresent([string]$Path, [string]$Name) {
    $key = Get-Item -LiteralPath $Path -ErrorAction SilentlyContinue
    if (-not $key) { return $false }
    try { return (@($key.GetValueNames()) -contains $Name) } finally { $key.Close() }
}

try {
    foreach ($label in 'HKCU: drive', 'Registry:: provider', 'PSPath (Core\Registry::)') {
        Remove-Fixture; New-Fixture
        $spelling = switch -Wildcard ($label) { 'HKCU*' { $root } 'Registry*' { $native } default { (Get-Item -LiteralPath $root).PSPath } }

        foreach ($name in $originals.Keys) {
            Invoke-7Erase -Path $spelling -Type RegistryProperty -Name $name
            Assert-That (-not (Test-ValuePresent $root $name)) "RegistryProperty removes $name via $label"
        }
        Assert-That (Test-Path -LiteralPath "$root\Child") "RegistryProperty leaves the key and its subkeys via $label"

        Remove-Fixture; New-Fixture
        Invoke-7Erase -Path $spelling -Type Registry
        Assert-That (-not (Test-Path -LiteralPath $root)) "Registry removes the key, values and nested subkeys via $label"
    }

    # The cmdlet-reported ProviderPath has no provider prefix; callers that echo it back must still work.
    Remove-Fixture; New-Fixture
    $providerPath = (Resolve-Path -LiteralPath $root).ProviderPath
    Invoke-7Erase -Path $providerPath -Type Registry
    Assert-That (-not (Test-Path -LiteralPath $root)) 'Registry removes the key given its bare ProviderPath (HKEY_CURRENT_USER\...)'

    # An absent target is already erased: no error and nothing to do.
    Remove-Fixture
    Invoke-7Erase -Path $root -Type Registry
    Assert-That $true 'Registry on an absent key does nothing and does not throw'
    New-Fixture
    Invoke-7Erase -Path $root -Type RegistryProperty -Name 'NoSuchValue'
    Assert-That (Test-ValuePresent $root 'TestString') 'RegistryProperty on an absent value leaves the other values alone'

    # Passes are honoured, one overwrite per pass.
    $script:overwrites = 0
    Invoke-7Erase -Path $root -Type RegistryProperty -Name 'TestDword' -Passes 3
    Assert-That ($script:overwrites -eq 3) 'RegistryProperty overwrites once per requested pass'

    # When the delete does nothing the value must already be overwritten, with its kind kept,
    # and the call must report the failure instead of claiming success.
    Remove-Fixture; New-Fixture
    $script:blockDelete = $true
    foreach ($name in 'TestString', 'TestDword', 'TestBinary', 'TestMulti', 'TestExpand') {
        Assert-Throws { Invoke-7Erase -Path $root -Type RegistryProperty -Name $name } 'Shred failed.*value still present' "RegistryProperty throws when $name survives"
    }
    $script:blockDelete = $false
    $key = Get-Item -LiteralPath $root
    try {
        Assert-That ($key.GetValue('TestString') -ne $originals.TestString -and $key.GetValueKind('TestString') -eq 'String') 'String overwritten with random data, kind kept'
        Assert-That ($key.GetValue('TestDword') -ne $originals.TestDword -and $key.GetValueKind('TestDword') -eq 'DWord') 'DWord overwritten with random data, kind kept'
        Assert-That (-not [System.Linq.Enumerable]::SequenceEqual([byte[]]$key.GetValue('TestBinary'), [byte[]]$originals.TestBinary) -and $key.GetValueKind('TestBinary') -eq 'Binary') 'Binary overwritten with random data, kind kept'
        Assert-That (($key.GetValue('TestMulti') -join '|') -ne ($originals.TestMulti -join '|') -and $key.GetValueKind('TestMulti') -eq 'MultiString') 'MultiString overwritten with random data, kind kept'
        Assert-That ($key.GetValueKind('TestExpand') -eq 'ExpandString') 'ExpandString keeps its kind after the overwrite'
    }
    finally { $key.Close() }

    $script:blockDelete = $true
    Assert-Throws { Invoke-7Erase -Path $root -Type Registry } 'Shred failed.*registry key still present' 'Registry throws when the key survives'
    # Callers of Remove-ItemSecure that pass -ErrorAction SilentlyContinue asked for a best-effort erase.
    $silent = $true
    try { Remove-ItemSecure -Path $root -Name 'TestString' -ErrorAction SilentlyContinue; Remove-ItemSecure -Path $root -ErrorAction SilentlyContinue } catch { $silent = $false }
    Assert-That $silent 'Remove-ItemSecure -ErrorAction SilentlyContinue does not abort when an erase does not take'
    Assert-Throws { Remove-ItemSecure -Path $root -Name 'TestString' } 'Shred failed' 'Remove-ItemSecure without -ErrorAction SilentlyContinue reports a failed erase'
    $script:blockDelete = $false
    Assert-That (Test-Path -LiteralPath $root) 'the surviving key is still there after the reported failure'
    Remove-ItemSecure -Path $root -Name 'TestString'
    Assert-That (-not (Test-ValuePresent $root 'TestString')) 'Remove-ItemSecure removes a registry value'
    Remove-ItemSecure -Path $root
    Assert-That (-not (Test-Path -LiteralPath $root)) 'Remove-ItemSecure removes a registry key'
    Remove-Fixture; New-Fixture
    $script:blockDelete = $true
    try { Invoke-7Erase -Path $root -Type Registry } catch {}
    $script:blockDelete = $false

    Invoke-7Erase -Path $root -Type Registry
    Assert-That (-not (Test-Path -LiteralPath $root)) 'a retry after the failure removes the key'

    # A hive root is never a valid erase target.
    foreach ($hive in 'HKCU:\', 'Registry::HKEY_CURRENT_USER', 'Registry::HKEY_LOCAL_MACHINE\') {
        Assert-Throws { Invoke-7Erase -Path $hive -Type Registry } 'hive root' "Registry refuses the hive root $hive"
    }
}
finally {
    $script:blockDelete = $false
    Remove-Fixture
}

if ($script:failures -gt 0) { Write-Output "FAILED: $($script:failures) check(s)"; exit 1 }
Write-Output 'PASS: registry erase removes what it reports removing'
