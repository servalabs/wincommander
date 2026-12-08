$ErrorActionPreference = 'Stop'

# Static contract for Remove-CopilotAIComponents. Only the two function
# definitions under test are loaded; every Windows mutation is mocked.
$repoRoot = Split-Path -Parent $PSScriptRoot
function Import-ScriptFunction {
    param([string]$RelativePath, [string[]]$Names)
    $tokens = $null
    $parseErrors = $null
    $ast = [System.Management.Automation.Language.Parser]::ParseFile((Join-Path $repoRoot $RelativePath), [ref]$tokens, [ref]$parseErrors)
    if ($parseErrors.Count -gt 0) { throw ($parseErrors | Out-String) }
    foreach ($name in $Names) {
        $definition = $ast.Find({ param($node) $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq $name }, $true)
        if (-not $definition) { throw "Function $name was not found in $RelativePath." }
        . ([scriptblock]::Create($definition.Extent.Text.Replace("function $name", "function global:$name")))
    }
}
Import-ScriptFunction 'src-tauri\commander-free\scripts\core\settings-bridge.ps1' @('Test-CopilotPolicyDisabled')
Import-ScriptFunction 'src-tauri\commander-free\scripts\modules\tweaks\security.ps1' @('Remove-CopilotAIComponents')

$script:policy = @{}
$script:ran = [System.Collections.Generic.List[string]]::new()
$script:policyBehavior = 'write'
$script:failingStep = $null

function global:Assert-IsAdmin {}
function global:Test-Path { [CmdletBinding()] param([Parameter(Position = 0)][string]$Path, [string]$LiteralPath) $true }
function global:New-Item { [CmdletBinding()] param([Parameter(Position = 0)][string]$Path, [switch]$Force) }
function global:Set-ItemProperty { [CmdletBinding()] param([string]$Path, [string]$Name, $Value, [string]$Type, [switch]$Force) $script:ran.Add("set:$Name") }
function global:Get-ItemProperty {
    [CmdletBinding()]
    param([string]$Path, [string]$Name)
    if ($Name -eq 'TurnOffWindowsCopilot' -and $script:policy.ContainsKey($Path)) {
        [pscustomobject]@{ TurnOffWindowsCopilot = $script:policy[$Path] }
    }
}
function global:Get-AppxPackage { [CmdletBinding()] param([string]$Name, [switch]$AllUsers) }
function global:Get-AppxProvisionedPackage { [CmdletBinding()] param([switch]$Online) }

function global:Set-AIControlPolicies {
    param([string]$Mode)
    $script:ran.Add('policies')
    switch ($script:policyBehavior) {
        'write' { $script:policy['HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsCopilot'] = 1 }
        'throw-before-write' { throw 'Requested registry access is not allowed.' }
        'throw-after-write' {
            $script:policy['HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsCopilot'] = 1
            throw 'Unable to load the default user profile hive.'
        }
        'ignored' { }
    }
}
foreach ($step in 'RegionPolicy', 'SettingsVisibility', 'NotepadRewrite', 'AppFeatures') {
    . ([scriptblock]::Create("function global:Set-AIControl$step { param([string]`$Mode) `$script:ran.Add('$step'); if (`$script:failingStep -eq '$step') { throw 'Unable to load app settings file: settings.dat' } }"))
}

function Reset-CopilotMocks {
    param([string]$PolicyBehavior = 'write', [string]$FailingStep = $null)
    $script:policy.Clear()
    $script:ran.Clear()
    $script:policyBehavior = $PolicyBehavior
    $script:failingStep = $FailingStep
}

# A locked per-app settings file must not turn a confirmed Copilot policy into
# "Windows did not apply this change" (status 'partial' with no reason).
Reset-CopilotMocks -FailingStep 'AppFeatures'
$result = Remove-CopilotAIComponents
if ($result.error -or $result.status -ne 'removed') { throw "An optional cleanup failure failed the confirmed Copilot change: $($result.status)" }
if (@($result.warnings) -notcontains 'App AI features: Unable to load app settings file: settings.dat') { throw 'The optional cleanup failure was not reported with its step.' }
if ($result.note -notmatch 'App AI features') { throw 'The optional cleanup failure is missing from the receipt note.' }
if (-not (Test-CopilotPolicyDisabled)) { throw 'The probe disagrees with the action after a confirmed policy write.' }
Write-Output 'PASS: optional cleanup failure keeps a confirmed Copilot policy as removed and names the step'

Reset-CopilotMocks
$result = Remove-CopilotAIComponents
if ($result.error -or $result.status -ne 'removed' -or $null -ne $result.note -or @($result.warnings).Count -ne 0) { throw 'A clean removal was not reported as removed without warnings.' }
foreach ($step in 'policies', 'RegionPolicy', 'SettingsVisibility', 'NotepadRewrite', 'AppFeatures') {
    if (-not $script:ran.Contains($step)) { throw "Step $step did not run." }
}
Write-Output 'PASS: clean removal runs every step and reports removed'

Reset-CopilotMocks -PolicyBehavior 'throw-before-write'
$result = Remove-CopilotAIComponents
if (-not $result.error -or $result.status -ne 'failed' -or $result.message -notmatch 'Requested registry access is not allowed') {
    throw "A policy failure did not report its specific reason: $($result.message)"
}
if ($script:ran.Contains('AppFeatures')) { throw 'Optional cleanup ran after the Copilot policy could not be applied.' }
Write-Output 'PASS: policy write failure reports the Windows reason and stops'

Reset-CopilotMocks -PolicyBehavior 'throw-after-write'
$result = Remove-CopilotAIComponents
if ($result.error -or $result.status -ne 'removed' -or @($result.warnings) -notcontains 'AI policies: Unable to load the default user profile hive.') {
    throw 'A later policy-step failure hid the confirmed Copilot policy or its own reason.'
}
Write-Output 'PASS: a policy-step failure after TurnOffWindowsCopilot was written is a warning, not a failed fix'

Reset-CopilotMocks -PolicyBehavior 'ignored'
$result = Remove-CopilotAIComponents
if (-not $result.error -or $result.message -notmatch 'TurnOffWindowsCopilot was not set') { throw 'An unpersisted Copilot policy was not reported as a failure.' }
Write-Output 'PASS: a policy that does not read back is a failure with a specific reason'

$script:policy['HKCU:\Software\Policies\Microsoft\Windows\WindowsCopilot'] = 1
if (-not (Test-CopilotPolicyDisabled)) { throw 'The per-user Copilot policy is not recognised by the probe.' }
Write-Output 'PASS: probe accepts the machine or per-user Copilot policy'
