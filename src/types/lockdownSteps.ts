// src/types/lockdownSteps.ts
// ═══════════════════════════════════════════════════════════════════════
// Lockdown step registry — TS mirror of Rust DESTRUCT_STEPS
// ═══════════════════════════════════════════════════════════════════════
//
// Mirrors `src-tauri/commander-free/src/lockdown_steps.rs`. Stable
// IDs and labels MUST stay in sync with the Rust side — they're the
// keys in `privacy.selfDestruct.steps` (settings) and the `label`
// values emitted by Rust's `lockdown-step` Tauri events.
//
// Frontend uses this list to:
//   1. Render the configuration UI in the Privacy panel
//      (LockdownConfigSection) — checkboxes grouped by category.
//   2. Build the operation-overlay row list when the sidebar's
//      Lockdown button fires (RightSidebar.fireSelfDestruct).
//
// If you add a step on the Rust side, add it here too. The cleanup
// Lockdown coverage test guards the high-value trace subset and the
// system-cleaner sentinel; a settings round-trip still silently drops
// unknown keys (forwards-compat), so keep the full catalog aligned.

export type DestructGroup =
  | "systemCleaner"
  | "privacyTraces"
  | "deepDfir"
  | "privacyClean"
  | "appRemoval";

export interface DestructStepDef {
  /** Stable settings key — matches Rust DestructStepDef.id. */
  id: string;
  label: string;
  /** Backend command sent to run_backend_script, or a sentinel:
   *  "__system_cleaner__" / "__app_removal__". */
  command: string;
  group: DestructGroup;
  /** What runs if the user hasn't toggled this setting yet. */
  defaultEnabled: boolean;
}

