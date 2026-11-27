$ErrorActionPreference = 'Stop'
$source = Join-Path $PSScriptRoot '..\..\src-tauri\commander-free\scripts\modules\privacy\cleanup.ps1'
$tokens = $null; $errors = $null
$ast = [System.Management.Automation.Language.Parser]::ParseFile((Resolve-Path $source).Path, [ref]$tokens, [ref]$errors)
if ($errors.Count) { throw 'Could not parse cleanup module.' }
$definition = $ast.Find({ param($node) $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq 'Get-DnsCacheEntries' }, $true)
. ([scriptblock]::Create($definition.Extent.Text))
function Test-Path { param($Path) return $true }
function Get-Content { param($Path, $ErrorAction) return @('# WINCOMMANDER_BLOCKLIST_START', '0.0.0.0 blocked.fixture.invalid', '# WINCOMMANDER_BLOCKLIST_END') }
function Get-DnsClientCache {
    param($ErrorAction)
    if ($script:denyDns) { throw 'DNS provider unavailable' }
    foreach ($name in @('ordinary.fixture.invalid', 'sub.blocked.fixture.invalid', '1.0.0.127.in-addr.arpa', '0.0.0.0', '.')) {
        [pscustomobject]@{ Entry=$name; Data=$(if ($null -ne $script:dnsValue) { $script:dnsValue } else { 'fixture' }); RecordType=1; Type=1; Status=0; TimeToLive=30; Section=1; DataLength=4; TimeStamp=0 }
    }
    if ($script:hostsPreload) {
        # Windows preloads each hosts line as a forward record and a derived reverse (PTR) record.
        [pscustomobject]@{ Entry='blocked.fixture.invalid'; Data='0.0.0.0'; RecordType=1; Type=1; Status=0; TimeToLive=86400; Section=1; DataLength=4; TimeStamp=0 }
        [pscustomobject]@{ Entry='0.0.0.0.in-addr.arpa'; Data='blocked.fixture.invalid'; RecordType=12; Type=12; Status=0; TimeToLive=86400; Section=1; DataLength=8; TimeStamp=0 }
    }
}
$local = Get-DnsCacheEntries
if ($local.error -or @($local.entries).Count -ne 5) { throw 'Local DNS details did not retain every returned entry.' }
$script:hostsPreload = $true
$local = Get-DnsCacheEntries
if ($local.error -or @($local.entries).Count -ne 5 -or @($local.entries | Where-Object { $_.name -eq 'blocked.fixture.invalid' -or $_.data -eq 'blocked.fixture.invalid' }).Count) { throw 'Hosts-file records that Windows reloads after every flush must not count as lookup history.' }
$script:hostsPreload = $false
$fleet = Get-DnsCacheEntries -FleetFiltered
if ($fleet.error -or @($fleet.entries).Count -ne 1 -or $fleet.entries[0].name -ne 'ordinary.fixture.invalid') { throw 'Fleet DNS filtering changed.' }
$script:denyDns = $true
if (-not (Get-DnsCacheEntries).error) { throw 'An unavailable DNS provider was reported as an empty cache.' }
$fleetCollector = $ast.Find({ param($node) $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq 'Get-FleetForensicProjection' }, $true)
if (-not $fleetCollector) { throw 'Fleet collector not found.' }
$projection = $ast.Find({ param($node) $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq 'New-FleetForensicProjection' }, $true)
if (-not $projection) { throw 'Fleet projection helper not found.' }
. ([scriptblock]::Create($projection.Extent.Text))
. ([scriptblock]::Create($fleetCollector.Extent.Text))
$script:denyDns = $false
$script:dnsValue = ('a' * 254) + [char]::ConvertFromUtf32(0x1F642) + ('b' * 300)
$view = Get-FleetForensicProjection -Category 'dns_cache'
if ($view.error -or $view.total -ne 1 -or $view.shown -ne 1 -or $view.records[0].name -ne 'ordinary.fixture.invalid') { throw 'Fleet must retain only its filtered DNS scope.' }
$cell = $view.records[0].data
if ($cell.Length -ne 255 -or $cell -cne (('a' * 254) + [char]0x2026) -or -not $view.records[0].dataTruncated) { throw 'Long values must fit the protocol limit without splitting a UTF-16 surrogate pair.' }
$script:dnsValue = 'a' * 256
$view = Get-FleetForensicProjection -Category 'dns_cache'
if ($view.records[0].data.Length -ne 256 -or $view.records[0].dataTruncated -or $view.records[0].data -cne $script:dnsValue) { throw 'A value exactly at the limit must remain unchanged.' }
$script:dnsValue = 'a' * 257
$view = Get-FleetForensicProjection -Category 'dns_cache'
if ($view.records[0].data.Length -ne 256 -or -not $view.records[0].dataTruncated -or $view.records[0].data -cne (('a' * 255) + [char]0x2026)) { throw 'An overlong ASCII value must include the marker within the limit.' }
Write-Output 'Passed: local DNS details retain records and Fleet keeps its prior scope with bounded cells.'
