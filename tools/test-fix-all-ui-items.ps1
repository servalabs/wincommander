$ErrorActionPreference = 'Stop'

# Contract for the Taskbar Debloat, End Task, Bing Search, Consumer Features
# and browser-extension actions plus the status helpers the probes call. Only
# the functions under test are loaded; the registry is an in-memory mock, so
# nothing on this machine changes.
$repoRoot = Split-Path -Parent $PSScriptRoot
$scripts = 'src-tauri\commander-free\scripts'

function Get-ScriptAst {
    param([string]$RelativePath)
    $tokens = $null
    $parseErrors = $null
    $ast = [System.Management.Automation.Language.Parser]::ParseFile((Join-Path $repoRoot $RelativePath), [ref]$tokens, [ref]$parseErrors)
    if ($parseErrors.Count -gt 0) { throw ($parseErrors | Out-String) }
    $ast
}

function Import-ScriptFunction {
    param([string]$RelativePath, [string[]]$Names)
    $ast = Get-ScriptAst $RelativePath
    foreach ($name in $Names) {
        $definition = $ast.Find({ param($node) $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq $name }, $true)
        if (-not $definition) { throw "Function $name was not found in $RelativePath." }
        . ([scriptblock]::Create($definition.Extent.Text.Replace("function $name", "function global:$name")))
    }
}

Import-ScriptFunction "$scripts\core\utils.ps1" @(
    'Remove-RegistryValueGuarded', 'Set-UserExplorerDword', 'Test-UserDwordEntries', 'Get-TaskbarDebloatEntries', 'Get-LegacyTaskbarMachinePolicies',
    'Test-TaskbarDebloated', 'Get-BingSearchEntries', 'Test-BingSearchDisabled', 'Get-ConsumerFeatureEntries',
    'Test-ConsumerFeaturesPolicyEdition', 'Test-ConsumerFeaturesDisabled'
)
Import-ScriptFunction "$scripts\modules\tweaks\ui.ps1" @(
    'Enable-EndTaskOnTaskbar', 'Disable-EndTaskOnTaskbar', 'Disable-BingSearch', 'Enable-BingSearch',
    'Remove-LegacyTaskbarMachinePolicies', 'Set-TaskbarDebloated', 'Reset-TaskbarDebloated'
)
Import-ScriptFunction "$scripts\modules\tweaks\system.ps1" @('Remove-LegacyConsumerFeatureValues', 'Disable-ConsumerFeatures', 'Enable-ConsumerFeatures')
Import-ScriptFunction "$scripts\modules\tweaks\security.ps1" @(
    'Set-BrowserExtensionPreferences', 'Get-BrowserExtensionSettingKey', 'Get-EnabledBrowserExtensions',
    'Get-DisabledBrowserExtensions', 'Install-ChromiumExtensions', 'Install-FirefoxExtensions',
    'Enable-EdgeHardening', 'Enable-HardenBrowserByName'
)
# The extension lists are script-scope data in security.ps1.
$securityAst = Get-ScriptAst "$scripts\modules\tweaks\security.ps1"
foreach ($variable in 'UBlockFull', 'UBlockLite', 'ChromiumExtensionsBase', 'FirefoxExtensions', 'BrowserExtensionPreferences') {
    $assignment = $securityAst.Find({ param($node)
        $node -is [System.Management.Automation.Language.AssignmentStatementAst] -and
        $node.Parent -is [System.Management.Automation.Language.NamedBlockAst] -and
        "$($node.Left)" -eq "`$script:$variable" }, $true)
    if (-not $assignment) { throw "Script variable $variable was not found in security.ps1." }
    . ([scriptblock]::Create($assignment.Extent.Text))
}

# ── In-memory registry ──
$script:reg = @{}
$script:allUserWrites = [System.Collections.Generic.List[string]]::new()
$script:refused = @()
$script:removedForcelist = @()
$script:removedProfileIds = @()
$script:removedGeckoGuids = @()

