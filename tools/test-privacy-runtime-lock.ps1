# Checks the pinned Privacy Shield runtime install against mocks. pip is never run:
# every Python invocation is a recording stand-in, and the staging folder is a scratch folder.
$ErrorActionPreference = 'Stop'
$source = Join-Path $PSScriptRoot '../src-tauri/commander-free/scripts/modules/dependencies/dependencies.ps1'
$errors = $null
# The module is UTF-8 without a byte order mark and is loaded as UTF-8, so read it the same way.
$ast = [Management.Automation.Language.Parser]::ParseInput([IO.File]::ReadAllText((Resolve-Path $source), (New-Object Text.UTF8Encoding($false))), [ref]$null, [ref]$errors)
if ($errors.Count) { throw ($errors | Out-String) }
$functions = @($ast.FindAll({ param($n) $n -is [Management.Automation.Language.FunctionDefinitionAst] }, $true))
function Get-Definition([string]$Name) {
    $found = @($functions | Where-Object { $_.Name -eq $Name })
    if ($found.Count -ne 1) { throw "Expected one definition of $Name, found $($found.Count)." }
    return $found[0]
}
foreach ($name in @('Get-AIPipBootstrapLock', 'Get-AIRuntimeLock', 'Invoke-AIPythonProcess', 'Invoke-AIPipLockedInstall', 'Install-PrivacyShieldAI')) {
    . ([scriptblock]::Create((Get-Definition $name).Extent.Text))
}
function Expect-Failure([scriptblock]$Action, [string]$Pattern) {
    $failed = $null
    try { & $Action | Out-Null } catch { $failed = $_.Exception.Message }
    if ($null -eq $failed) { throw 'Expected operation to fail.' }
    if ($Pattern -and $failed -notmatch $Pattern) { throw "Unexpected failure text: $failed" }
}

# 1. The lock text: exact pins, sha256 only, nothing else.
function Read-Lock([string]$Text) {
    $entries = [ordered]@{}
    $current = $null
    foreach ($raw in ($Text -split "`r?`n")) {
        $line = $raw.TrimEnd()
        if ($line -eq '' -or $line.StartsWith('#')) { continue }
        if ($line -match '^([A-Za-z0-9][A-Za-z0-9._-]*)==([0-9][A-Za-z0-9.+!_-]*) \\$') {
            $current = $Matches[1].ToLowerInvariant()
            if ($entries.Contains($current)) { throw "Duplicate pin: $current" }
            $entries[$current] = @{ version = $Matches[2]; hashes = @() }
        }
        elseif ($line -match '^    --hash=sha256:([0-9a-f]{64})( \\)?$' -and $current) {
            $entries[$current].hashes += $Matches[1]
        }
        else { throw "Unexpected requirement line: $line" }
    }
    return $entries
}
$main = Read-Lock (Get-AIRuntimeLock)
$bootstrap = Read-Lock (Get-AIPipBootstrapLock)
foreach ($entry in @($main.Values) + @($bootstrap.Values)) {
    if ($entry.hashes.Count -lt 1) { throw 'A pin has no hash.' }
    if (@($entry.hashes | Select-Object -Unique).Count -ne $entry.hashes.Count) { throw 'Duplicate hash in a pin.' }
}
foreach ($required in @('mediapipe', 'opencv-python', 'opencv-contrib-python', 'pyqt6', 'pyqt6-qt6', 'pyqt6-sip', 'pillow', 'numpy', 'absl-py', 'sounddevice', 'cffi', 'matplotlib')) {
    if (-not $main.Contains($required)) { throw "Runtime lock is missing $required." }
}
if ($bootstrap.Count -ne 1 -or -not $bootstrap.Contains('pip')) { throw 'The bootstrap lock must pin exactly pip.' }
if (-not $main['numpy'].version.StartsWith('1.')) { throw 'numpy must stay below 2 (the existing repair rule).' }
if ($main['opencv-python'].version -ne $main['opencv-contrib-python'].version) { throw 'The two OpenCV packages share the cv2 module and must match.' }
foreach ($text in @((Get-AIRuntimeLock), (Get-AIPipBootstrapLock))) {
    if ($text -match '[^\x09\x0A\x0D\x20-\x7E]') { throw 'The lock text must be plain ASCII.' }
}

