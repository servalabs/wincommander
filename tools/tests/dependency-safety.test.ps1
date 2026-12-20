$ErrorActionPreference = 'Stop'
# winget is mocked and never launched.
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

Write-Output 'Passed: System Cleaner never bypasses hash checks.'