function Get-RegKey { param([string]$Path, [string]$Name) "$Path|$Name".ToLowerInvariant() }
function global:Test-Path { [CmdletBinding()] param([Parameter(Position = 0)][string]$Path, [string]$LiteralPath) $true }
function global:New-Item { [CmdletBinding()] param([Parameter(Position = 0)][string]$Path, [switch]$Force, [string]$ItemType) }
function global:Remove-ItemProperty {
    [CmdletBinding()]
    param([string]$Path, [string]$LiteralPath, [string]$Name, [switch]$Force)
    $script:reg.Remove((Get-RegKey $(if ($LiteralPath) { $LiteralPath } else { $Path }) $Name))
}
function global:Get-ItemProperty {
    [CmdletBinding()]
    param([Parameter(Position = 0)][string]$Path, [Parameter(Position = 1)][string[]]$Name, [string]$LiteralPath)
    $prefix = "$Path|".ToLowerInvariant()
    $found = [ordered]@{}
    foreach ($key in @($script:reg.Keys)) {
        if (-not $key.StartsWith($prefix)) { continue }
        $valueName = $script:realNames[$key]
        if ($Name -and ($Name -notcontains $valueName)) { continue }
        $found[$valueName] = $script:reg[$key]
    }
    if ($found.Count -eq 0) { return $null }
    [pscustomobject]$found
}
# Value names keep their casing for the mocked Get-ItemProperty.
$script:realNames = @{}
function global:Set-ItemProperty {
    [CmdletBinding()]
    param([string]$Path, [string]$LiteralPath, [string]$Name, $Value, [string]$Type, [switch]$Force)
    if ($script:refused -contains $Name) { throw 'Requested registry access is not allowed.' }
    $key = Get-RegKey $Path $Name
    $script:reg[$key] = $Value
    $script:realNames[$key] = $Name
}
# Stands in for the Group Policy guard: refuses the value names listed here.
$script:gpoOwned = @()
function global:Assert-WCNotDomainPolicy { param([string]$Path, [string]$Name) if ($Path -like '*\Policies\*' -and $script:gpoOwned -contains $Name) { throw "Not changed: your organization's Group Policy 'Fixture' controls this setting." } }
function global:Set-RegistryValueSafe { param([string]$Path, [string]$Name, $Value, [string]$Type) Assert-WCNotDomainPolicy -Path $Path -Name $Name; Set-ItemProperty -Path $Path -Name $Name -Value $Value -Type $Type -Force }
function global:Set-AllUserExplorerDword {
    param([string]$SubKey, [string]$Name, [int]$Value, [switch]$Remove)
    $script:allUserWrites.Add("$Name=$(if ($Remove) { 'removed' } else { $Value })")
    if ($Remove) { Remove-ItemProperty -Path "HKCU:\$SubKey" -Name $Name } else { Set-ItemProperty -Path "HKCU:\$SubKey" -Name $Name -Value $Value -Type DWord -Force }
    3
}
function global:Restart-Explorer { param([switch]$AllUsers) @{ status = 'refresh_requested'; allUsers = [bool]$AllUsers } }
function global:Test-ExplorerShellAvailable { $true }
function global:Test-IsAdmin { $true }
$script:teamsRemoved = $false
function global:Test-TeamsDeprovisioned { $script:teamsRemoved }
function global:Assert-IsAdmin {}
function global:Invoke-7Erase { param([string]$Path, [string]$Type, [string]$Name) Remove-ItemProperty -Path $Path -Name $Name }
function global:Remove-ChromiumExtensionForcelistEntries { param([string]$PolicyPath, [string[]]$ExtensionIds) $script:removedForcelist += $ExtensionIds }
function global:Remove-ChromiumExtensionProfileDataById { param([string]$BrowserName, [string[]]$ExtensionIds) $script:removedProfileIds += $ExtensionIds }
function global:Remove-GeckoExtensionProfileDataByGuid { param([string]$BrowserName, [string[]]$ExtensionGuids) $script:removedGeckoGuids += $ExtensionGuids }

function Reset-Registry {
    param([hashtable]$Seed = @{})
    $script:reg.Clear()
    $script:realNames.Clear()
    $script:allUserWrites.Clear()
    $script:refused = @()
    $script:gpoOwned = @()
    $script:removedForcelist = @()
    $script:removedProfileIds = @()
    $script:removedGeckoGuids = @()
    foreach ($entry in $Seed.GetEnumerator()) {
        $path, $name = $entry.Key -split '\|', 2
        Set-ItemProperty -Path $path -Name $name -Value $entry.Value -Type DWord -Force
    }
}
function Get-Reg { param([string]$Path, [string]$Name) $script:reg[(Get-RegKey $Path $Name)] }
function Test-RegHas { param([string]$Path, [string]$Name) $script:reg.ContainsKey((Get-RegKey $Path $Name)) }
function Assert-True { param([bool]$Condition, [string]$Message) if (-not $Condition) { throw $Message } }

