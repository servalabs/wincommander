$ErrorActionPreference = 'Stop'
# winget is mocked and never launched. The OneDrive guard runs real icacls, but
# only on a throwaway folder.
$root = Join-Path $PSScriptRoot '..\..\src-tauri\commander-free\scripts\modules'
function Import-ScriptFunction([string]$RelativePath, [string]$Name) {
    $tokens = $null; $errors = $null
    # Read as UTF-8: these files have no BOM, which Windows PowerShell's ParseFile misreads.
    $source = [IO.File]::ReadAllText((Resolve-Path (Join-Path $root $RelativePath)).Path)
    $ast = [System.Management.Automation.Language.Parser]::ParseInput($source, [ref]$tokens, [ref]$errors)
    if ($errors.Count) { throw "$RelativePath did not parse." }
    $definition = $ast.Find({ param($node) $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq $Name }.GetNewClosure(), $true)
    if ($null -eq $definition) { throw "Missing function: $Name" }
    . ([scriptblock]::Create($definition.Extent.Text.Replace("function $Name", "function global:$Name")))
}
function Assert-True([bool]$Condition, [string]$Message) { if (-not $Condition) { throw "FAILED: $Message" } }

# -- System Cleaner: a rejected download is never retried without the hash check --
Import-ScriptFunction 'dependencies\dependencies.ps1' 'Install-SystemCleaner'
function global:Assert-IsAdmin {}
function global:Test-SystemCleanerInstalled { @{ installed = $false } }
function global:Invoke-WingetSourceUpdate { param($WingetCmd) }
function global:Resolve-WingetPath { 'Invoke-FakeWinget' }
function global:Invoke-FakeWinget { $global:wingetCalls += , @($args); $global:LASTEXITCODE = $global:wingetExit }
foreach ($code in @(-1978335231, -1978335215, 1)) {
    $global:wingetCalls = @()
    $global:wingetExit = $code
    $message = $null
    try { Install-SystemCleaner | Out-Null } catch { $message = $_.Exception.Message }
    Assert-True ($null -ne $message) "exit $code must fail"
    Assert-True ($global:wingetCalls.Count -eq 1) "exit $code must not be retried, got $($global:wingetCalls.Count) calls"
    Assert-True (-not ($global:wingetCalls[0] -contains '--ignore-security-hash')) 'hash checks must never be bypassed'
}
$global:wingetExit = -1978335215
try { Install-SystemCleaner | Out-Null } catch { Assert-True ($_.Exception.Message -like '*security hash*') "hash mismatch message, got: $($_.Exception.Message)" }

# -- OneDrive: the temporary deny entry is really removed --
Import-ScriptFunction 'apps\uninstaller.ps1' 'Set-OneDriveDeleteGuard'
$folder = Join-Path ([IO.Path]::GetTempPath()) ("wc-onedrive-guard-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $folder | Out-Null
function Get-DenyCount {
    # .NET rather than Get-Acl: a parent PowerShell 7 can leave that module unloadable here.
    $info = New-Object IO.DirectoryInfo $folder
    $acl = if ($info.PSObject.Methods['GetAccessControl']) {
        $info.GetAccessControl([Security.AccessControl.AccessControlSections]::Access)
    } else { Get-Acl -LiteralPath $folder }
    @($acl.GetAccessRules($true, $false, [Security.Principal.SecurityIdentifier]) |
        Where-Object { $_.AccessControlType -eq 'Deny' -and $_.IdentityReference.Value -eq 'S-1-5-32-544' }).Count
}
try {
    Set-OneDriveDeleteGuard -Path $folder
    Assert-True ((Get-DenyCount) -eq 1) 'the guard adds one deny entry'
    Set-OneDriveDeleteGuard -Path $folder -Remove
    Assert-True ((Get-DenyCount) -eq 0) 'removing the guard leaves no deny entry'
    Set-OneDriveDeleteGuard -Path $null
    Set-OneDriveDeleteGuard -Path (Join-Path $folder 'missing') -Remove
}
finally {
    icacls $folder /remove:d '*S-1-5-32-544' | Out-Null
    Remove-Item -LiteralPath $folder -Recurse -Force
}
Write-Output 'Passed: System Cleaner never bypasses hash checks; the OneDrive delete guard is removed.'
