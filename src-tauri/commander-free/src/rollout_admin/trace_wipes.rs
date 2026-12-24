// SPDX-License-Identifier: AGPL-3.0-or-later
// src-tauri/commander-free/src/rollout_admin/trace_wipes.rs
//
// Which backend commands are "trace wipes" for policy `HideTraceWipes`. The screens hide the
// forensic Cleanup categories (`TRACE_WIPE_IDS` in src/panels/cleanup/traceWipePolicy.ts); this
// is the same set seen from the backend, so a call made without the screen is refused too.
// `src/panels/cleanup/traceWipePolicy.parity.contract.test.ts` fails when the two lists drift apart.
//
// Pure: no policy read, no clock. `rollout_admin::require_feature_allowed` makes the decision.

use std::collections::HashMap;

/// Backend (`run_backend_script`) commands that wipe forensic traces. Names are the exact
/// command strings the frontend sends.
pub const TRACE_WIPE_COMMANDS: &[&str] = &[
    "Clear-ShellBags",
    "Clear-USBDeviceHistory",
    "Clear-DnsCache",
    "Clear-ExecutionCache",
    "Clear-PowerShellHistory",
    "Clear-RecentFiles",
    "Clear-Prefetch",
    "Clear-Amcache",
    "Clear-NTUserTraces",
    "Clear-NotepadState",
    "Clear-PCADatabase",
    "Invoke-CrashDumpErase",
    "Clear-SearchIndex",
    "Clear-PrintSpooler",
    "Clear-SRUM",
    "Invoke-SQLiteWALKiller",
    "Clear-RecallDatabase",
    "Clear-WebCache",
    "Clear-ThumbnailCache",
    "Clear-NotificationDatabase",
    "Clear-BranchCache",
    "Clear-EventTranscript",
    "Clear-ActivitiesTimeline",
    "Clear-RdpBitmapCache",
    "Clear-ServicingLogs",
    "Clear-DeviceInstallLogs",
    "Clear-UsageTraceLogs",
    "Clear-DefenderHistory",
    "Clear-WSLData",
    "Clear-DockerDesktopData",
    "Clear-VirtualMachineArtifacts",
    "Clear-DeveloperCaches",
    "Clear-CredentialManager",
    "Clear-NetworkWizardHistory",
    "Clear-WERHistory",
    "Clear-InactiveUserProtectionMetadata",
    "Clear-StickyNotes",
    "Clear-OneDriveMetadata",
    "Clear-SpotlightCache",
    "Clear-FontCache",
    "Clear-LegacyIconCache",
    "Clear-GameCaptures",
    "Clear-PhotosCache",
    "Clear-XboxCache",
    "Clear-CommunicationCaches",
    "Clear-EditorHistory",
    "Clear-GitActivity",
    "Clear-SSHState",
    "Clear-RemoteAccessLogs",
    "Clear-PasswordManagerCaches",
    "Clear-GameLauncherLogs",
    "Clear-AdobeRecent",
    "Clear-OfficeTempFiles",
    "Clear-FirewallLog",
    "Clear-NeighborCache",
    "Clear-NetBIOSCache",
    "Clear-GeolocationCache",
    "Clear-VPNPhonebooks",
    "Clear-ProxyCache",
    "Clear-CloudPlaceholders",
    "Clear-BITSQueue",
    "Clear-CellularHistory",
    "Clear-AppLaunchHistory",
    "Clear-OfficeMru",
    "Clear-EmbeddedWebCache",
    "Clear-P2PUpdateCache",
    "Clear-ReliabilityHistory",
    "Clear-ExplorerSearchHistory",
    "Clear-SearchPersonalizationData",
];

/// Commands that create a recurring trace wipe. Refused when the `CategoryId` is a trace wipe.
const SCHEDULE_COMMANDS: &[&str] = &[
    "Set-AutoEraseSchedule",
    "Set-IndividualAutoEraseSchedule",
    "Set-ManagedAutoEraseSchedule",
    "Set-MultiUserAutoEraseSchedule",
];

