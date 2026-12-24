$ErrorActionPreference = 'Stop'
# Static/mocked: never runs Edge's setup.exe and never touches HKLM, Program
# Files or SystemApps. Real file/registry work is confined to %TEMP% and HKCU.
$root = Join-Path $PSScriptRoot '..\..\src-tauri\commander-free\scripts'
function Import-ScriptFunction([string]$RelativePath, [string[]]$Names) {
    $tokens = $null; $errors = $null
    $ast = [System.Management.Automation.Language.Parser]::ParseFile((Resolve-Path (Join-Path $root $RelativePath)).Path, [ref]$tokens, [ref]$errors)
    if ($errors.Count) { throw "$RelativePath did not parse." }
    foreach ($name in $Names) {
        $definition = $ast.Find({ param($node) $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq $name }.GetNewClosure(), $true)
        if ($null -eq $definition) { throw "Missing function: $name" }
        . ([scriptblock]::Create($definition.Extent.Text.Replace("function $name", "function global:$name")))
    }
}
function Assert-True([bool]$Condition, [string]$Message) { if (-not $Condition) { throw "FAILED: $Message" } }

Import-ScriptFunction 'modules\apps\uninstaller.ps1' @('Get-EdgeBrowserInstallation', 'Enable-EdgeUninstallOverride', 'Restore-EdgeUninstallOverride', 'Get-EdgeUninstallFailureReason')

