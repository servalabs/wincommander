$ErrorActionPreference = 'Stop'
# Static/mocked: winget is never launched. The process helper is exercised only
# with cmd.exe / powershell.exe no-op children.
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

$mocked = @('Invoke-WcProcessWithTimeout', 'Get-WingetInstallOutcome', 'Get-WingetInstallFailureReason', 'Test-WingetPackageInstalled', 'Install-WingetPackage', 'Install-WingetApps', 'Assert-IsAdmin', 'Resolve-WingetPath', 'Install-RamDiskEngineDep', 'Install-EverythingSearchCli')
try {
    # ── Bounded process runner (real children, nothing installed) ──
    Import-ScriptFunction 'core\utils.ps1' @('Invoke-WcProcessWithTimeout')
    $cmd = Join-Path $env:SystemRoot 'System32\cmd.exe'
    $run = Invoke-WcProcessWithTimeout -FilePath $cmd -Arguments @('/c', 'echo wc-output& exit 3010') -TimeoutSeconds 30
    Assert-True ($run.ExitCode -eq 3010 -and -not $run.TimedOut) "exit code must be reported, got $($run.ExitCode)"
    Assert-True ($run.Output -eq 'wc-output') "child output must be captured, not inherited, got '$($run.Output)'"
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $ps = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    $run = Invoke-WcProcessWithTimeout -FilePath $ps -Arguments @('-NoProfile', '-Command', 'Start-Sleep -Seconds 60') -TimeoutSeconds 2
    Assert-True ($run.TimedOut -and $null -eq $run.ExitCode) 'a hung child must time out with an unknown exit code'
    Assert-True ($clock.Elapsed.TotalSeconds -lt 20) "the deadline must be enforced, took $($clock.Elapsed.TotalSeconds) s"

    # ── Installs serialised on an install lock: queued time is not charged ──
    # Mirrors winget: a fake "winget" waits for a session-local named mutex,
    # then runs its "installer" as a child process while holding it. Another
    # process (the "other install") holds the lock first.
    Import-ScriptFunction 'modules\apps\winget.ps1' @('Test-WingetInstallLockHeld', 'Test-ProcessHasInstallerChild')
    $lockName = "WcTestInstallLock-$([guid]::NewGuid().ToString('N'))"
    $fakeDir = Join-Path ([IO.Path]::GetTempPath()) ("wc-fake-winget-" + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $fakeDir | Out-Null
    $fakeWinget = Join-Path $fakeDir 'fake-winget.ps1'
    Set-Content -LiteralPath $fakeWinget -Value @'
param([string]$LockName)
$mutex = New-Object System.Threading.Mutex($false, $LockName)
try { [void]$mutex.WaitOne() } catch [System.Threading.AbandonedMutexException] {}
try {
    $installer = Start-Process -FilePath "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe" -ArgumentList '-NoProfile', '-Command', 'Start-Sleep -Seconds 1' -PassThru -WindowStyle Hidden
    $installer.WaitForExit()
}
finally { $mutex.ReleaseMutex(); $mutex.Dispose() }
exit 0
'@
    $probe = [scriptblock]::Create("param(`$ProcessId) (Test-WingetInstallLockHeld -Name '$lockName') -and -not (Test-ProcessHasInstallerChild -ProcessId `$ProcessId)")
    function Start-OtherInstall([int]$HoldSeconds) {
        $job = Start-Job -ScriptBlock {
            param($Name, $Seconds)
            $mutex = New-Object System.Threading.Mutex($false, $Name)
            [void]$mutex.WaitOne()
            Start-Sleep -Seconds $Seconds
            $mutex.ReleaseMutex()
        } -ArgumentList $lockName, $HoldSeconds
        $wait = [Diagnostics.Stopwatch]::StartNew()
        while (-not (Test-WingetInstallLockHeld -Name $lockName)) {
            if ($wait.Elapsed.TotalSeconds -gt 30) { throw 'the simulated other install never took the lock' }
            Start-Sleep -Milliseconds 100
        }
        return $job
    }
    $fakeArgs = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $fakeWinget, $lockName)
    try {
        Assert-True (-not (Test-WingetInstallLockHeld -Name $lockName)) 'a lock nobody holds must read as free'

        # Control: a deadline that counts queued time falsely times this app out.
        $job = Start-OtherInstall -HoldSeconds 15
        $run = Invoke-WcProcessWithTimeout -FilePath $ps -Arguments $fakeArgs -TimeoutSeconds 10
        Assert-True $run.TimedOut 'control: without the waiting probe the queued app must time out (this is the reported bug)'
        $job | Wait-Job -Timeout 30 | Remove-Job -Force

        # Fix: the same app, same 10 s deadline, queued 15 s behind another install.
        $job = Start-OtherInstall -HoldSeconds 15
        $run = Invoke-WcProcessWithTimeout -FilePath $ps -Arguments $fakeArgs -TimeoutSeconds 10 -MaxWallSeconds 90 -WaitingProbe $probe -PollMilliseconds 200
        Assert-True (-not $run.TimedOut -and $run.ExitCode -eq 0) "a queued app must not time out while it waits for the lock (active $($run.ActiveSeconds) s, waited $($run.WaitingSeconds) s)"
        Assert-True ($run.WaitingSeconds -ge 8) "the wait behind the other install must be measured, got $($run.WaitingSeconds) s"
        $job | Wait-Job -Timeout 30 | Remove-Job -Force

        # The overall cap still applies to a wait that never ends.
        $job = Start-OtherInstall -HoldSeconds 10
        $run = Invoke-WcProcessWithTimeout -FilePath $ps -Arguments $fakeArgs -TimeoutSeconds 60 -MaxWallSeconds 3 -WaitingProbe $probe -PollMilliseconds 200
        Assert-True ($run.TimedOut -and $run.StoppedWhileWaiting) 'a wall-capped app stopped while queued must say its install never started'
        $job | Wait-Job -Timeout 30 | Remove-Job -Force
    }
    finally {
        Get-Job | Remove-Job -Force -ErrorAction SilentlyContinue
        Remove-Item -LiteralPath $fakeDir -Recurse -Force -ErrorAction SilentlyContinue
    }

    # ── Exit-code classification ──
    Import-ScriptFunction 'modules\apps\winget.ps1' @('Get-WingetInstallOutcome', 'Get-WingetInstallFailureReason', 'Test-WingetPackageInstalled', 'Install-WingetPackage', 'Install-WingetApps')
    $expected = @{
        0 = 'installed'; 3010 = 'installed-reboot-required'; 1641 = 'installed-reboot-required'
        -1978334967 = 'installed-reboot-required'; -1978334965 = 'installed-reboot-required'
        1638 = 'already-installed'; -1978334963 = 'already-installed'; -1978334962 = 'already-installed'
        -1978335135 = 'already-installed'; -1978335189 = 'already-installed'
        # 0x8A150014 "no packages found" was misread as "already installed" before.
        -1978335212 = 'failed'; -1978335215 = 'failed'; -1978334974 = 'failed'; 1 = 'failed'
    }
    foreach ($code in $expected.Keys) {
        $actual = Get-WingetInstallOutcome -ExitCode $code
        Assert-True ($actual -eq $expected[$code]) "exit $code must be '$($expected[$code])', got '$actual'"
    }
    Assert-True ((Get-WingetInstallFailureReason -ExitCode -1978335212) -like '*no package*') 'no-package must be explained'
    Assert-True ((Get-WingetInstallFailureReason -ExitCode -1978335215) -like '*hash*not run*') 'hash mismatch must be a stop, not a retry'

    # ── Per-package install with a mocked winget ──
    $global:calls = @()
    $global:installResult = $null
    $global:listResult = $null
    function global:Invoke-WcProcessWithTimeout {
        param([string]$FilePath, [string[]]$Arguments, [int]$TimeoutSeconds, [scriptblock]$WaitingProbe, [int]$MaxWallSeconds)
        $global:calls += [pscustomobject]@{ Verb = $Arguments[0]; Arguments = $Arguments; TimeoutSeconds = $TimeoutSeconds; WaitingProbe = $WaitingProbe; MaxWallSeconds = $MaxWallSeconds }
        switch ($Arguments[0]) {
            'install' { return $global:installResult }
            'list' { return $global:listResult }
            default { return [pscustomobject]@{ ExitCode = 0; TimedOut = $false; Output = '' } }
        }
    }
    $vc = 'Microsoft.VCRedist.2015+.x64'
    $notListed = [pscustomobject]@{ ExitCode = -1978335212; TimedOut = $false; Output = 'No installed package found matching input criteria.' }
    $listed = [pscustomobject]@{ ExitCode = 0; TimedOut = $false; Output = "Name Id Version`r`nMicrosoft Visual C++ 2015-2022 Redistributable (x64) $vc 14.52.37029.0" }

    $global:installResult = [pscustomobject]@{ ExitCode = 1638; TimedOut = $false; Output = '' }
    $result = Install-WingetPackage -WingetPath 'C:\fake\winget.exe' -AppId $vc -TimeoutSeconds 840
    Assert-True ($result.status -eq 'already-installed') 'VC++ "newer version installed" (1638) must be success'
    $install = $global:calls | Where-Object Verb -eq 'install' | Select-Object -First 1
    foreach ($flag in @('--exact', '--silent', '--accept-source-agreements', '--accept-package-agreements', '--disable-interactivity', '--source', 'winget')) {
        Assert-True ($install.Arguments -contains $flag) "install must pass $flag"
    }
    Assert-True (-not ($install.Arguments -contains '--force')) '--force must not re-run installers of installed packages'
    Assert-True (-not ($install.Arguments -contains '--ignore-security-hash')) 'hash checks must never be bypassed'
    Assert-True ($install.TimeoutSeconds -eq 840) 'the per-app deadline must reach the process runner'
    Assert-True ($null -ne $install.WaitingProbe) 'winget install must run with the install-lock waiting probe'
    Assert-True ("$($install.WaitingProbe)" -like '*Test-WingetInstallQueued*') 'the probe must test the winget install lock'
    Assert-True (-not ($global:calls | Where-Object Verb -eq 'list')) 'a recognised outcome needs no post-check'

    $global:calls = @()
    $global:installResult = [pscustomobject]@{ ExitCode = 3010; TimedOut = $false; Output = '' }
    Assert-True ((Install-WingetPackage -WingetPath 'C:\fake\winget.exe' -AppId $vc -TimeoutSeconds 840).status -eq 'installed-reboot-required') 'reboot-required must be success'

    # The reported failure: the install timed out. Verify instead of guessing.
    $global:installResult = [pscustomobject]@{ ExitCode = $null; TimedOut = $true; Output = '' }
    $global:listResult = $listed
    $result = Install-WingetPackage -WingetPath 'C:\fake\winget.exe' -AppId $vc -TimeoutSeconds 840
    Assert-True ($result.status -eq 'installed' -and $result.verifiedAfter -eq 'timeout') 'a timed-out install that Windows shows as installed is a success'

    $global:listResult = $notListed
    $global:installResult = [pscustomobject]@{ ExitCode = $null; TimedOut = $true; Output = ''; ActiveSeconds = 840; WaitingSeconds = 600; StoppedWhileWaiting = $false }
    $result = Install-WingetPackage -WingetPath 'C:\fake\winget.exe' -AppId $vc -TimeoutSeconds 840
    Assert-True ($result.status -eq 'failed' -and $result.timedOut) 'a timed-out install that is not present is a failure'
    Assert-True ($result.message -like "Installation failed for ${vc}: its own download and installer did not finish within 14 minutes (not counting 10 minutes queued*") "timeout message, got: $($result.message)"

    $global:installResult = [pscustomobject]@{ ExitCode = $null; TimedOut = $true; Output = ''; ActiveSeconds = 20; WaitingSeconds = 3000; StoppedWhileWaiting = $true }
    $result = Install-WingetPackage -WingetPath 'C:\fake\winget.exe' -AppId $vc -TimeoutSeconds 840 -MaxWallSeconds 3020
    Assert-True ($result.status -eq 'failed' -and $result.message -like '*still waiting for another installation*installer never started*') "a wall-capped queued app must say it never started, got: $($result.message)"
    Assert-True (@($global:calls | Where-Object Verb -eq 'install')[-1].MaxWallSeconds -eq 3020) 'the wall cap must reach the process runner'

    $global:installResult = [pscustomobject]@{ ExitCode = -1978335212; TimedOut = $false; Output = '' }
    $result = Install-WingetPackage -WingetPath 'C:\fake\winget.exe' -AppId 'Vendor.Missing' -TimeoutSeconds 840
    Assert-True ($result.status -eq 'failed' -and $result.message -like '*no package*') 'no-package must fail instead of claiming "already installed"'

    # ── Batch: per-app deadline and the overall budget ──
    $env:WINCMD_SCRIPT_DEADLINE_SECS = '1200'
    function global:Assert-IsAdmin {}
    function global:Resolve-WingetPath { 'C:\fake\winget.exe' }
    function global:Install-RamDiskEngineDep { @{ success = $true } }
    function global:Install-EverythingSearchCli { 'C:\fake\es.exe' }
    $global:calls = @()
    $global:installResult = [pscustomobject]@{ ExitCode = 0; TimedOut = $false; Output = '' }
    $result = Install-WingetApps -AppIds @("$vc,Git.Git")
    Assert-True ($result.status -eq 'success' -and @($result.results).Count -eq 2) 'two installs must succeed'
    $verbs = @($global:calls | ForEach-Object Verb)
    Assert-True (($verbs -join ',') -eq 'source,install,install') "source update once, then one install per app, got $($verbs -join ',')"
    Assert-True (@($global:calls | Where-Object Verb -eq 'source')[0].TimeoutSeconds -le 120) 'source update must be bounded'
    Assert-True (@($global:calls | Where-Object Verb -eq 'install' | Where-Object { $_.TimeoutSeconds -gt 840 }).Count -eq 0) 'no app may get more than its own deadline'

    $global:calls = @()
    $result = Install-WingetApps -AppIds @($vc) -BudgetSeconds 300
    $timeout = @($global:calls | Where-Object Verb -eq 'install')[0].TimeoutSeconds
    Assert-True ($timeout -le 180 -and $timeout -ge 170) "per-app deadline must leave room for the post-check inside the budget, got $timeout"

    $global:calls = @()
    $result = Install-WingetApps -AppIds @($vc) -BudgetSeconds 150
    Assert-True ($result.error -and $result.message -like '*was not started*' -and -not ($global:calls | Where-Object Verb -eq 'install')) 'an exhausted budget must refuse to start rather than be killed mid-install'

    $result = Install-WingetApps -AppIds @($vc) -BudgetSeconds 99999 -PerAppTimeoutSeconds 99999
    $timeout = @($global:calls | Where-Object Verb -eq 'install')[-1].TimeoutSeconds
    Assert-True ($timeout -le 840) "router-supplied deadlines must be clamped below the backend deadline, got $timeout"

    $global:installResult = [pscustomobject]@{ ExitCode = -1978335215; TimedOut = $false; Output = '' }
    $global:listResult = $notListed
    $result = Install-WingetApps -AppIds @($vc)
    Assert-True ($result.error -and $result.status -eq 'failed' -and $result.message -like '*hash*') 'a hash mismatch must surface as a failure'
    Assert-True (-not ($global:calls | Where-Object { $_.Arguments -contains '--ignore-security-hash' })) 'no hash-bypass retry'

    # The panel's longer backend deadline reaches the script: a queued app may
    # wait up to it, while its own work keeps the 14-minute limit.
    $env:WINCMD_SCRIPT_DEADLINE_SECS = '7200'
    $global:calls = @()
    $global:installResult = [pscustomobject]@{ ExitCode = 0; TimedOut = $false; Output = '' }
    $result = Install-WingetApps -AppIds @($vc)
    $install = @($global:calls | Where-Object Verb -eq 'install')[0]
    Assert-True ($install.TimeoutSeconds -eq 840) "own-work deadline stays 14 minutes, got $($install.TimeoutSeconds)"
    Assert-True ($install.MaxWallSeconds -le 7020 -and $install.MaxWallSeconds -ge 7000) "queue wait must fit inside the backend deadline less margins, got $($install.MaxWallSeconds)"
    $env:WINCMD_SCRIPT_DEADLINE_SECS = 'garbage'
    $global:calls = @()
    $result = Install-WingetApps -AppIds @($vc)
    Assert-True (@($global:calls | Where-Object Verb -eq 'install')[0].MaxWallSeconds -le 1020) 'an unreadable deadline falls back to the general 1200 s backend deadline'

    Write-Output 'Passed: winget installs are bounded per app, never charged for time queued behind the install lock, classify VC++/reboot/already-installed codes and verify unknown outcomes.'
}
finally {
    foreach ($name in $mocked + @('Test-WingetInstallLockHeld', 'Test-ProcessHasInstallerChild')) { Remove-Item -LiteralPath "Function:\$name" -ErrorAction SilentlyContinue }
    Remove-Item Env:\WINCMD_SCRIPT_DEADLINE_SECS -ErrorAction SilentlyContinue
}