export const DESTRUCT_STEPS: readonly DestructStepDef[] = [
  // Broad BleachBit sweep can remove application state beyond forensic traces.
  { id: "system_cleaner", label: "System Cleaner", command: "__system_cleaner__", group: "systemCleaner", defaultEnabled: false },

  // Privacy traces
  { id: "dismount_volumes",   label: "Dismount Volumes",      command: "Dismount-AllEncryptionVolumes", group: "privacyTraces", defaultEnabled: false },
  { id: "encryption_keys",    label: "Clear Encryption Keys",  command: "Clear-EncryptionKeys",          group: "privacyTraces", defaultEnabled: false },
  { id: "usb_history",        label: "USB History",           command: "Clear-USBDeviceHistory",        group: "privacyTraces", defaultEnabled: true },
  { id: "dns_cache",          label: "DNS Cache",             command: "Clear-DnsCache",                group: "privacyTraces", defaultEnabled: true },
  { id: "execution_cache",    label: "Execution Cache",       command: "Clear-ExecutionCache",          group: "privacyTraces", defaultEnabled: true },
  { id: "shadow_copies",      label: "Shadow Copies",         command: "Clear-ShadowCopies",            group: "privacyTraces", defaultEnabled: false },
  { id: "rdp_history",        label: "RDP History",           command: "Clear-RDPHistory",              group: "privacyTraces", defaultEnabled: false },
  { id: "rdp_passwords",      label: "RDP Passwords",         command: "Clear-RDPPasswords",            group: "privacyTraces", defaultEnabled: false },
  { id: "srum",               label: "Resource Usage History", command: "Clear-SRUM",                    group: "privacyTraces", defaultEnabled: true },
  { id: "event_logs",         label: "Event Logs",            command: "Clear-EventLogs",               group: "privacyTraces", defaultEnabled: true },
  { id: "ntfs_journals",      label: "NTFS Journals",         command: "Clear-NTFSJournals",            group: "privacyTraces", defaultEnabled: true },
  // Feature 2 — Metadata-zone scrub (paid)
  // Recycle Bin content is user data; require an explicit opt-in before overwriting it.
  // logfile_clear: default OFF — best-effort chkdsk /L resize; defers C: to next boot.
  { id: "recyclebin_overwrite", label: "Recycle Bin overwrite-before-delete", command: "Clear-RecycleBinMetadata", group: "privacyTraces", defaultEnabled: false },
  { id: "logfile_clear",        label: "$LogFile / NTFS journal scrub",       command: "Clear-NTFSLogFile",        group: "privacyTraces", defaultEnabled: false },
  { id: "wifi_profiles",      label: "Wi-Fi Profiles",        command: "Remove-WlanProfile",            group: "privacyTraces", defaultEnabled: false },
  { id: "bluetooth",          label: "Bluetooth",             command: "Clear-BluetoothDevices",        group: "privacyTraces", defaultEnabled: false },
  { id: "network_drives",     label: "Network Drives",        command: "Clear-NetworkDrives",           group: "privacyTraces", defaultEnabled: false },
  { id: "clipboard",          label: "Clipboard",             command: "Clear-Clipboard",               group: "privacyTraces", defaultEnabled: false },
  { id: "remove_schedules",   label: "Auto-clean Schedules",  command: "__remove_schedules__",         group: "privacyTraces", defaultEnabled: false },
  { id: "jump_lists",         label: "Jump Lists",            command: "Clear-JumpLists",               group: "privacyTraces", defaultEnabled: true },
  { id: "recent_files",       label: "Recent Files",          command: "Clear-RecentFiles",             group: "privacyTraces", defaultEnabled: true },
  { id: "powershell_history", label: "Command History",        command: "Clear-PowerShellHistory",                           group: "privacyTraces", defaultEnabled: true },
  // Browser data is its own toggleable step. The System Cleaner step
  // is pinned to skip browsers in the orchestrator (so the two never
  // double-cover) — turn this on to actually erase browser cache /
  // cookies / history / downloads.
  { id: "browser_footprints", label: "Browser Data",          command: "Clear-BrowserFootprints",       group: "privacyTraces", defaultEnabled: false },
  { id: "prefetch",           label: "Prefetch & ReadyBoot",  command: "Clear-Prefetch",                group: "privacyTraces", defaultEnabled: true },
  { id: "shellbags",          label: "ShellBags",             command: "Clear-ShellBags",               group: "privacyTraces", defaultEnabled: true },
  { id: "connectivity_history", label: "Connectivity History",command: "Clear-ConnectivityHistory",     group: "privacyTraces", defaultEnabled: true },
  // Expanded System Cleanup catalogue — opt-in because these can remove app
  // state, saved access settings, or local user content.
  { id: "wsl_data", label: "WSL Data", command: "Clear-WSLData", group: "privacyTraces", defaultEnabled: false },
  { id: "docker_desktop_data", label: "Docker Desktop Data", command: "Clear-DockerDesktopData", group: "privacyTraces", defaultEnabled: false },
  { id: "virtual_machine_artifacts", label: "Virtual Machine Artifacts", command: "Clear-VirtualMachineArtifacts", group: "privacyTraces", defaultEnabled: false },
  { id: "developer_caches", label: "Developer Tool Caches", command: "Clear-DeveloperCaches", group: "privacyTraces", defaultEnabled: false },
  { id: "credential_manager", label: "Saved Credentials", command: "Clear-CredentialManager", group: "privacyTraces", defaultEnabled: false },
  { id: "network_wizard_history", label: "Network Wizard History", command: "Clear-NetworkWizardHistory", group: "privacyTraces", defaultEnabled: false },
  { id: "wer_history", label: "Windows Error Reporting History", command: "Clear-WERHistory", group: "privacyTraces", defaultEnabled: false },
  { id: "inactive_user_protection_metadata", label: "Inactive User Protection Metadata", command: "Clear-InactiveUserProtectionMetadata", group: "privacyTraces", defaultEnabled: false },
  { id: "sticky_notes", label: "Sticky Notes", command: "Clear-StickyNotes", group: "privacyTraces", defaultEnabled: false },
  { id: "onedrive_metadata", label: "OneDrive Sync Metadata", command: "Clear-OneDriveMetadata", group: "privacyTraces", defaultEnabled: false },
  { id: "spotlight_cache", label: "Windows Spotlight Cache", command: "Clear-SpotlightCache", group: "privacyTraces", defaultEnabled: false },
  { id: "font_cache", label: "Font Cache", command: "Clear-FontCache", group: "privacyTraces", defaultEnabled: false },
  { id: "legacy_icon_cache", label: "Legacy Icon Cache", command: "Clear-LegacyIconCache", group: "privacyTraces", defaultEnabled: false },
  { id: "game_captures", label: "Game Captures", command: "Clear-GameCaptures", group: "privacyTraces", defaultEnabled: false },
  { id: "photos_cache", label: "Photos Cache", command: "Clear-PhotosCache", group: "privacyTraces", defaultEnabled: false },
  { id: "xbox_cache", label: "Xbox Cache", command: "Clear-XboxCache", group: "privacyTraces", defaultEnabled: false },
  { id: "communication_caches", label: "Communication App Caches", command: "Clear-CommunicationCaches", group: "privacyTraces", defaultEnabled: false },
  { id: "editor_history", label: "Editor History", command: "Clear-EditorHistory", group: "privacyTraces", defaultEnabled: false },
  { id: "git_activity", label: "Git Activity", command: "Clear-GitActivity", group: "privacyTraces", defaultEnabled: false },
  { id: "ssh_state", label: "SSH State", command: "Clear-SSHState", group: "privacyTraces", defaultEnabled: false },
  { id: "remote_access_logs", label: "Remote Access Logs", command: "Clear-RemoteAccessLogs", group: "privacyTraces", defaultEnabled: false },
  { id: "password_manager_caches", label: "Password Manager Caches", command: "Clear-PasswordManagerCaches", group: "privacyTraces", defaultEnabled: false },
  { id: "game_launcher_logs", label: "Game Launcher Logs", command: "Clear-GameLauncherLogs", group: "privacyTraces", defaultEnabled: false },
  { id: "adobe_recent", label: "Adobe Recent Files", command: "Clear-AdobeRecent", group: "privacyTraces", defaultEnabled: false },
  { id: "office_temp_files", label: "Office Temporary Files", command: "Clear-OfficeTempFiles", group: "privacyTraces", defaultEnabled: false },
  { id: "firewall_log", label: "Firewall Log", command: "Clear-FirewallLog", group: "privacyTraces", defaultEnabled: false },
  { id: "neighbor_cache", label: "Network Neighbor Cache", command: "Clear-NeighborCache", group: "privacyTraces", defaultEnabled: false },
  { id: "netbios_cache", label: "NetBIOS Cache", command: "Clear-NetBIOSCache", group: "privacyTraces", defaultEnabled: false },
  { id: "geolocation_cache", label: "Geolocation Cache", command: "Clear-GeolocationCache", group: "privacyTraces", defaultEnabled: false },
  { id: "vpn_phonebooks", label: "VPN Phonebooks", command: "Clear-VPNPhonebooks", group: "privacyTraces", defaultEnabled: false },
  { id: "proxy_cache", label: "Proxy Cache", command: "Clear-ProxyCache", group: "privacyTraces", defaultEnabled: false },
  { id: "cloud_placeholders", label: "Cloud Sync Placeholders", command: "Clear-CloudPlaceholders", group: "privacyTraces", defaultEnabled: false },
  { id: "bits_queue", label: "BITS Transfer Queue", command: "Clear-BITSQueue", group: "privacyTraces", defaultEnabled: false },
  { id: "cellular_history", label: "Cellular Connection History", command: "Clear-CellularHistory", group: "privacyTraces", defaultEnabled: false },
  // Feature 3: live pagefile zero. Off by default — deferred ClearPageFileAtShutdown
  // (via the ramSpillControl toggle) is the safe path; this step zeroes immediately.
  { id: "pagefile_zero",        label: "Pagefile Zero (live)",  command: "Invoke-PagefileZero",          group: "privacyTraces", defaultEnabled: false },

  // Deep DFIR
  { id: "amcache",       label: "Amcache",          command: "Clear-Amcache",          group: "deepDfir", defaultEnabled: true },
  { id: "ntuser_traces", label: "User Activity Traces", command: "Clear-NTUserTraces",     group: "deepDfir", defaultEnabled: false },
  // TabState files can contain unsaved user text; match Cleanup's default exclusion.
  { id: "notepad_state", label: "Notepad State",    command: "Clear-NotepadState",     group: "deepDfir", defaultEnabled: false },
  { id: "pca_database",  label: "PCA Database",     command: "Clear-PCADatabase",      group: "deepDfir", defaultEnabled: true },
  { id: "windows_old",   label: "Windows.old",      command: "Clear-WindowsOld",       group: "deepDfir", defaultEnabled: false },
  { id: "crash_dumps",   label: "Crash Dumps",      command: "Invoke-CrashDumpErase",   group: "deepDfir", defaultEnabled: false },
  { id: "sqlite_wal",    label: "SQLite WAL Files", command: "Invoke-SQLiteWALKiller", group: "deepDfir", defaultEnabled: false },
  { id: "recall",        label: "Recall Database",  command: "Clear-RecallDatabase",   group: "deepDfir", defaultEnabled: false },
  { id: "search_index",  label: "Search Index",     command: "Clear-SearchIndex",      group: "deepDfir", defaultEnabled: false },
  { id: "print_spooler", label: "Print Spooler",    command: "Clear-PrintSpooler",     group: "deepDfir", defaultEnabled: false },
  { id: "web_cache", label: "Web Cache Database", command: "Clear-WebCache", group: "deepDfir", defaultEnabled: false },
  { id: "thumbnail_cache", label: "Thumbnail & Icon Cache", command: "Clear-ThumbnailCache", group: "deepDfir", defaultEnabled: false },
  { id: "notification_database", label: "Notification History", command: "Clear-NotificationDatabase", group: "deepDfir", defaultEnabled: false },
  { id: "branch_cache", label: "Peer Distribution Cache", command: "Clear-BranchCache", group: "deepDfir", defaultEnabled: false },
  { id: "event_transcript", label: "Diagnostics Timeline", command: "Clear-EventTranscript", group: "deepDfir", defaultEnabled: true },
  { id: "activities_timeline", label: "Timeline Cache", command: "Clear-ActivitiesTimeline", group: "deepDfir", defaultEnabled: true },
  { id: "rdp_bitmap_cache", label: "Remote Session Cache", command: "Clear-RdpBitmapCache", group: "deepDfir", defaultEnabled: false },
  { id: "servicing_logs", label: "Servicing Logs", command: "Clear-ServicingLogs", group: "deepDfir", defaultEnabled: true },
  { id: "device_install_logs", label: "Device Install Logs", command: "Clear-DeviceInstallLogs", group: "deepDfir", defaultEnabled: true },
  { id: "usage_trace_logs", label: "Usage Trace Logs", command: "Clear-UsageTraceLogs", group: "deepDfir", defaultEnabled: true },
  { id: "defender_history", label: "Protection History", command: "Clear-DefenderHistory", group: "deepDfir", defaultEnabled: true },
  { id: "third_party_security_product_logs", label: "Third-Party Security Product Logs", command: "Clear-ThirdPartySecurityProductLogs", group: "deepDfir", defaultEnabled: false },
  { id: "forensic_tool_artifacts", label: "FTK Imager Artifacts", command: "Clear-ForensicToolArtifacts", group: "deepDfir", defaultEnabled: false },
  { id: "windows_policy_auth_caches", label: "Policy & Authentication Caches", command: "Clear-WindowsPolicyAndAuthCaches", group: "deepDfir", defaultEnabled: false },
  { id: "cortana_wsa_logs", label: "Cortana & Android Subsystem Logs", command: "Clear-CortanaAndWsaLogs", group: "deepDfir", defaultEnabled: false },
  { id: "bitlocker_recovery_temp", label: "BitLocker Recovery-Key Temp Files", command: "Clear-BitLockerRecoveryTemp", group: "deepDfir", defaultEnabled: false },
  { id: "trace_application_logs", label: "Hibernation & App Trace Logs", command: "Clear-ApplicationTraceLogs", group: "deepDfir", defaultEnabled: false },
  { id: "trace_system_temp_files", label: "User & System Temp Files", command: "Clear-SystemTempFiles", group: "deepDfir", defaultEnabled: false },
  { id: "trace_all_user_certificates", label: "All Current-User Certificates", command: "Clear-AllUserCertificates", group: "deepDfir", defaultEnabled: false },
  { id: "trace_all_scheduled_tasks", label: "All Scheduled Tasks", command: "Clear-AllScheduledTasks", group: "deepDfir", defaultEnabled: false },
  { id: "trace_all_services", label: "All Windows Services", command: "Clear-AllServices", group: "deepDfir", defaultEnabled: false },
  { id: "trace_all_wireless_profiles", label: "All Wireless Profiles", command: "Clear-AllWirelessProfiles", group: "deepDfir", defaultEnabled: false },
  { id: "trace_all_vpn_connections", label: "Current & Shared VPN Connections", command: "Clear-AllVpnConnections", group: "deepDfir", defaultEnabled: false },
  { id: "trace_all_chrome_extensions", label: "Chrome Extensions in Every Profile", command: "Clear-AllChromeExtensions", group: "deepDfir", defaultEnabled: false },
  { id: "trace_all_crypto_provider_data", label: "All Current-User RSA Provider Data", command: "Clear-AllCryptoProviderData", group: "deepDfir", defaultEnabled: false },
  { id: "trace_windows_update_log", label: "Windows Update Log", command: "Clear-WindowsUpdateLog", group: "deepDfir", defaultEnabled: false },
  { id: "trace_push_notifications", label: "Push Notifications", command: "Clear-PushNotifications", group: "deepDfir", defaultEnabled: false },
  { id: "app_launch_history", label: "App Launch History", command: "Clear-AppLaunchHistory", group: "deepDfir", defaultEnabled: true },
  { id: "office_mru", label: "Office Document History", command: "Clear-OfficeMru", group: "deepDfir", defaultEnabled: true },
  { id: "embedded_web_cache", label: "Embedded Browser Cache", command: "Clear-EmbeddedWebCache", group: "deepDfir", defaultEnabled: false },
  { id: "p2p_update_cache", label: "Update Sharing Cache", command: "Clear-P2PUpdateCache", group: "deepDfir", defaultEnabled: false },
  { id: "reliability_history", label: "Stability History", command: "Clear-ReliabilityHistory", group: "deepDfir", defaultEnabled: true },
  { id: "explorer_search_history", label: "Explorer Search History", command: "Clear-ExplorerSearchHistory", group: "deepDfir", defaultEnabled: true },
  { id: "search_personalization", label: "Search Personalization Data", command: "Clear-SearchPersonalizationData", group: "deepDfir", defaultEnabled: false },

  // Privacy Clean deep erasers (default OFF — slow)
  { id: "unallocated_erase", label: "Free Space Cleanup",      command: "Invoke-UnallocatedSpaceErase", group: "privacyClean", defaultEnabled: false },
  { id: "ssd_trim",         label: "SSD TRIM",               command: "Invoke-SSDTrim",              group: "privacyClean", defaultEnabled: false },
  { id: "virtual_memory",   label: "Virtual Memory Purge",   command: "Invoke-VirtualMemoryPurge",   group: "privacyClean", defaultEnabled: false },
  { id: "configured_folders", label: "Configured Folder Shred", command: "__configured_folders__", group: "privacyClean", defaultEnabled: false },

  // Feature 5 — real crypto-erase (IRREVERSIBLE; default OFF — explicit opt-in required).
  // These steps destroy the encryption master key; the drive is unreadable without a key protector or recovery key.
  // NOT included in any preset. Must be enabled individually in self-destruct settings.
  { id: "bitlocker_erase",         label: "BitLocker Key Erase",      command: "Clear-BitLockerKeyProtectors",  group: "privacyClean", defaultEnabled: false },
  { id: "veracrypt_header_destroy", label: "Encrypted Container Header Destroy",  command: "Destroy-VeraCryptHeader",       group: "privacyClean", defaultEnabled: false },

  // Selective account removal (IRREVERSIBLE; default OFF). Pro securely wipes
  // each selected local account's profile then deletes the account. Usernames
  // come from selfDestruct.usersToRemove; sentinel command keeps the removal
  // command string out of the Free JS bundle (dispatch is by step id in Rust).
  { id: "remove_users", label: "Remove Users & Wipe Data", command: "__remove_users__", group: "privacyClean", defaultEnabled: false },

  // App removal
  { id: "include_app", label: "Uninstall WinCommander", command: "__app_removal__", group: "appRemoval", defaultEnabled: false },
] as const;