$base = Join-Path ([IO.Path]::GetTempPath()) ("wc-edge-test-" + [guid]::NewGuid().ToString('N'))
$regBase = "HKCU:\Software\WcEdgeRemovalTest-$([guid]::NewGuid().ToString('N'))"
try {
    # ── Detection: Edge browser only, highest-version setup.exe ──
    $app = Join-Path $base 'Edge\Application'
    $webView = Join-Path $base 'EdgeWebView\Application'
    foreach ($dir in @("$app\120.0.1.2\Installer", "$app\131.0.2903.70\Installer", "$webView\131.0.2903.70\Installer")) { New-Item -ItemType Directory -Force -Path $dir | Out-Null }
    foreach ($file in @("$app\120.0.1.2\Installer\setup.exe", "$app\131.0.2903.70\Installer\setup.exe", "$webView\131.0.2903.70\Installer\setup.exe", "$webView\msedgewebview2.exe")) { New-Item -ItemType File -Force -Path $file | Out-Null }
    Assert-True ($null -eq (Get-EdgeBrowserInstallation -Roots @($app, $webView))) 'setup.exe alone (no msedge.exe) must not count as an installed browser, and WebView2 must never be detected as Edge'
    New-Item -ItemType File -Force -Path "$app\msedge.exe" | Out-Null
    $found = Get-EdgeBrowserInstallation -Roots @($app)
    Assert-True ($found.Setup -eq "$app\131.0.2903.70\Installer\setup.exe") "newest setup.exe must be chosen, got $($found.Setup)"

    # ── Override: creates only what is missing and restores exactly that ──
    $devKey = "$regBase\EdgeUpdateDev"
    $clientState = "$regBase\ClientState"
    $stubDir = Join-Path $base 'SystemApps\Microsoft.MicrosoftEdge_8wekyb3d8bbwe'
    New-Item -Path $clientState -Force | Out-Null
    New-ItemProperty -LiteralPath $clientState -Name 'experiment_control_labels' -Value 'label-a' -PropertyType String | Out-Null
    $state = Enable-EdgeUninstallOverride -DevKeyPath $devKey -ClientStateKeyPath $clientState -StubDirectory $stubDir
    Assert-True ((Get-ItemProperty -LiteralPath $devKey -Name AllowUninstall).AllowUninstall -eq '') 'AllowUninstall must be set as an empty string'
    Assert-True (Test-Path -LiteralPath (Join-Path $stubDir 'MicrosoftEdge.exe')) 'legacy Edge stub must exist while setup runs'
    Assert-True ($null -eq (Get-ItemProperty -LiteralPath $clientState -Name experiment_control_labels -ErrorAction SilentlyContinue)) 'experiment label must be removed while setup runs'
    Restore-EdgeUninstallOverride -State $state
    Assert-True (-not (Test-Path -LiteralPath $devKey)) 'created EdgeUpdateDev key must be removed'
    Assert-True (-not (Test-Path -LiteralPath $stubDir)) 'created stub folder must be removed'
    Assert-True ((Get-ItemProperty -LiteralPath $clientState -Name experiment_control_labels).experiment_control_labels -eq 'label-a') 'experiment label must be restored when Edge survived'

    # Pre-existing legacy Edge (Windows 10): its folder, its real executable and
    # an existing AllowUninstall value are never overwritten or deleted.
    New-Item -Path $devKey -Force | Out-Null
    New-ItemProperty -LiteralPath $devKey -Name 'AllowUninstall' -Value 'owner' -PropertyType String | Out-Null
    New-Item -ItemType Directory -Force -Path $stubDir | Out-Null
    Set-Content -LiteralPath (Join-Path $stubDir 'MicrosoftEdge.exe') -Value 'real legacy edge'
    $state = Enable-EdgeUninstallOverride -DevKeyPath $devKey -ClientStateKeyPath $clientState -StubDirectory $stubDir
    Restore-EdgeUninstallOverride -State $state
    Assert-True ((Get-Content -LiteralPath (Join-Path $stubDir 'MicrosoftEdge.exe') -Raw).Trim() -eq 'real legacy edge') 'an existing MicrosoftEdge.exe must not be truncated or deleted'
    Assert-True ((Get-ItemProperty -LiteralPath $devKey -Name AllowUninstall).AllowUninstall -eq 'owner') 'a pre-existing AllowUninstall value must be left as found'

    # ── Invoke-RemoveEdge outcome, with setup.exe and system state mocked ──
    Import-ScriptFunction 'modules\apps\uninstaller.ps1' @('Invoke-RemoveEdge', 'Test-EdgeInstalled')
    function global:Assert-IsAdmin {}
    function global:Start-Sleep {}
    $global:killedNames = @()
    function global:Get-Process { param([string[]]$Name) $global:killedNames += $Name }
    function global:Stop-Process {}
    $global:overrideEvents = @()
    function global:Enable-EdgeUninstallOverride { $global:overrideEvents += 'enable'; [pscustomobject]@{} }
    function global:Restore-EdgeUninstallOverride { param($State) $global:overrideEvents += 'restore' }
    $global:edgePresent = $true
    $global:setupPresent = $true
    function global:Get-EdgeBrowserInstallation {
        if (-not $global:edgePresent) { return $null }
        [pscustomobject]@{ Root = 'C:\PF86\Microsoft\Edge\Application'; Executable = 'msedge.exe'; Setup = $(if ($global:setupPresent) { 'C:\PF86\Microsoft\Edge\Application\131.0\Installer\setup.exe' } else { $null }) }
    }
    $global:setupCalls = @()
    $global:setupBehaviour = $null
    function global:Invoke-WcProcessWithTimeout {
        param([string]$FilePath, [string[]]$Arguments, [int]$TimeoutSeconds)
        $global:setupCalls += [pscustomobject]@{ FilePath = $FilePath; Arguments = $Arguments; TimeoutSeconds = $TimeoutSeconds }
        & $global:setupBehaviour
    }

    # Uninstaller succeeds and Edge disappears.
    $global:setupBehaviour = { $global:edgePresent = $false; [pscustomobject]@{ ExitCode = 0; TimedOut = $false; Output = '' } }
    $result = Invoke-RemoveEdge -SettleSeconds 0
    Assert-True ($result.status -eq 'removed' -and -not $result.error -and $result.installed -eq $false) 'verified removal must report removed'
    $args0 = $global:setupCalls[0].Arguments
    foreach ($flag in @('--uninstall', '--msedge', '--channel=stable', '--system-level', '--verbose-logging', '--force-uninstall')) {
        Assert-True ($args0 -contains $flag) "setup.exe must receive $flag"
    }
    Assert-True (-not ($args0 -match 'webview')) 'WebView2 must never be targeted'
    Assert-True ($global:setupCalls[0].FilePath -like '*\Microsoft\Edge\Application\*\Installer\setup.exe') 'only the Edge browser setup.exe may run'
    Assert-True (($global:killedNames -join ',') -eq 'msedge') "only msedge processes may be stopped, got: $($global:killedNames -join ',')"
    Assert-True (($global:overrideEvents -join ',') -eq 'enable,restore') 'override must be restored after setup'

    # The regression: setup exits (blocked by Windows) and Edge is still there.
    $global:edgePresent = $true; $global:overrideEvents = @()
    $global:setupBehaviour = { [pscustomobject]@{ ExitCode = 93; TimedOut = $false; Output = '' } }
    $result = Invoke-RemoveEdge -SettleSeconds 0
    Assert-True ($result.error -eq $true -and $result.installed -eq $true) 'Edge still present must be an error, not "removed"'
    Assert-True ($result.message -like 'Microsoft Edge is still installed:*code 93*') "failure must carry the exit code, got: $($result.message)"
    Assert-True (($global:overrideEvents -join ',') -eq 'enable,restore') 'override must be restored after a failed uninstall'

    $global:setupBehaviour = { [pscustomobject]@{ ExitCode = 16; TimedOut = $false; Output = '' } }
    Assert-True ((Invoke-RemoveEdge -SettleSeconds 0).message -like '*Edge was still running*') 'known setup status must be explained'

    $global:setupBehaviour = { [pscustomobject]@{ ExitCode = $null; TimedOut = $true; Output = '' } }
    Assert-True ((Invoke-RemoveEdge -SettleSeconds 0).message -like '*did not finish within 10 minutes*') 'timeout must be explained'

    $global:overrideEvents = @()
    $global:setupBehaviour = { throw 'setup could not start' }
    $result = Invoke-RemoveEdge -SettleSeconds 0
    Assert-True ($result.error -eq $true -and $result.message -like '*setup could not start*') 'a launch failure must be reported'
    Assert-True (($global:overrideEvents -join ',') -eq 'enable,restore') 'override must be restored when setup cannot start'

    $global:setupCalls = @(); $global:setupPresent = $false
    $result = Invoke-RemoveEdge -SettleSeconds 0
    Assert-True ($result.error -eq $true -and $result.message -like '*setup.exe) was not found*' -and $global:setupCalls.Count -eq 0) 'missing setup.exe must fail without running anything'

    $global:edgePresent = $false
    $result = Invoke-RemoveEdge -SettleSeconds 0
    Assert-True ($result.status -eq 'not-installed' -and -not $result.error) 'absent Edge is the requested end state'
    Assert-True ((Test-EdgeInstalled).installed -eq $false) 'Test-EdgeInstalled must follow msedge.exe presence'

    Write-Output 'Passed: Edge removal verifies the outcome, reports the reason, restores overrides and never targets WebView2.'
}
finally {
    foreach ($name in @('Assert-IsAdmin', 'Start-Sleep', 'Get-Process', 'Stop-Process', 'Enable-EdgeUninstallOverride', 'Restore-EdgeUninstallOverride', 'Get-EdgeBrowserInstallation', 'Invoke-WcProcessWithTimeout', 'Invoke-RemoveEdge', 'Test-EdgeInstalled', 'Get-EdgeUninstallFailureReason')) {
        Remove-Item -LiteralPath "Function:\$name" -ErrorAction SilentlyContinue
    }
    Remove-Item -LiteralPath $regBase -Recurse -Force -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $base -Recurse -Force -ErrorAction SilentlyContinue
}
