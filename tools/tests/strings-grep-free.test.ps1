$ErrorActionPreference = 'Stop'
# The Free-binary gate must catch each Pro-only command in any spelling a
# script would use, and must not trip on the Pro command IDs Free forwards.
$gate = Join-Path $PSScriptRoot '../strings-grep-free.ps1'
$list = Join-Path $PSScriptRoot '../pro-only-operations.txt'
$work = Join-Path ([System.IO.Path]::GetTempPath()) ("wc-strings-gate-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null

function Get-GateExit([string]$Content) {
    $file = Join-Path $work ([guid]::NewGuid().ToString('N') + '.bin')
    $bytes = [System.Text.Encoding]::GetEncoding('latin1').GetBytes("`0`0$Content`0`0")
    [System.IO.File]::WriteAllBytes($file, $bytes)
    & pwsh -NoProfile -File $gate -Binary $file -ListFile $list -HardGate *> $null
    return $LASTEXITCODE
}

try {
    $mustFlag = @(
        'vssadmin delete shadows /all /quiet',
        'VSSADMIN.EXE  Delete   Shadows',
        'vssadmin.exe delete shadows',
        'Clear-EventLog -LogName Security',
        'clear-eventlog',
        'x;Clear-EventLog;y',
        'wevtutil cl Security',
        'wevtutil.exe CL System',
        'wevtutil clear-log Application',
        '[System.Diagnostics.Eventing.Reader.EventLogSession]::GlobalSession.ClearLog($name)',
        'fsutil usn deletejournal /d C:',
        'cipher /w:C:\',
        'Set-MpPreference -DisableRealtimeMonitoring $true',
        'Remove-LocalUser -Name x'
    )
    foreach ($sample in $mustFlag) {
        if ((Get-GateExit $sample) -ne 1) { throw "Gate missed: $sample" }
    }

    $mustPass = @(
        'Clear-EventLogs',
        'Clear-ShadowCopies',
        'Remove-LocalUsers',
        'vssadmin list shadows',
        'wevtutil clear',
        'Add-MpPreference -ExclusionPath'
    )
    foreach ($sample in $mustPass) {
        if ((Get-GateExit $sample) -ne 0) { throw "Gate flagged a forwarded name: $sample" }
    }
    Write-Output 'PASS: Pro-only operation gate spellings and forwarded names'
}
finally {
    Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
}