# Golden digests: changing any pin or hash needs a deliberate second edit here. Regenerate the lock
# with tools/privacy-runtime-lock.py, re-check it against PyPI, then update these values.
function Get-TextDigest([string]$Text) {
    $bytes = [Text.Encoding]::ASCII.GetBytes(($Text -replace "`r`n", "`n"))
    return ([BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash($bytes)) -replace '-', '').ToLowerInvariant()
}
if ((Get-TextDigest (Get-AIPipBootstrapLock)) -ne '9eadcb801111d46418e1b7883dfc3e1476d6f17333365d086ca6ac5ddc6ffb55') { throw 'The pip bootstrap lock changed; update the golden digest after re-verifying it.' }
if ((Get-TextDigest (Get-AIRuntimeLock)) -ne 'b31c6bd748342bae037a71f92c5f240444b14e8a26fb18a90b7a87421acc48d0') { throw 'The runtime lock changed; update the golden digest after re-verifying it.' }

# 2. No pip install anywhere except the hash-checked helper.
$installers = @($functions | Where-Object {
    $sequences = @($_.FindAll({ param($n) $n -is [Management.Automation.Language.CommandAst] -or $n -is [Management.Automation.Language.ArrayLiteralAst] }, $true) | ForEach-Object {
        $items = if ($_ -is [Management.Automation.Language.CommandAst]) { $_.CommandElements } else { $_.Elements }
        , @($items | ForEach-Object { if ($_ -is [Management.Automation.Language.StringConstantExpressionAst]) { $_.Value } else { $null } })
    })
    @($sequences | Where-Object { $i = [Array]::IndexOf($_, 'pip'); $i -ge 0 -and $i + 1 -lt $_.Count -and $_[$i + 1] -eq 'install' }).Count -gt 0
})
if ($installers.Count -ne 1 -or $installers[0].Name -ne 'Invoke-AIPipLockedInstall') { throw "pip install must only run in Invoke-AIPipLockedInstall; found: $(($installers | ForEach-Object Name) -join ', ')" }
$helperStrings = @((Get-Definition 'Invoke-AIPipLockedInstall').FindAll({ param($n) $n -is [Management.Automation.Language.StringConstantExpressionAst] }, $true) | ForEach-Object { $_.Value })
foreach ($flag in @('--require-hashes', '--only-binary=:all:')) { if ($helperStrings -notcontains $flag) { throw "The helper does not pass $flag." } }
if ($helperStrings -contains '--no-deps' -or $helperStrings -contains '--upgrade' -or $helperStrings -contains '--index-url' -or $helperStrings -contains '--extra-index-url') { throw 'The helper passes an option that weakens the pin.' }

