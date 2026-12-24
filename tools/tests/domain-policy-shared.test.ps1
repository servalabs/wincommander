$ErrorActionPreference = 'Stop'
# The app-access switch exists twice: Free's telemetry.ps1 and the shared module
# that runs without Free's core. Every registry and WMI call below is faked.
$repo = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$utils = Join-Path $repo 'src-tauri/commander-free/scripts/core/utils.ps1'
$telemetry = Join-Path $repo 'src-tauri/commander-free/scripts/modules/privacy/telemetry.ps1'
$sharedGuard = Join-Path $repo 'src-tauri/wincmd-shared/scripts/domain-policy-guard.ps1'
$sharedAccess = Join-Path $repo 'src-tauri/wincmd-shared/scripts/capability-access.ps1'

function Get-SourceFunction {
    param([string]$File, [string]$Name)
    $tokens = $null; $errors = $null
    $ast = [System.Management.Automation.Language.Parser]::ParseFile($File, [ref]$tokens, [ref]$errors)
    if ($errors.Count) { throw "$File does not parse: $($errors[0].Message)" }
    $found = $ast.Find({ param($n) $n -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $n.Name -eq $Name }.GetNewClosure(), $true)
    if (-not $found) { throw "$Name is missing from $File" }
    return $found.Extent.Text -replace "`r`n", "`n"
}

foreach ($name in @('Get-WCLocalJoinState', 'Get-WCDomainPolicyState', 'Get-WCDomainPolicyScope', 'Assert-WCNotDomainPolicy')) {
    if ((Get-SourceFunction $sharedGuard $name) -cne (Get-SourceFunction $utils $name)) {
        throw "$name differs between utils.ps1 and domain-policy-guard.ps1"
    }
}
Write-Output 'PASS: the shared guard matches utils.ps1'

$policyKey = 'SOFTWARE\Policies\Microsoft\Windows\AppPrivacy'
$micPolicy = 'LetAppsAccessMicrophone'

function Reset-Fixture {
    param([bool]$Joined = $true, $Held = $null)
    $script:joined = $Joined
    $script:store = @{}
    if ($null -ne $Held) { $script:store["HKLM:\$policyKey|$micPolicy"] = $Held }
    $script:owned = $null -ne $Held
    $script:WCDomainPolicyState = $null
}

function Install-Fakes {
    ${function:Test-IsAdmin} = { $true }
    ${function:Assert-IsAdmin} = {}
    ${function:Test-Path} = { $false }
    ${function:New-Item} = {}
    ${function:Get-ChildItem} = {}
    ${function:Add-Type} = {}
    ${function:Set-ItemProperty} = {
        param($Path, $Name, $Value, $Type, [switch]$Force)
        $script:store["$Path|$Name"] = $Value
    }
    ${function:Remove-ItemProperty} = {
        [CmdletBinding()] param($Path, $LiteralPath, $Name, [switch]$Force)
        $script:store.Remove("$(if ($LiteralPath) { $LiteralPath } else { $Path })|$Name")
    }
    ${function:Get-ItemProperty} = {
        [CmdletBinding()] param($Path, $LiteralPath, $Name)
        $key = "$(if ($LiteralPath) { $LiteralPath } else { $Path })|$Name"
        if ($script:store.ContainsKey($key)) { [pscustomobject]@{ $Name = $script:store[$key] } }
    }
    ${function:Get-CimInstance} = {
        [CmdletBinding()] param($Namespace, $ClassName, $Filter, $OperationTimeoutSec)
        if ($ClassName -eq 'Win32_ComputerSystem') { return [pscustomobject]@{ PartOfDomain = $script:joined } }
        if ($ClassName -eq 'RSOP_GPO') { return [pscustomobject]@{ id = 'gpo1'; name = 'Workstation Baseline' } }
        if ($Namespace -eq 'root\rsop\computer' -and $script:owned) {
            [pscustomobject]@{ registryKey = $policyKey; valueName = $micPolicy; GPOID = 'gpo1' }
        }
    }
    ${function:Get-AppCapabilityAccessStatus} = {
        param($Capability)
        @{ disabled = ($script:store.Values -contains 2) -or ($script:store.Values -contains 'Deny') }
    }
}