export const DESTRUCT_GROUP_LABELS: Record<DestructGroup, string> = {
  systemCleaner: "System Cleaner",
  privacyTraces: "Privacy Traces",
  deepDfir: "Deep Trace",
  privacyClean: "Deep Clean",
  appRemoval: "On Completion",
};

/** Per-step descriptions for the configuration UI. Plain English,
 *  non-jargon where possible — these surface in the SelfDestruct
 *  config section as the secondary line under each row's label, and
 *  are the only place a non-expert can find out what e.g.
 *  "Amcache" actually means without leaving the app. */
export const DESTRUCT_STEP_DESCRIPTIONS: Record<string, string> = {
  // Broad cleanup, intentionally opt-in because its target set includes more than traces.
  system_cleaner: "Broad BleachBit cleanup. It can remove app state and files beyond forensic traces; opt in before running.",

  // Privacy traces
  dismount_volumes:    "Force-unmounts open encrypted volumes and can interrupt access to mounted storage; opt in before running.",
  encryption_keys:     "Dismounts encrypted volumes to evict mounted-volume keys from memory; opt in before running. This is not a crypto-erase.",
  usb_history:         "Connected USB device log (registry + setupapi traces).",
  dns_cache:           "Local DNS resolver cache.",
  execution_cache:     "ShimCache + UserAssist + AppCompat execution traces.",
  shadow_copies:       "Deletes all Volume Shadow Copies and restore points, including previous versions of user files.",
  rdp_history:         "RDP history, cached credentials, and Default.rdp connection files in Documents and OneDrive Documents.",
  rdp_passwords:       "Saved RDP credentials in Windows Credential Manager.",
  srum:                "System Resource Usage Monitor — per-app CPU + network history.",
  event_logs:          "Windows Application + System + Security event logs.",
  ntfs_journals:       "NTFS USN journal — file-change history per drive.",
  recyclebin_overwrite: "Overwrites deleted user files in every Recycle Bin before removing them (best effort on SSDs).",
  logfile_clear:        "Best-effort resize of NTFS $LogFile (redo/undo log) to its minimum via chkdsk /L. The system volume (C:) is deferred to next boot; a live mounted volume cannot be fully zeroed without offline dismount.",
  wifi_profiles:       "Saved Wi-Fi networks and their stored passwords.",
  bluetooth:           "Paired Bluetooth devices and pairing history.",
  network_drives:      "Mapped network shares and recent UNC paths.",
  clipboard:           "Clears the current system clipboard and clipboard history.",
  remove_schedules:    "Remove configured auto-clean scheduled tasks (per-category).",
  jump_lists:          "App jump lists — recent files in taskbar / start menu.",
  recent_files:        "Shell Recent folder (Windows-key + R history, etc.).",
  powershell_history:  "Terminal command history and session logs.",
  browser_footprints:  "Browser cache, cookies, history, and downloaded-files list.",
  prefetch:            "Prefetch execution records (.pf), temporary entries, and ReadyBoot trace logs.",
  shellbags:           "Folder access history stored in the registry.",
  connectivity_history: "General network connectivity traces.",
  pagefile_zero:        "Attempts to zero the active pagefile immediately via a raw volume handle (requires admin + SE_MANAGE_VOLUME_NAME). Best-effort — the safe deferred path is the RAM-Spill Control toggle (ClearPageFileAtShutdown=1).",

  // Deep DFIR
  amcache:        "Amcache.hve — execution timestamps and binary hashes.",
  ntuser_traces:  "Registry activity history, including saved form-fill data.",
  notepad_state:  "Unsaved Notepad tab content + .bin hash files.",
  pca_database:   "Program Compatibility Assistant logs.",
  windows_old:    "Windows.old may contain the previous Windows installation and old user files.",
  crash_dumps:    "Crash dumps, WER reports, Windows Update logs, and related caches; also changes WER policy.",
  sqlite_wal:     "Wipes SQLite WAL/SHM files throughout user AppData; can discard uncheckpointed app data.",
  recall:         "Removes Recall and Connected Devices databases, which can include activity and message previews.",
  search_index:   "Deletes the rebuildable Windows Search index, which can contain indexed user-file content; opt in before clearing.",
  print_spooler:  "Deletes queued print jobs, including rendered copies of documents.",
  web_cache: "Windows/WinINET web history, cookies, and cached responses.",
  thumbnail_cache: "Deletes cached previews of user files; Windows can rebuild them, so opt in before clearing.",
  notification_database: "Action Center notification history, which can include message previews.",
  branch_cache: "Deletes cached network-delivered content; it may need to be downloaded again, so opt in before clearing.",
  event_transcript: "Windows diagnostic activity and telemetry timeline database.",
  activities_timeline: "Per-user Windows Timeline and Activity Feed database.",
  rdp_bitmap_cache: "Deletes rendered screen tiles cached from Remote Desktop sessions; opt in because they can contain visible user content.",
  servicing_logs: "CBS and DISM component-install and update logs.",
  device_install_logs: "PnP and USB device installation history in SetupAPI logs.",
  usage_trace_logs: "SleepStudy, WDI, and WMI ETW usage traces.",
  defender_history: "Microsoft Defender scan, detection, and protection history.",
  third_party_security_product_logs: "McAfee, Symantec Endpoint Protection, CrowdStrike, SentinelOne, and Carbon Black local log files. Security products can recreate these files.",
  forensic_tool_artifacts: "FTK Imager local artifacts. This removes the product's AppData folder, not forensic evidence stored elsewhere.",
  windows_policy_auth_caches: "Local Group Policy and Windows authentication-cache data. It can reset policy-related state and require sign-in again.",
  cortana_wsa_logs: "Log files owned by Cortana and Windows Subsystem for Android packages. The apps can recreate them.",
  bitlocker_recovery_temp: "Temporary local copies of BitLocker recovery-key material. Confirm a safe backup exists before removing them.",
  trace_application_logs: "Hibernation traces plus named Outlook, Docker, WSL, and Xbox/Game Bar log files. It does not remove a Linux distribution, container, or game data.",
  trace_system_temp_files: "Contents of your configured temporary folder and Windows' temporary folder. It skips links to other locations, keeps the folders themselves, and can interrupt installers or apps that are still open.",
  trace_all_user_certificates: "Deletes every certificate and private key in this user's Personal certificate store. It can break certificate sign-in, encrypted mail, VPN access, and code-signing until you restore the required certificates.",
  trace_all_scheduled_tasks: "Unregisters every scheduled task Windows permits. It can disable Windows, update, backup, and application automation until those tasks are recreated or the software is repaired.",
  trace_all_services: "Stops and deletes every Windows service Windows permits. This can leave Windows or installed apps unusable and may require recovery or reinstallation. Use only for an intentional burn-down.",
  trace_all_wireless_profiles: "Deletes every saved Wi-Fi profile and its stored password. You will need to reconnect and enter credentials again.",
  trace_all_vpn_connections: "Deletes both your own and shared Windows VPN connections. You will need to recreate their server and authentication settings before reconnecting.",
  trace_all_chrome_extensions: "Removes extensions from every real Chrome profile while refusing links to other locations. Close Chrome first; installed extension functionality will be disabled.",
  trace_all_crypto_provider_data: "Removes current-user RSA provider state while refusing links to other locations. It can invalidate private-key-backed certificates, sign-in, mail, VPN, and encryption workflows.",
  trace_windows_update_log: "Deletes Windows Update's ReportingEvents log. It does not remove installed updates, but it erases their local event history.",
  trace_push_notifications: "Removes local Windows notification files. Apps can recreate them, but existing notification history will be gone.",
  app_launch_history: "BAM per-user timestamps for launched programs.",
  office_mru: "Office recent-document, recent-location, and trusted-document records.",
  embedded_web_cache: "Removes entire WebView2 data directories used by desktop apps, including persistent app state.",
  p2p_update_cache: "Deletes Windows Update content cached for peer sharing; it may need to be downloaded again, so opt in before clearing.",
  reliability_history: "Reliability Monitor's dated app-install, crash, and stability history.",
  explorer_search_history: "Terms typed into File Explorer search and address fields.",
  search_personalization: "Per-app search tracking and learned inking/typing data.",

  // Privacy Clean deep erasers (slow / destructive)
  unallocated_erase: "Overwrites unused disk space to make deleted files harder to recover. Best effort on SSDs and flash (wear levelling can keep copies); it does not reach backups or shadow copies. May take 30+ minutes on large drives.",
  ssd_trim:         "Optimize-Volume -ReTrim — TRIMs unmapped SSD blocks. Irreversible.",
  virtual_memory:   "Changes hibernation and pagefile settings and schedules virtual-memory data for removal.",
  configured_folders: "Overwrites and deletes every user-selected folder on each lockdown trigger (best effort on SSDs).",

  // Feature 5 — real crypto-erase (IRREVERSIBLE)
  bitlocker_erase:
    "IRREVERSIBLE. Removes ALL BitLocker key protectors from the OS drive (default C:). " +
    "The drive data remains AES-encrypted but is unreadable without a protector. " +
    "WARNING: if any RecoveryPassword or ExternalKey protector was escrowed to AAD or Active Directory " +
    "BEFORE this erase, the volume is still recoverable via that escrow copy. " +
    "Always inspect the 'escrow_warning' field in the result before claiming crypto-erase succeeded.",
  veracrypt_header_destroy:
    "IRREVERSIBLE. Overwrites the first and last 131 072 bytes of the container file with " +
    "cryptographic-RNG data, overwriting the primary header, the embedded backup header and both hidden-volume " +
    "header regions of this container. Rescue-disk or header backups saved elsewhere, and earlier copies of the container, are not affected. " +
    "Requires the container path to be supplied in the step args.",
  remove_users:
    "IRREVERSIBLE. For each account selected above: overwrites the files in its " +
    "user-profile folder once with random bytes (best effort on SSDs; backups, shadow copies and cloud copies are not touched), then deletes the profile and the local " +
    "account. Built-in Windows accounts, the current account, and any account " +
    "currently signed in are always skipped. No accounts selected by default.",

  // App removal
  include_app: "Uninstall the app, permanently delete its data, and remove its system entries.",
};

/** Resolve enabled state for a step given the user's sparse override map. */
export function isStepEnabled(
  def: DestructStepDef,
  steps: Record<string, boolean> | undefined,
): boolean {
  if (!steps) return def.defaultEnabled;
  const v = steps[def.id];
  return v === undefined ? def.defaultEnabled : v;
}