# The real process wrapper keeps the exit code and the plain stderr text, also on Windows PowerShell 5.1 under 'Stop'.
$native = Join-Path ([Environment]::SystemDirectory) 'cmd.exe'
$real = Invoke-AIPythonProcess $native @('/c', 'echo plain pip failure line 1>&2 & exit 3')
if ($real.exitCode -ne 3) { throw "The wrapper lost the exit code: $($real.exitCode)" }
if ($real.output -ne 'plain pip failure line') { throw "The wrapper output was not the plain stderr text: $($real.output)" }
# 3. The helper against a recording stand-in.
$scratch = Join-Path ([IO.Path]::GetTempPath()) ('wc-lock-test-' + [Guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($scratch)
try {
    $script:admin = $true; $script:calls = @(); $script:written = @(); $script:exit = 0; $script:output = ''; $script:staged = @()
    function Test-IsAdmin { $script:admin }
    function New-WinCommanderPrivateStagingDirectory {
        $dir = Join-Path $scratch ('private-' + [Guid]::NewGuid().ToString('N'))
        [void][IO.Directory]::CreateDirectory($dir); $script:staged += $dir; return $dir
    }
    function Invoke-AIPythonProcess {
        param($PythonExe, [string[]]$Arguments)
        $script:calls += , @($Arguments)
        $index = [Array]::IndexOf($Arguments, '-r')
        if ($index -ge 0) { $script:written += , @{ path = $Arguments[$index + 1]; bytes = [IO.File]::ReadAllBytes($Arguments[$index + 1]) } }
        return @{ exitCode = $script:exit; output = $script:output }
    }
    function Reset-Calls { $script:calls = @(); $script:written = @(); $script:exit = 0; $script:output = ''; $script:staged = @() }

    foreach ($case in @(@{ admin = $true }, @{ admin = $false })) {
        Reset-Calls; $script:admin = $case.admin
        Invoke-AIPipLockedInstall -PythonExe 'python-standin' -Requirements (Get-AIRuntimeLock) -Force
        if ($script:calls.Count -ne 1) { throw 'Expected a single pip call.' }
        $pipArgs = $script:calls[0]
        $expectedArgs = @('-E', '-P', '-m', 'pip', 'install', '--require-hashes', '--only-binary=:all:', '--disable-pip-version-check', '--no-input', '--quiet', '--no-warn-script-location', '-r', $script:written[0].path, '--force-reinstall')
        if (($pipArgs -join "`n") -ne ($expectedArgs -join "`n")) { throw "Unexpected pip arguments: $($pipArgs -join ' ')" }
        $bytes = $script:written[0].bytes
        if ($bytes.Length -ge 3 -and $bytes[0] -eq 0xEF) { throw 'The requirements file has a byte order mark.' }
        if ($bytes -contains 13) { throw 'The requirements file must use LF line endings.' }
        $expected = ([Text.Encoding]::ASCII.GetBytes(((Get-AIRuntimeLock) -replace "`r`n", "`n")))
        if ([Convert]::ToBase64String($bytes) -ne [Convert]::ToBase64String($expected)) { throw 'The file written does not equal the lock.' }
        if (Test-Path -LiteralPath $script:written[0].path) { throw 'The requirements file was not removed.' }
        if ($case.admin -and $script:staged.Count -ne 1) { throw 'An elevated run must use the private staging folder.' }
        if (-not $case.admin -and $script:staged.Count -ne 0) { throw 'A non-elevated run cannot use the private staging folder.' }
        if ($case.admin -and (Test-Path -LiteralPath $script:staged[0])) { throw 'The staging folder was not removed.' }
    }
    Reset-Calls; $script:admin = $true; $script:exit = 1; $script:output = "line one`nTHESE PACKAGES DO NOT MATCH THE HASHES FROM THE REQUIREMENTS FILE."
    Expect-Failure { Invoke-AIPipLockedInstall -PythonExe 'python-standin' -Requirements (Get-AIRuntimeLock) } 'exit code 1.*DO NOT MATCH'
    if (Test-Path -LiteralPath $script:staged[0]) { throw 'The staging folder was not removed after a failure.' }

    # 4. The whole install flow with a stand-in interpreter.
    $script:python = { $global:LASTEXITCODE = 0; $script:direct += , @($args) }
    $script:direct = @(); $script:missing = @('mediapipe', 'numpy'); $script:repaired = $false
    function Find-Python312Exe { return $script:python }
    function Test-VCRedistInstalled { return @{ installed = $true } }
    function Install-VCRedist { return @{ success = $true } }
    function Test-PrivacyShieldAIInstalled { return @{ installed = ($script:missing.Count -eq 0); missing = $script:missing } }
    function Write-Host {}
    foreach ($case in @(@{ target = $null; missing = @('mediapipe', 'numpy'); expectForce = $true }, @{ target = 'Pillow'; missing = @('Pillow'); expectForce = $false })) {
        Reset-Calls; $script:direct = @(); $script:admin = $true; $script:missing = $case.missing
        # After the install the verification call must see nothing missing.
        function Test-PrivacyShieldAIInstalled { $m = $script:missing; if ($script:calls.Count -ge 2) { $m = @() }; return @{ installed = ($m.Count -eq 0); missing = $m } }
        $result = Install-PrivacyShieldAI -Target $case.target
        if (-not $result.success) { throw 'Install flow did not report success.' }
        if ($script:calls.Count -ne 2) { throw "Expected the pip bootstrap and one runtime install, saw $($script:calls.Count) pip calls." }
        for ($i = 0; $i -lt $script:calls.Count; $i++) {
            $expectedArgs = @('-E', '-P', '-m', 'pip', 'install', '--require-hashes', '--only-binary=:all:', '--disable-pip-version-check', '--no-input', '--quiet', '--no-warn-script-location', '-r', $script:written[$i].path)
            if ($i -eq 1 -and $case.expectForce) { $expectedArgs += '--force-reinstall' }
            if (($script:calls[$i] -join "`n") -ne ($expectedArgs -join "`n")) { throw "Unexpected pip arguments: $($script:calls[$i] -join ' ')" }
        }
        $bootText = [Text.Encoding]::ASCII.GetString($script:written[0].bytes)
        if ((Read-Lock $bootText).Count -ne 1 -or -not (Read-Lock $bootText).Contains('pip')) { throw 'pip was not bootstrapped from its own pinned hash.' }
        $runText = [Text.Encoding]::ASCII.GetString($script:written[1].bytes)
        if (-not (Read-Lock $runText).Contains('mediapipe')) { throw 'The runtime install did not use the runtime lock.' }

        $direct = @($script:direct | ForEach-Object { $_ -join ' ' })
        if (@($direct | Where-Object { $_ -match '(^| )-m ' -and $_ -notmatch '^-E -P ' }).Count) { throw 'A direct interpreter call ran without -E -P.' }
        if (@($direct | Where-Object { $_ -match 'pip install' }).Count) { throw 'A pip install bypassed the pinned helper.' }
    }
}
finally { Remove-Item -LiteralPath $scratch -Recurse -Force -ErrorAction SilentlyContinue }
Write-Output 'Privacy runtime lock fixture tests passed.'