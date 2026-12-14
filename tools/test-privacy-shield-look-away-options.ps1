$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '..\src-tauri\commander-free\scripts\modules\privacy\privacy_shield.ps1')
$base = 'python --wc-privacy-shield --model-level medium --confidence 0.5 --overlay-opacity 200 --wake-delay-ms 150 --device-wake-multiplier 5 --multi-face-wake-multiplier 5 --buffer-frames 2 --capture-speed 1 --check-gaze --blur-gaze'
$old = Get-PrivacyShieldNativeOptions -CommandLine $base
if ($null -eq $old -or $old.ContainsKey('lookAwayDelaySeconds')) { throw 'An older detector must report the delay as unknown.' }
$updated = Get-PrivacyShieldNativeOptions -CommandLine "$base --look-away-delay-seconds 10"
if ($null -eq $updated -or $updated.lookAwayDelaySeconds -ne 10) { throw 'The detector delay was not read back.' }
$zero = Get-PrivacyShieldNativeOptions -CommandLine "$base --look-away-delay-seconds 0"
if ($null -eq $zero -or $zero.lookAwayDelaySeconds -ne 0) { throw 'An explicit immediate delay was lost.' }
if ($null -ne (Get-PrivacyShieldNativeOptions -CommandLine "$base --look-away-delay-seconds 10 --look-away-delay-seconds 20")) { throw 'Duplicate delay flags must be rejected.' }
if ($null -ne (Get-PrivacyShieldNativeOptions -CommandLine "$base --look-away-delay-seconds invalid")) { throw 'Malformed delay must be rejected.' }
$noChecks = $base -replace ' --check-gaze', ''
if (-not (Get-PrivacyShieldNativeOptions -CommandLine $noChecks).checkGaze) { throw 'Legacy no-option launch must report its default gaze detector.' }
if ((Get-PrivacyShieldNativeOptions -CommandLine "$noChecks --detector-options-explicit").checkGaze) { throw 'Explicitly disabled gaze must remain disabled in readback.' }
if ($null -ne (Get-PrivacyShieldNativeOptions -CommandLine "$noChecks --detector-options-explicit --detector-options-explicit")) { throw 'Duplicate detector options marker must be rejected.' }
# Local look-away sensitivity flags are launch-only. Get-PrivacyShieldNativeOptions feeds the closed,
# deny-unknown-fields Fleet ShieldNativeOptions contract, so it must neither report nor trip over them.
$sens = "$base --look-away-delay-seconds 2 --yaw-blur-ratio 0.18 --yaw-blackout-ratio 0.46 --escalate-blackout-seconds 10 --away-grace-seconds 5 --edge-margin 0.01 --degenerate-grace-frames 6 --full-turn-grace-seconds 8 --yaw-hysteresis 0.2 --presence-only"
$withSens = Get-PrivacyShieldNativeOptions -CommandLine $sens
if ($null -eq $withSens) { throw 'Sensitivity flags must not make the native options unreadable.' }
$expectedKeys = (Get-PrivacyShieldNativeOptions -CommandLine "$base --look-away-delay-seconds 2").Keys | Sort-Object
$actualKeys = $withSens.Keys | Sort-Object
if (($expectedKeys -join ',') -ne ($actualKeys -join ',')) { throw "Sensitivity flags leaked into the native options: $($actualKeys -join ',')" }
if ($withSens.lookAwayDelaySeconds -ne 2) { throw 'The delay must still be read back alongside sensitivity flags.' }
foreach ($flag in '--yaw-blur-ratio', '--yaw-blackout-ratio', '--escalate-blackout-seconds', '--away-grace-seconds', '--edge-margin', '--degenerate-grace-frames', '--full-turn-grace-seconds', '--yaw-hysteresis', '--presence-only') {
    if (" $flag 1" -match '(?:^|\s)--blur-(?:gaze|faces|phone)(?:\s|$)') { throw "$flag must not look like a blur-mode flag to Get-PrivacyShieldStatus." }
}
$startParams = (Get-Command Start-PrivacyShield).Parameters
foreach ($name in 'YawBlurRatio', 'YawBlackoutRatio', 'EscalateBlackoutSeconds', 'AwayGraceSeconds', 'EdgeMargin', 'DegenerateGraceFrames', 'FullTurnGraceSeconds', 'YawHysteresis', 'PresenceOnly') {
    if (-not $startParams.ContainsKey($name)) { throw "Start-PrivacyShield is missing -$name." }
}
# Omitted sensitivity parameters must not be forwarded (older callers and Fleet starts keep the strict defaults).
$source = Get-Content -LiteralPath (Join-Path $PSScriptRoot '..\src-tauri\commander-free\scripts\modules\privacy\privacy_shield.ps1') -Raw
if (-not $source.Contains('$PSBoundParameters.ContainsKey($sensitivity[0])')) { throw 'Sensitivity flags must be forwarded only when supplied.' }
Write-Host 'Privacy Shield look-away native-option checks passed.'