/// Cleanup category ids hidden by `HideTraceWipes` (`TRACE_WIPE_IDS`).
pub const TRACE_WIPE_CATEGORY_IDS: &[&str] = &[
    "shellBags", "usbHistory", "dnsCache", "execCache", "psHistory", "recentFiles", "prefetchFiles",
    "amcache", "ntUserTraces", "notepadState", "pcaDatabase", "crashDumps", "searchIndex",
    "printSpooler", "srumData", "walFiles", "recallDb", "webCache", "thumbnailDb",
    "notificationDb", "branchCache", "eventTranscript", "activitiesTimeline", "rdpBitmapCache",
    "servicingLogs", "deviceInstallLogs", "usageTraceLogs", "defenderHistory", "wslData",
    "dockerDesktopData", "virtualMachineArtifacts", "developerCaches", "credentialManager",
    "networkWizardHistory", "werHistory", "inactiveUserProtectionMetadata", "stickyNotes",
    "oneDriveMetadata", "spotlightCache", "fontCache", "legacyIconCache", "gameCaptures",
    "photosCache", "xboxCache", "communicationCaches", "editorHistory", "gitActivity", "sshState",
    "remoteAccessLogs", "passwordManagerCaches", "gameLauncherLogs", "adobeRecent",
    "officeTempFiles", "firewallLog", "neighborCache", "netbiosCache", "geolocationCache",
    "vpnPhonebooks", "proxyCache", "cloudPlaceholders", "bitsQueue", "cellularHistory",
    "appLaunchHistory", "officeMru", "embeddedWebCache", "p2pUpdateCache", "reliabilityHistory",
    "explorerSearchHistory", "searchPersonalization",
];

fn listed(list: &[&str], name: &str) -> bool {
    list.iter().any(|entry| entry.eq_ignore_ascii_case(name))
}

/// Is this backend call a trace wipe, or the creation of a schedule for one?
pub fn is_trace_wipe_call(command: &str, params: &HashMap<String, String>) -> bool {
    if listed(TRACE_WIPE_COMMANDS, command) {
        return true;
    }
    if !listed(SCHEDULE_COMMANDS, command) {
        return false;
    }
    params
        .iter()
        .filter(|(key, _)| key.eq_ignore_ascii_case("CategoryId"))
        .any(|(_, value)| listed(TRACE_WIPE_CATEGORY_IDS, value.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn wipe_commands_match_in_any_case() {
        assert!(is_trace_wipe_call("Clear-ShellBags", &params(&[])));
        assert!(is_trace_wipe_call("clear-shellbags", &params(&[])));
        assert!(is_trace_wipe_call("Invoke-CrashDumpErase", &params(&[])));
    }

    #[test]
    fn ordinary_commands_are_not_wipes() {
        assert!(!is_trace_wipe_call("Get-ShellBags", &params(&[])));
        assert!(!is_trace_wipe_call("Clear-Clipboard", &params(&[])));
        assert!(!is_trace_wipe_call("Clear-RecycleBinMetadata", &params(&[])));
        assert!(!is_trace_wipe_call("Start-PrivacyShield", &params(&[])));
    }

    #[test]
    fn schedules_are_refused_only_for_trace_categories() {
        for command in SCHEDULE_COMMANDS {
            assert!(is_trace_wipe_call(command, &params(&[("CategoryId", "shellBags")])));
            assert!(is_trace_wipe_call(command, &params(&[("categoryid", " dnsCache ")])));
            assert!(!is_trace_wipe_call(command, &params(&[("CategoryId", "clipboard")])));
            assert!(!is_trace_wipe_call(command, &params(&[])));
        }
        assert!(!is_trace_wipe_call("Remove-AutoEraseSchedule", &params(&[("CategoryId", "shellBags")])));
    }

    #[test]
    fn lists_have_no_duplicates() {
        for list in [TRACE_WIPE_COMMANDS, TRACE_WIPE_CATEGORY_IDS] {
            let mut seen = std::collections::BTreeSet::new();
            for entry in list {
                assert!(seen.insert(entry.to_ascii_lowercase()), "duplicate {entry}");
            }
        }
    }
}