function Test-Implementation {
    param([string]$Label)

    Reset-Fixture -Held 1
    $result = Set-AppCapabilityAccess -Capability microphone -Access Deny
    if (-not $result.error -or $result.message -notlike '*Workstation Baseline*') { throw "${Label}: a block that Group Policy overrides must be reported" }
    if ($store["HKLM:\$policyKey|$micPolicy"] -ne 1) { throw "${Label}: the Group Policy value was overwritten" }
    if ($store["HKCU:\$policyKey|$micPolicy"] -ne 2) { throw "${Label}: the unowned value was not set" }

    Reset-Fixture -Held 2
    $result = Set-AppCapabilityAccess -Capability microphone -Access Deny
    if ($result.status -ne 'updated') { throw "${Label}: Group Policy already blocking is not a failure: $($result.message)" }

    Reset-Fixture -Held 2
    $result = Set-AppCapabilityAccess -Capability microphone -Access Allow
    if (-not $result.error -or $result.message -notlike '*Workstation Baseline*') { throw "${Label}: a Group Policy block must be named" }
    if ($store["HKLM:\$policyKey|$micPolicy"] -ne 2) { throw "${Label}: the Group Policy value was removed" }

    Reset-Fixture -Joined $false
    $result = Set-AppCapabilityAccess -Capability microphone -Access Deny
    if ($result.status -ne 'updated' -or $store["HKLM:\$policyKey|$micPolicy"] -ne 2) { throw "${Label}: a workgroup PC must change as before" }
    Write-Output "PASS: $Label app access leaves Group Policy values alone"
}

& {
    . $sharedGuard
    . $sharedAccess
    . Install-Fakes
    Test-Implementation 'shared'
}

& {
    foreach ($function in @('Get-WCLocalJoinState', 'Get-WCDomainPolicyState', 'Get-WCDomainPolicyScope', 'Assert-WCNotDomainPolicy', 'Set-RegistryValueSafe', 'Remove-RegistryValueGuarded')) {
        . ([scriptblock]::Create((Get-SourceFunction $utils $function)))
    }
    . ([scriptblock]::Create((Get-SourceFunction $telemetry 'Set-AppCapabilityAccess')))
    $script:AppPrivacyValueNames = @{ microphone = $micPolicy }
    $script:DeviceAccessGuids = @{}
    . Install-Fakes
    Test-Implementation 'Free'
}

# The Remote Desktop redirection scripts are built in Rust, so they are checked
# as source: every policy write is asserted first, and the policy key is never
# recreated (New-Item -Force on an existing key deletes its values).
$rdp = Get-Content -LiteralPath (Join-Path $repo 'src-tauri/commander-free/src/rdp_redirection.rs') -Raw
foreach ($builder in @('set_capability', 'apply_recommended')) {
    # A function ends at a lone closing brace; "}}" lines belong to its script.
    $body = [regex]::Match($rdp, "(?s)fn $builder\(.*?\r?\n\}\r?\n").Value
    $assert = $body.IndexOf('Assert-WCNotDomainPolicy -Path $pol')
    $write = $body.IndexOf('New-ItemProperty -Path $pol')
    if ($assert -lt 0 -or $write -lt $assert) { throw "$builder writes a policy value before checking its owner" }
    if ($body -notmatch 'DOMAIN_POLICY_GUARD_PS_MODULE') { throw "$builder does not carry the guard" }
    if ($body -match '(?m)^New-Item -Path \$pol -Force') { throw "$builder recreates the policy key" }
}
Write-Output 'PASS: Remote Desktop redirection scripts check Group Policy first'