$adv = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced'
$search = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Search'
$explorerPolicy = 'HKCU:\Software\Policies\Microsoft\Windows\Explorer'
$cdm = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager'
$cloud = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\CloudContent'
$ntVersion = 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
$expectedTaskbar = [ordered]@{
    "$adv|ShowTaskViewButton" = 0; "$adv|TaskbarDa" = 0; "$adv|TaskbarMn" = 0
    "$search|SearchboxTaskbarMode" = 0; "$explorerPolicy|HidePeopleBar" = 1
    'HKCU:\Software\Microsoft\Windows\CurrentVersion\Policies\Explorer|HideSCAMeetNow' = 1
}

# ── Taskbar Debloat ──
Reset-Registry @{
    "$adv|TaskbarAl" = 0
    'HKLM:\SOFTWARE\Policies\Microsoft\Windows\Windows Feeds|EnableFeeds' = 0
    'HKLM:\SOFTWARE\Policies\Microsoft\Windows\Windows Chat|ChatIcon' = 3
    'HKLM:\SOFTWARE\Policies\Microsoft\Dsh|AllowNewsAndInterests' = 1
}
$result = Set-TaskbarDebloated
Assert-True ($result.status -eq 'debloated') "Taskbar Debloat reported $($result.status)."
Assert-True ($script:allUserWrites.Count -eq 0) 'Current-user Taskbar Debloat wrote other user profiles.'
Assert-True (-not $result.shellRefresh.allUsers) 'Current-user Taskbar Debloat asked every session to sign out.'
foreach ($expected in $expectedTaskbar.GetEnumerator()) {
    $path, $name = $expected.Key -split '\|', 2
    Assert-True ((Get-Reg $path $name) -eq $expected.Value) "Taskbar Debloat did not write $name=$($expected.Value)."
}
$hkcuWrites = @($script:reg.Keys | Where-Object { $_.StartsWith('hkcu:') })
Assert-True ($hkcuWrites.Count -eq ($expectedTaskbar.Count + 1)) "Taskbar Debloat wrote unexpected user values: $($hkcuWrites -join ', ')"
Assert-True ((Get-Reg $adv 'TaskbarAl') -eq 0) 'Taskbar Debloat changed taskbar alignment.'
Assert-True (-not (Test-RegHas 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\Windows Feeds' 'EnableFeeds')) 'The legacy Feeds machine policy was left behind.'
Assert-True (-not (Test-RegHas 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\Windows Chat' 'ChatIcon')) 'The legacy Chat machine policy was left behind.'
Assert-True ((Get-Reg 'HKLM:\SOFTWARE\Policies\Microsoft\Dsh' 'AllowNewsAndInterests') -eq 1) 'A Widgets policy WinCommander did not write was removed.'
Assert-True (@($script:reg.Keys | Where-Object { $_.StartsWith('hklm:') }).Count -eq 1) 'Taskbar Debloat wrote a machine policy.'
Assert-True (Test-TaskbarDebloated) 'The taskbar status disagrees with the action.'
Write-Output 'PASS: Taskbar Debloat writes only the current user''s button values, leaves alignment and Widgets policy alone'


$result = Reset-TaskbarDebloated
Assert-True ($result.status -eq 'reset') "Taskbar Debloat undo reported $($result.status)."
Assert-True ((Get-Reg $adv 'ShowTaskViewButton') -eq 1 -and (Get-Reg $search 'SearchboxTaskbarMode') -eq 2) 'Undo did not restore Task View and Search.'
foreach ($name in 'TaskbarDa', 'TaskbarMn') { Assert-True (-not (Test-RegHas $adv $name)) "Undo left $name behind." }
Assert-True (-not (Test-RegHas $explorerPolicy 'HidePeopleBar')) 'Undo left HidePeopleBar behind.'
Assert-True ((Get-Reg $adv 'TaskbarAl') -eq 0) 'Undo changed taskbar alignment.'
Assert-True (-not (Test-TaskbarDebloated)) 'The taskbar status still reports debloated after undo.'
Write-Output 'PASS: Taskbar Debloat undo restores or removes every value it wrote'

Reset-Registry
$result = Set-TaskbarDebloated -AllUsers
Assert-True ($script:allUserWrites.Count -eq $expectedTaskbar.Count) 'All-users Taskbar Debloat skipped a profile write.'
Assert-True ($result.shellRefresh.allUsers) 'All-users Taskbar Debloat did not warn other sessions.'
Write-Output 'PASS: Taskbar Debloat reaches other profiles only with the all-users scope'

Reset-Registry
$script:refused = @('TaskbarDa')
$result = Set-TaskbarDebloated
Assert-True ($result.error -and $result.status -eq 'partial' -and $result.message -match 'TaskbarDa') 'A refused Widgets write was reported as applied.'
Assert-True (-not (Test-TaskbarDebloated)) 'The taskbar status reported debloated while Widgets is still shown.'
Write-Output 'PASS: a refused Widgets value reports partial and names the value'

# ── End Task on Taskbar ──
Reset-Registry
$result = Enable-EndTaskOnTaskbar
Assert-True ($script:allUserWrites.Count -eq 0 -and (Get-Reg "$adv\TaskbarDeveloperSettings" 'TaskbarEndTask') -eq 1) 'Current-user End Task wrote the wrong scope.'
$null = Disable-EndTaskOnTaskbar
Assert-True (-not (Test-RegHas "$adv\TaskbarDeveloperSettings" 'TaskbarEndTask')) 'End Task undo left the value behind.'
$null = Enable-EndTaskOnTaskbar -AllUsers
Assert-True ($script:allUserWrites -contains 'TaskbarEndTask=1') 'All-users End Task did not reach other profiles.'
Write-Output 'PASS: End Task on Taskbar respects the requested scope'

# ── Bing Search ──
Reset-Registry @{ "$search|BingSearchEnabled" = 0 }
Assert-True (-not (Test-BingSearchDisabled)) 'BingSearchEnabled alone was reported as disabling Windows 11 web results.'
$result = Disable-BingSearch
Assert-True ($result.status -eq 'disabled') "Disable Bing reported $($result.status)."
Assert-True ((Get-Reg $search 'BingSearchEnabled') -eq 0 -and (Get-Reg $explorerPolicy 'DisableSearchBoxSuggestions') -eq 1) 'Disable Bing did not write both values.'
Assert-True (@($script:reg.Keys).Count -eq 2) 'Disable Bing wrote unexpected values.'
Assert-True (Test-BingSearchDisabled) 'The Bing status disagrees with the action.'
$null = Enable-BingSearch
Assert-True ((Get-Reg $search 'BingSearchEnabled') -eq 1 -and -not (Test-RegHas $explorerPolicy 'DisableSearchBoxSuggestions')) 'Enable Bing did not fully undo.'
Write-Output 'PASS: Bing Search writes BingSearchEnabled and DisableSearchBoxSuggestions, and undo removes both'

Reset-Registry @{ 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsCopilot|TurnOffWindowsCopilot' = 1 }
$null = Disable-BingSearch
$null = Enable-BingSearch
Assert-True ((Get-Reg $explorerPolicy 'DisableSearchBoxSuggestions') -eq 1) 'Undoing Bing Search also undid Remove Copilot & AI.'
Write-Output 'PASS: Bing Search undo keeps the search policy Copilot removal still needs'

# ── Consumer Features ──
$installValues = 'SilentInstalledAppsEnabled', 'PreInstalledAppsEnabled', 'PreInstalledAppsEverEnabled', 'OemPreInstalledAppsEnabled'
Reset-Registry @{ "$ntVersion|EditionID" = 'Professional'; "$cloud|DisableWindowsConsumerFeatures" = 1 }
Assert-True (-not (Test-ConsumerFeaturesDisabled)) 'The Enterprise-only policy was reported as effective on Pro.'
Reset-Registry @{ "$ntVersion|EditionID" = 'Professional'; "$cdm|SubscribableContent-338388Enabled" = 0; "$cdm|ContentDeliveryAllowed" = 0 }
$result = Disable-ConsumerFeatures
Assert-True ($result.status -eq 'disabled' -and -not $result.policyWritten) 'Consumer Features on Pro wrote the policy or failed.'
foreach ($name in $installValues) { Assert-True ((Get-Reg $cdm $name) -eq 0) "Consumer Features did not write $name=0." }
Assert-True (-not (Test-RegHas $cloud 'DisableWindowsConsumerFeatures')) 'Consumer Features wrote a policy Pro ignores.'
Assert-True (-not (Test-RegHas $cdm 'SubscribableContent-338388Enabled')) 'The misspelled legacy value was left behind.'
Assert-True (@($script:reg.Keys | Where-Object { $_ -match 'subscribedcontent|systempanesuggestions' }).Count -eq 0) 'Consumer Features changed Start suggestions owned by another item.'
Assert-True ((Get-Reg $cdm 'ContentDeliveryAllowed') -eq 0) 'Consumer Features changed ContentDeliveryAllowed.'
Assert-True (Test-ConsumerFeaturesDisabled) 'The consumer-features status disagrees with the action on Pro.'
Write-Output 'PASS: Consumer Features works per user on Pro without the Enterprise-only policy'

Reset-Registry @{ "$ntVersion|EditionID" = 'Professional'; "$cdm|SubscribableContent-338387Enabled" = 0; "$cdm|ContentDeliveryAllowed" = 0 }
$null = Enable-ConsumerFeatures
foreach ($name in $installValues) { Assert-True ((Get-Reg $cdm $name) -eq 1) "Consumer Features undo did not restore $name." }
Assert-True ((Get-Reg $cdm 'ContentDeliveryAllowed') -eq 1) 'Undo of an earlier Consumer Features version left content delivery off.'
Reset-Registry @{ "$ntVersion|EditionID" = 'Professional'; "$cdm|ContentDeliveryAllowed" = 0 }
$null = Enable-ConsumerFeatures
Assert-True ((Get-Reg $cdm 'ContentDeliveryAllowed') -eq 0) 'Consumer Features undo changed a value it never wrote.'
Write-Output 'PASS: Consumer Features undo restores its values and only reverses older versions'' extras when they ran'

Reset-Registry @{ "$ntVersion|EditionID" = 'Enterprise' }
$result = Disable-ConsumerFeatures
Assert-True ($result.policyWritten -and (Get-Reg $cloud 'DisableWindowsConsumerFeatures') -eq 1) 'Consumer Features did not write the policy on Enterprise.'
$null = Enable-ConsumerFeatures
Assert-True (-not (Test-RegHas $cloud 'DisableWindowsConsumerFeatures')) 'Consumer Features undo left the policy behind.'
Reset-Registry @{ "$ntVersion|EditionID" = 'Enterprise'; "$cloud|DisableWindowsConsumerFeatures" = 1 }
Assert-True (Test-ConsumerFeaturesDisabled) 'The policy was not recognised on Enterprise.'
Write-Output 'PASS: Consumer Features uses the policy only where Windows honours it'

# ── Domain Group Policy ──
$feeds = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\Windows Feeds'
Reset-Registry @{ "$feeds|EnableFeeds" = 0; "$explorerPolicy|HidePeopleBar" = 0 }
$script:gpoOwned = @('EnableFeeds', 'HidePeopleBar')
$result = Set-TaskbarDebloated
Assert-True ($result.error -and $result.message -match "Group Policy 'Fixture'") 'An owned taskbar policy was not reported.'
Assert-True ((Get-Reg $explorerPolicy 'HidePeopleBar') -eq 0 -and (Get-Reg $feeds 'EnableFeeds') -eq 0) 'Taskbar Debloat changed a value Group Policy owns.'
Assert-True ((Get-Reg 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Policies\Explorer' 'HideSCAMeetNow') -eq 1) 'A refusal stopped the later taskbar values.'
$result = Reset-TaskbarDebloated
Assert-True ($result.error -and (Get-Reg $explorerPolicy 'HidePeopleBar') -eq 0) 'Taskbar undo removed a value Group Policy owns.'
Assert-True (-not (Test-RegHas 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Policies\Explorer' 'HideSCAMeetNow')) 'A refusal stopped the later taskbar undo.'

Reset-Registry @{ "$explorerPolicy|DisableSearchBoxSuggestions" = 0 }
$script:gpoOwned = @('DisableSearchBoxSuggestions')
$result = Disable-BingSearch
Assert-True ($result.error -and $result.message -match 'Group Policy' -and (Get-Reg $explorerPolicy 'DisableSearchBoxSuggestions') -eq 0) 'Disable Bing overrode Group Policy.'
$result = Enable-BingSearch
Assert-True ($result.error -and (Test-RegHas $explorerPolicy 'DisableSearchBoxSuggestions')) 'Enable Bing removed a value Group Policy owns.'

Reset-Registry @{ "$ntVersion|EditionID" = 'Enterprise'; "$cloud|DisableWindowsConsumerFeatures" = 0 }
$script:gpoOwned = @('DisableWindowsConsumerFeatures')
$result = Disable-ConsumerFeatures
Assert-True ($result.status -eq 'disabled' -and -not $result.policyWritten -and $result.note -match 'Group Policy') 'An owned consumer-features policy was not reported.'
Assert-True ((Get-Reg $cloud 'DisableWindowsConsumerFeatures') -eq 0) 'Consumer Features overrode Group Policy.'
Write-Output 'PASS: taskbar, search and consumer-features actions leave Group Policy values alone'

# ── Browser extension preferences ──
$edgePolicy = 'HKLM:\SOFTWARE\Policies\Microsoft\Edge'
$sponsorBlock = 'mnjggcdmjocbbbhaepdhchncahnbgone'
$clearUrls = 'lckanjgmijmafbedllaakclkaicjfmnk'
function Get-EdgeForcedIds { @((Get-Reg $edgePolicy 'ExtensionSettings' | ConvertFrom-Json).PSObject.Properties.Name) }

Reset-Registry
Set-BrowserExtensionPreferences -Json ''
Install-ChromiumExtensions -PolicyPath $edgePolicy -BrowserName 'Microsoft Edge'
Assert-True ((Get-EdgeForcedIds).Count -eq 7) 'Unsaved choices did not keep the UI default of every extension.'

Reset-Registry
$result = Enable-HardenBrowserByName -Name 'Microsoft Edge' -ExtensionPreferences '{"Microsoft Edge::sponsorblock":false,"clearurls":false,"Google Chrome::privacy-badger":false,"Microsoft Edge::clearurls":true}'
Assert-True ($result.status -eq 'hardened') "Edge hardening reported $($result.status)."
$ids = Get-EdgeForcedIds
Assert-True ($ids -notcontains $sponsorBlock) 'A disabled extension was still force-installed.'
Assert-True ($ids -contains $clearUrls) 'A browser-specific choice did not override the legacy slug.'
Assert-True ($ids -contains 'pkehgijcmpdhfbdbbnkijodmdjhbjlgp') 'Another browser''s choice changed Edge.'
Assert-True ($ids.Count -eq 6) "Edge force-installed $($ids.Count) extensions instead of 6."
Assert-True ($script:removedForcelist -contains $sponsorBlock -and $script:removedProfileIds -contains $sponsorBlock) 'Turning an extension off did not remove its force-install entry and files.'
Assert-True ($script:removedForcelist -notcontains $clearUrls) 'An enabled extension was removed.'
Write-Output 'PASS: Chromium hardening force-installs only the extensions the user selected'

$firefoxPolicy = 'HKLM:\SOFTWARE\Policies\Mozilla\Firefox'
Reset-Registry
Set-ItemProperty -Path "$firefoxPolicy\Extensions\Install" -Name 'WinCommander-sponsorblock' -Value 'https://addons.mozilla.org/firefox/downloads/latest/sponsorblock/latest.xpi' -Type String -Force
Set-BrowserExtensionPreferences -Json '{"Firefox::sponsorblock":false}'
Install-FirefoxExtensions -PolicyPath $firefoxPolicy -BrowserName 'Firefox'
Assert-True (-not (Test-RegHas "$firefoxPolicy\Extensions\Install" 'WinCommander-sponsorblock')) 'A disabled Firefox extension kept its install entry.'
Assert-True ($script:removedGeckoGuids -contains 'sponsorBlocker@ajay.app') 'A disabled Firefox extension kept its profile files.'
Assert-True ((Get-Reg $firefoxPolicy 'ExtensionSettings') -notmatch 'sponsorBlocker') 'A disabled Firefox extension kept its ExtensionSettings entry.'
Write-Output 'PASS: Firefox hardening removes a deselected extension'

Reset-Registry
$result = Enable-HardenBrowserByName -Name 'Microsoft Edge' -ExtensionPreferences '[true]'
Assert-True ($result.error -and -not (Test-RegHas $edgePolicy 'ExtensionSettings')) 'Malformed preferences installed extensions.'
Write-Output 'PASS: malformed extension preferences stop before anything is installed'

Reset-Registry @{ 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\Windows Chat|ChatIcon' = 3 }
$script:teamsRemoved = $true
$result = Set-TaskbarDebloated
$script:teamsRemoved = $false
Assert-True ((Get-Reg 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\Windows Chat' 'ChatIcon') -eq 3) 'Taskbar Debloat removed the policy that keeps removed Teams from reinstalling.'
Write-Output 'PASS: Taskbar Debloat keeps the Chat policy when Teams was removed'
