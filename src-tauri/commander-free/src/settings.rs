// src-tauri/src/settings.rs
//
// Unified Settings Manager for WinCommander
// ──────────────────────────────────────────
// The Rust settings aggregate is the source of truth for desired system state.
// Machine policy is encrypted in ProgramData; user intent is encrypted in the
// current profile's LocalAppData overlay.
// Windows Registry is the enforcement layer (applied state).
// This module handles read/write/migrate/diff for the admin architecture.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Mutex;
use uuid::Uuid;

// ═══════════════════════════════════════════════════════════════════════
// SCHEMA — Version 1
// ═══════════════════════════════════════════════════════════════════════

pub const SETTINGS_VERSION: u32 = 2;

// Productivity, Saved Sites (`server-apps`), Flows and Dev Tools (`dev`) start
// hidden on every install, persona and density; the user reveals them from
// Secret Settings. Must equal DEFAULT_ALWAYS_PANELS in
// src/lib/visibilityDefaults.ts (a bun test compares the two). Clearing this
// list in 3.6.0 is what exposed these panels.
pub(crate) const DEFAULT_PERMANENTLY_HIDDEN_PANELS: &[&str] = &["productivity", "server-apps", "flows", "dev"];
// What each revision re-hid once, in profiles saved under an older revision.
// Revision 1 re-hid the three panels 3.6.0 exposed; revision 2 adds Dev Tools,
// which joined the default after revision 1. A profile below a revision gets
// that revision's panels added to its saved list; a list saved at or above it
// is left as the user has it.
const HIDDEN_PANEL_REVISIONS: &[(u32, &[&str])] = &[
    (1, &["productivity", "server-apps", "flows"]),
    (2, &["dev"]),
];
// Bump (and add a row to HIDDEN_PANEL_REVISIONS) only to re-hide panels in
// profiles saved under an older default; an explicit reveal made after that is
// kept.
const HIDDEN_PANEL_DEFAULTS_REVISION: u32 = 2;
const DEFAULT_HIDDEN_SIDEBAR_ACTIONS: &[&str] = &["ai-advisor"];
const USER_SETTINGS_FILENAME: &str = "user-settings.dat";
const USER_SETTINGS_MAX_PLAINTEXT_BYTES: usize = 1_048_576;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum SettingsScope {
    Machine,
    User,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    #[default]
    Stable,
    Beta,
}

#[path = "settings_scope.rs"]
mod settings_scope;

#[path = "settings_legacy_migration.rs"]
mod legacy_migration;
#[path = "personal_settings.rs"]
mod personal_settings;
#[path = "settings_startup_scope.rs"]
mod startup_scope;
#[path = "shield_capture_preferences.rs"]
pub(crate) mod capture_preferences;

pub(crate) fn personal_settings_automation_available() -> bool {
    personal_settings::automation_available()
}

const ROOT_SETTINGS_SCOPE_TABLE: &[(&str, SettingsScope)] = &[
    ("settingsVersion", SettingsScope::Machine),
    ("appVersion", SettingsScope::Machine),
    ("deviceId", SettingsScope::Machine),
    ("createdAt", SettingsScope::Machine),
    ("lastSeenAt", SettingsScope::User),
    ("policy", SettingsScope::Machine),
];
// ── Device Identifiers ───────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct GpuDetection {
    pub gpu_found: bool,
    pub gpu_name: Option<String>,
    pub driver_version: Option<String>,
    pub vram_mb: Option<i64>,
    pub compute_capability: Option<String>,
    pub cuda_found: bool,
    pub cuda_path: Option<String>,
    pub last_checked_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DeviceIdentifiers {
    pub cpu: Option<String>,
    pub ram_gb: Option<f32>,
    pub gpu: Option<String>,
    #[serde(default, deserialize_with = "de_list_lenient")]
    pub disks: Vec<DiskInfo>,
    #[serde(default, deserialize_with = "de_string_list_lenient")]
    pub mac_addresses: Vec<String>,
    pub serial_number: Option<String>,
    pub bios_version: Option<String>,
    pub os_build: Option<String>,
    pub domain: Option<String>,
    pub time_zone: Option<String>,
    pub system_locale: Option<String>,
    #[serde(default, deserialize_with = "de_list_lenient")]
    pub users: Vec<UserInfo>,
    pub runtimes: Option<String>,
    pub windows_activated: Option<bool>,
    #[serde(default, deserialize_with = "de_list_lenient")]
    pub bitlocker_status: Vec<BitLockerStatus>,
    pub last_update_at: Option<String>,
    pub pending_updates_count: Option<u32>,
    // ── Display / UI fields (seeded from startup probe, shown on Dashboard) ──
    /// Hostname shown in the SystemStatusCard header.
    #[serde(default)]
    pub hostname: Option<String>,
    /// Full OS name e.g. "Windows 11 Pro 24H2".
    #[serde(default)]
    pub os_name: Option<String>,
    /// Display version e.g. "24H2".
    #[serde(default)]
    pub os_version: Option<String>,
    /// "Laptop" | "Desktop" | "Unknown".
    #[serde(default)]
    pub device_type: Option<String>,
    /// Human-readable total RAM string e.g. "16 GB".
    #[serde(default)]
    pub ram: Option<String>,
    /// Whether the process is running as admin.
    #[serde(default)]
    pub is_admin: Option<bool>,
    /// NVIDIA GPU + CUDA detection result — populated by hardware probe.
    #[serde(default)]
    pub gpu_detection: Option<GpuDetection>,
}

// Probe-fed: WMI can return null (a disk with no Model), and one bad field
// would fail every probe write, so strings and missing fields are lenient.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct DiskInfo {
    #[serde(deserialize_with = "de_string_lenient")]
    pub model: String,
    pub size_gb: f32,
    #[serde(deserialize_with = "de_string_lenient")]
    pub disk_type: String, // SSD/HDD/Unknown
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct UserInfo {
    #[serde(deserialize_with = "de_string_lenient")]
    pub username: String,
    pub enabled: bool,
    pub is_admin: bool,
    pub last_logon: Option<String>,
    #[serde(deserialize_with = "de_string_lenient")]
    pub sid: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct BitLockerStatus {
    #[serde(deserialize_with = "de_string_lenient")]
    pub drive: String,
    pub encrypted: bool,
    #[serde(deserialize_with = "de_string_lenient")]
    pub status: String, // On/Off
}

// ═══════════════════════════════════════════════════════════════════════
// SYSTEM STATE — Container for all toggle-able system settings
// ═══════════════════════════════════════════════════════════════════════

/// Groups all system-level settings that have an ideal/current duality.
/// `ideal` = what the admin/user wants the system to be.
/// `current` = what the system actually reports (auto-probed).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SystemState {
    #[serde(default)]
    pub argus: ArgusSettings,
    #[serde(default)]
    pub device: DeviceIdentifiers,
    #[serde(default)]
    pub privacy: PrivacySettings,
    #[serde(default)]
    pub tweaks: TweakSettings,
    #[serde(default)]
    pub network: NetworkSettings,
    #[serde(default)]
    pub identity: IdentitySettings,
    #[serde(default)]
    pub apps: AppManagementSettings,
    #[serde(default)]
    pub productivity: ProductivitySettings,
    #[serde(default)]
    pub server_apps: ServerAppsSettings,
    /// Security diagnostics — driver-health / Device-Manager check (#6).
    #[serde(default)]
    pub security: SecuritySettings,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ArgusSettings {
    pub dlp: ArgusDlpSettings,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ArgusDlpSettings {
    pub enabled: bool,
    pub running: bool,
}

// ── Security diagnostics ─────────────────────────────────────────────

/// #6: driver-health / Device-Manager check. Persistence layer; runtime
/// authority lives in commander-pro/src/driver_health.rs.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct SecuritySettings {
    pub drivers: DriverHealthSettings,
    /// When a signed Fleet policy enables this, every device-side alert is
    /// forwarded through the existing authenticated Fleet queues. The value
    /// lives in `ideal.security` so it survives the config-epoch
    /// serialize/merge/deserialize cycle; it is deliberately not a virtual UI
    /// setting.
    #[serde(default)]
    pub require_all_device_alerts_in_fleet: bool,
    /// Device-scoped Fleet reporting policy for the reusable resource-alert
    /// sampler. `None` leaves the local preference in control; `Some(true)`
    /// is a signed Fleet requirement and is paired for CPU/RAM and network
    /// upload/download so the visible policy matches runtime behavior.
    #[serde(default)]
    pub metric_alert_reporting: FleetMetricAlertReporting,
    /// Device-scoped, signed Fleet reporting choices for monitor alerts that
    /// do not have their own persisted `reportToFleet` preference. Each value
    /// is a coarse Boolean only; alert payloads remain content-free.
    #[serde(default)]
    pub monitor_alert_reporting: FleetMonitorAlertReporting,
}

/// Fleet-owned reporting gates for monitor events whose local detector has no
/// independent reporting preference. `None` preserves the local default on
/// older policies. The field names are the signed Fleet contract; payload
/// content remains bounded by the respective monitor/reporting implementation.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct FleetMonitorAlertReporting {
    pub remote_access: Option<bool>,
    pub driver_health: Option<bool>,
    pub network_honeypot: Option<bool>,
    pub print: Option<bool>,
    pub usb: Option<bool>,
    pub dlp: Option<bool>,
    pub tamper: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct FleetMetricAlertReporting {
    pub system_report_to_fleet: Option<bool>,
    pub network_report_to_fleet: Option<bool>,
    /// Fleet-owned evaluation policy. `None` preserves the device user's
    /// local alert thresholds and timing; a present value is a signed,
    /// bounded policy applied atomically to all four metric evaluators.
    #[serde(default)]
    pub policy: Option<FleetMetricAlertPolicy>,
}

/// Typed, privacy-minimized policy for local CPU/RAM/network alerts. These
/// are numbers and durations only: no process, window, URL, file, or payload
/// content is ever carried in policy or alert reporting.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetMetricAlertPolicy {
    pub evaluation_interval_secs: u32,
    pub sustained_secs: u32,
    pub cooldown_secs: u32,
    pub reset_pct: u8,
    pub cpu_threshold_pct: f64,
    pub ram_threshold_pct: f64,
    pub upload_threshold_mb_s: f64,
    pub download_threshold_mb_s: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct DriverHealthSettings {
    /// Opt-in periodic re-scan that toasts NEW critical problem devices.
    pub watch_enabled: bool,
    /// Poll cadence in seconds. 0 → treat as default 60 at use site; Pro
    /// clamps to [30, 3600].
    pub watch_interval_secs: u64,
    /// Run one scan on app launch (independent of watch_enabled). The TS
    /// layer owns the live default (true); Rust default derives false.
    pub scan_on_startup: bool,
}

/// Root settings schema v2. Splits system state into ideal/current pairs.
/// - `ideal`: what the admin/user wants (set by toggles, admin push, wizard)
/// - `current`: what the OS actually reports (auto-probed from registry)
///
/// Accept a string, number, bool, or null and coerce it to a String.
/// Defends against settings files where a field that should be a string was
/// written as another scalar (e.g. an older settings-bridge wrote `lastSeenAt`
/// as an integer epoch). Without this, one mistyped field made the entire
/// `read_settings` deserialize fail and bricked the whole app (blank UI / spin).
fn de_string_lenient<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize as _;
    let v = serde_json::Value::deserialize(deserializer)?;
    Ok(match v {
        serde_json::Value::String(s) => s,
        serde_json::Value::Null => String::new(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        other => other.to_string(),
    })
}

/// PowerShell unrolls a one-item pipeline into a scalar, so probes have sent a
/// lone MAC (or a tunnel adapter's empty MAC) as a string. A strict Vec made
/// every probe-carrying settings write fail; accept any shape and keep only
/// non-empty strings.
fn de_string_list_lenient<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::Deserialize as _;
    let values = match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::Array(values) => values,
        single => vec![single],
    };
    Ok(values
        .into_iter()
        .filter_map(|value| match value {
            serde_json::Value::String(text) if !text.trim().is_empty() => Some(text),
            _ => None,
        })
        .collect())
}

/// Same PowerShell unrolling for probe-fed object lists: accept a lone object
/// or null, and drop an entry that still cannot be read rather than failing
/// the whole settings write.
fn de_list_lenient<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    use serde::Deserialize as _;
    let values = match serde_json::Value::deserialize(deserializer)? {
        serde_json::Value::Array(values) => values,
        serde_json::Value::Null => Vec::new(),
        single => vec![single],
    };
    Ok(values
        .into_iter()
        .filter_map(|value| serde_json::from_value(value).ok())
        .collect())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    // Native full-object writers must prove which committed snapshot they edited.
    #[serde(skip)]
    snapshot_revision: Option<Uuid>,
    // ── Meta ──
    pub settings_version: u32,
    pub app_version: String,
    pub device_id: String,
    #[serde(default, deserialize_with = "de_string_lenient")]
    pub last_seen_at: String,
    #[serde(default, deserialize_with = "de_string_lenient")]
    pub created_at: String,

    // ── App Preferences (not system state — stays at root) ──
    #[serde(default)]
    pub app: AppPreferences,

    // ── Ideal State: what admin/user wants ──
    #[serde(default)]
    pub ideal: SystemState,

    // ── Current State: what the system actually is ──
    #[serde(default)]
    pub current: SystemState,

    // ── Admin Policy ──
    #[serde(default)]
    pub policy: PolicySettings,
}

// ── App Preferences ──────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RdpNode {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub hostname: String,
    #[serde(default)]
    pub username: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppPreferences {
    /// Independent user preference; never overwritten by a Fleet Shield epoch.
    #[serde(default)]
    pub local_privacy_shield_look_away_delay_seconds: Option<u32>,
    /// Local look-away sensitivity profile; supersedes the legacy delay above and
    /// is never touched by a Fleet epoch. Absent means Balanced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_privacy_shield_sensitivity: Option<crate::shield_sensitivity::LocalShieldSensitivity>,
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default)]
    pub first_run_complete: bool,
    /// Whether the mandatory first-run spotlight tour has been completed.
    /// Separate from `first_run_complete`: this gates whether the auto-started
    /// tour can be dismissed early (see GuideHost.tsx) — false only for the
    /// very first tour run after a fresh install.
    #[serde(default)]
    pub has_seen_mandatory_tour: bool,
    /// Whether WinCommander updates ITSELF automatically (background download +
    /// "Restart now" prompt driven by the scheduler in `updater.rs`). Defaults
    /// to `true`; chosen once in the first-run wizard. NOT the winget
    /// installed-apps policy — that is `ideal.apps.auto_update`.
    #[serde(default = "default_true")]
    pub auto_update: bool,
    /// One channel for the machine-wide installation and its Pro sidecar.
    #[serde(default)]
    pub update_channel: UpdateChannel,
    #[serde(default)]
    pub start_minimized: bool,
    // Machine-wide sign-in presentation. Personal overlays cannot override it.
    // The legacy start_minimized field was unused and persisted false; do not
    // reinterpret it as consent to reveal existing installations at sign-in.
    #[serde(default = "default_true")]
    pub start_silently_at_sign_in: bool,
    #[serde(default)]
    pub context_menu_enabled: bool,
    #[serde(default)]
    pub scrub_context_menu_enabled: bool,
    #[serde(default)]
    pub safe_copy_context_menu_enabled: bool,
    /// Show Safe Copy progress and completion in the WinCommander alert window.
    /// Existing installations default on so the scrub duration is visible.
    #[serde(default = "default_true")]
    pub safe_copy_notifications_enabled: bool,
    #[serde(default)]
    pub sidebar_collapsed: bool,
    /// Categories the current Windows user has excluded from Cleanup's
    /// bulk-clear action. Persisted with the rest of per-user app settings.
    #[serde(default = "default_bulk_clear_excludes")]
    pub bulk_clear_excludes: Vec<String>,
    /// Deprecated compatibility field. Superseded by `bulk_clear_excludes`.
    #[serde(default)]
    pub cleanup_excludes_customized: bool,
    #[serde(default = "default_last_panel")]
    pub last_panel: String,
    #[serde(default = "default_dashboard_view_mode")]
    pub dashboard_view_mode: String,
    /// Dashboard right-column cards currently expanded ("system" / "storage" /
    /// "network"), in the order they were opened (oldest first). At most two
    /// are open at once; opening a third evicts the oldest. Empty = use the
    /// frontend default. Mirrors AppPreferences.dashboardOpenCards.
    #[serde(default)]
    pub dashboard_open_cards: Vec<String>,
    /// Dashboard scan finding IDs the user chose to ignore. These stay hidden
    /// until the user restores ignored findings from the Needs Attention card.
    #[serde(default)]
    pub ignored_finding_ids: Vec<String>,
    /// Bell-popover score category keys the user dismissed from the compact
    /// "needs attention" summary. Separate from per-finding ignores above.
    #[serde(default)]
    pub dismissed_needs_attention_ids: Vec<String>,
    /// User experience level — controls which features are visible (simple/standard/advanced)
    #[serde(default = "default_experience_level")]
    pub experience_level: String,
    /// Redesign persona density. Optional so existing users keep migrating
    /// from experience_level until the frontend writes the new field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub density: Option<String>,
    /// Redesign capability bundles selected by need, not skill level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Vec<String>>,
    /// Threat-model persona axis ("casual" | "secure"), chosen at first-run or
    /// in Settings. None = unset (new install pre-first-run, or an upgrade from
    /// before this field existed) — the frontend's `getPersona()` resolves that
    /// to "casual" without changing the separately persisted module map.
    /// Orthogonal to `density`/`capabilities` above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona: Option<String>,
    /// Whether Privacy Clean features are shown
    #[serde(default)]
    pub privacy_clean_enabled: bool,
    /// Panic hotkey that triggers immediate lockdown (e.g. "Ctrl+Shift+Q")
    #[serde(default = "default_panic_hotkey")]
    pub panic_hotkey: String,
    /// Seconds the sidebar Lockdown button counts down before firing (3–86400).
    /// Read by the frontend and trusted lockdown gate; the field must exist so
    /// patch_settings_cmd's serialize→merge→
    /// deserialize round-trip silently drops it (same bug as ramdisk_autostart).
    #[serde(default = "default_lockdown_timer_sec")]
    pub lockdown_timer_sec: u32,
    #[serde(default)]
    pub rdp_nodes: Vec<RdpNode>,
    #[serde(default)]
    pub selected_rdp_node_id: Option<String>,
    #[serde(default)]
    pub notifications: NotificationSettings,
    #[serde(default)]
    pub vault: VaultSettings,
    #[serde(default)]
    pub first_run: FirstRunSettings,
    #[serde(default)]
    pub shortcuts: std::collections::HashMap<String, String>,
    /// Rules saved by the retired built-in flow engine, kept as opaque JSON so
    /// existing settings files round-trip unchanged. Only the `contingency`
    /// entry is still honoured (see `contingency_key`); otherwise just the
    /// startup notice, the reset path and the secret split touch this.
    #[serde(default)]
    pub flows: Vec<serde_json::Value>,
    /// Pro-engine rule store (raw JSON — the flow_core::Rule wire shape).
    /// The Free side treats these as opaque JSON and forwards them to Pro.
    #[serde(default, rename = "proFlows")]
    pub pro_flows: Vec<serde_json::Value>,
    #[serde(default)]
    pub contingency: crate::contingency_settings::ContingencySettings,
    /// Module enable/disable map — controls which features run at all.
    /// Missing keys default to false (disabled). Keys: privacy, privacyShield,
    /// cleanup, network, tweaks, apps, vault, mesh, productivity, serverApps,
    /// searchFiles, flows.
    #[serde(default)]
    pub modules: std::collections::HashMap<String, bool>,
    /// Ed25519 signing seed (32 bytes, base64) used to sign exported flow
    /// bundles. Lazily generated on first export and never rotated — the
    /// public key acts as a stable "this is my machine" identifier for
    /// flow bundles. Will be replaced by the shared device key once
    /// `evidence.vault` ships (migration is one-way: keep this seed,
    /// import it as the vault seed). Hidden from the settings UI.
    #[serde(default)]
    pub flow_signing_seed_b64: Option<String>,
    /// Dead-man's-switch config: inactivity timer that fires a designated
    /// flow when WinCommander hasn't seen the operator for N days.
    /// Optional so existing settings.json files load cleanly with no
    /// switch configured. See `dead_mans_switch.rs` for semantics.
    #[serde(default)]
    pub dead_mans_switch: Option<crate::dead_mans_switch::DeadMansSwitchConfig>,
    /// Sidebar keyword that reveals sidebar-lock panels (default: "unlock").
    #[serde(default)]
    pub unlock_keyword: Option<String>,
    /// Sidebar keyword that re-hides sidebar-lock panels (default: "lock").
    #[serde(default)]
    pub lock_keyword: Option<String>,
    /// Panel IDs hidden until the unlock keyword is typed. When None, the
    /// frontend defaults to an empty list — all panels visible. Only intelligence
    /// and system-identity have their own separate session-only triggers.
    #[serde(default)]
    pub locked_panel_ids: Option<Vec<String>>,
    /// Whether activity logging to %LOCALAPPDATA%\WinCommander\logs\ is enabled.
    /// Defaults to true (None = enabled). Logs rotate daily; files older than
    /// 7 days are purged automatically on each log write.
    #[serde(default)]
    pub logging_enabled: Option<bool>,
    /// AI Security Advisor settings (spec 13 / #10).
    #[serde(default)]
    pub advisor: AdvisorSettings,
    /// Internet kill switch — when true, WinCommander-KillSwitch firewall
    /// rules block ALL traffic (in + out). Persisted so the Dashboard
    /// reflects the engaged state on reload. Runtime authority is the
    /// firewall rule itself (see internet_kill_switch.rs).
    #[serde(default)]
    pub internet_kill_switch: bool,
    /// Developer option: when true, the self-update scheduler (updater.rs)
    /// skips all checks and suppresses every `updater://state` event — no
    /// banner, no background download, no restart prompt. Default false.
    #[serde(default)]
    pub disable_updates: bool,
    /// Per-Windows-user opt-in for the next Dashboard Fix All.  This merely
    /// requests the machine-wide execution path; it never becomes a shared
    /// policy itself, so another profile retains its own default-off choice.
    #[serde(default)]
    pub apply_fix_all_machine_wide: bool,
    /// Per-Windows-user opt-in for automatic Dashboard Fix All.  It is kept
    /// separate from auto-heal: this applies only safe recommendations found
    /// by the dashboard, while user-selected drift remains manual.
    #[serde(default)]
    pub auto_fix_all: bool,
    /// Low Performance Mode: "auto" (default), "on" or "off". Disables UI
    /// animations AND the periodic active-panel polling — the latter being the
    /// expensive half, since every refresh spawns a cold powershell.exe
    /// (`build_powershell_command`, no runspace reuse) and a multi-user server
    /// pays that once per logged-in session.
    ///
    /// Resolved in the frontend (src/lib/lowPerformance.ts); Rust does not read
    /// it, but the field MUST exist here regardless — `patch_settings` merges the
    /// incoming JSON then deserializes into AppSettings, and serde silently drops
    /// any key without a matching field, so a frontend-only setting appears to
    /// save and then vanishes on the next round-trip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub low_performance_mode: Option<String>,
    /// Reusable per-metric alert configuration (paid). One entry per monitored
    /// metric (CPU %, upload MB/s, download MB/s); each shares the same
    /// hysteresis/sustained suppressors. Persistence layer; the runtime
    /// authority is `net_traffic_alert::CONFIG`, seeded from this at startup and
    /// updated by `metric_alerts_set_config`.
    #[serde(default)]
    pub metric_alerts: MetricAlertsSettings,
    /// Decoy mode (paid): rebrand the app under a custom name. Applied to the
    /// window title + tray tooltip by decoy_mode.rs; the frontend mirrors it
    /// into the in-app title bar. Default disabled.
    #[serde(default)]
    pub decoy_mode: DecoyModeSettings,
    /// Hide the notification bell icon and suppress all popup toasts.
    /// Pure UI concealment — free tier. Persisted here so it survives restarts.
    #[serde(default)]
    pub hide_notification_bell: bool,
    /// Suppress the floating desktop-alert window (the external Tauri notification
    /// overlay that appears outside the main app window). Does NOT affect the
    /// in-app bell or Sonner toasts — only the floating overlay window.
    #[serde(default)]
    pub disable_native_notifications: bool,
    /// Sidebar quick-action keys the user has hidden from the right action bar.
    /// Hidden actions remain reachable from their own panels.
    #[serde(default)]
    pub hidden_sidebar_actions: Vec<String>,
    /// Advisor is hidden until explicitly enabled in Secret Settings.
    #[serde(default)]
    pub show_advisor_action: bool,
    /// When true, notifications are also suppressed while panels are locked
    /// (Borrowed-PC mode active). Requires hideNotificationBell=false to take
    /// effect independently.
    #[serde(default)]
    pub mute_notifications_when_locked: bool,
    /// Panel IDs hidden permanently (regardless of Borrowed-PC mode state).
    /// Distinct from lockedPanelIds which only hide while Borrowed-PC is active.
    /// Option so the frontend can tell "never configured" (→ apply defaults)
    /// apart from "explicitly empty".
    #[serde(default)]
    pub permanently_hidden_panels: Option<Vec<String>>,
    /// The HIDDEN_PANEL_DEFAULTS_REVISION this profile's hidden-panel list has
    /// been reconciled with. Absent (0) in profiles saved by 3.6.9 and earlier.
    #[serde(default)]
    pub hidden_panel_defaults_revision: u32,
    /// When true, the PURGING SYSTEM operation overlay is suppressed during
    /// lockdown. The cascade fires silently via invoke without step progress shown.
    #[serde(default)]
    pub hide_destruction_sequence: bool,
    /// Hides the in-app guide trigger and suppresses automatic/manual tours.
    /// Borrowed-only hiding is represented by the "tour" borrowed-hidden key.
    #[serde(default)]
    pub hide_tour: bool,
    /// Non-panel surface keys hidden only while Borrowed Mode is active.
    /// Recognised keys: "notif-bell", "risk-matrix", "more-products", "tour",
    /// "license-panel", "sidebar-preferences", "action:dismount", "action:delete",
    /// "action:scrubMeta", "action:lockdown".
    /// Option so the frontend can apply defaults when never configured.
    #[serde(default)]
    pub borrowed_hidden: Option<Vec<String>>,
    /// "Lock panel on close" (Secret Setting). When the resolved value is true
    /// AND a calculator PIN is armed, closing the window shows the calculator
    /// only (today's behavior). When false, closing hides to the tray instead
    /// (the next reveal is Borrowed-locked when locked panels are configured,
    /// via persisted lockedPanelIds). Default (None) resolves to: true if a
    /// real calculator PIN is armed, else false. Owner: PIN-aware default; the
    /// toggle is honored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock_panel_on_close: Option<bool>,
    /// File-content search (full-text index) configuration — Free tier.
    /// Serializes as `fileSearch` via the struct-level camelCase rename.
    #[serde(default)]
    pub file_search: FileSearchSettings,
    /// Fleet agent onboarding (paid). Mirrors FleetSettings in settings.ts.
    /// Persisted here so the agent survives Pro restarts without re-entering the URL.
    #[serde(default)]
    pub fleet: FleetSettings,
    /// When true, the License quick-panel in the sidebar footer is hidden
    /// everywhere (the "Always" choice in the Borrowed Mode visibility table).
    /// "When borrowed" hiding is handled by the "license-panel" key in
    /// `borrowed_hidden`; this is the standalone always-hide flag. Default false.
    #[serde(default)]
    pub hide_license_panel: bool,
    /// When true, the compact Interface and Persona controls in the sidebar
    /// footer are hidden everywhere. Borrowed-only uses "sidebar-preferences".
    #[serde(default)]
    pub hide_sidebar_preferences: bool,
    /// When true, drift between ideal.* and current.* (detected post-probe) is
    /// silently re-applied without user action. Defaults to true — most users
    /// want Commander to keep their chosen settings even after Windows updates
    /// reset them. The user can disable this in Identity settings.
    #[serde(default = "default_true")]
    pub auto_heal: bool,
    /// Whether the user has dismissed the Pro install/upgrade prompt. Stays
    /// false until the user explicitly dismisses it; resets to false when a
    /// new Pro version becomes available (handled by the frontend).
    #[serde(default)]
    pub pro_install_prompt_dismissed: bool,
    /// Version key (e.g. "free:3.0.10" or "pro:3.0.10") of the last update the
    /// combined UpdateFlowDialog auto-opened for at startup. Lets the frontend
    /// tell "already announced this exact version" apart from "a new version
    /// showed up" so a still-pending update doesn't re-announce itself on
    /// every tray/window reveal or relaunch. Mirrors
    /// AppPreferences.lastAnnouncedUpdateVersion in src/types/settings.ts.
    #[serde(default)]
    pub last_announced_update_version: Option<String>,
    /// Whether the Private Mesh "How it works" first-visit explainer has been
    /// shown. Persisted here (not the WebView's localStorage) so it survives
    /// app updates and never re-triggers after an upgrade.
    #[serde(default)]
    pub mesh_how_it_works_seen: bool,
    /// UI-only: the welcome spotlight tour is queued to run. Set by the
    /// first-run wizard on finish/dismiss; cleared by GuideHost once it has
    /// launched the tour. Pure orchestration flag — no backend behavior.
    #[serde(default)]
    pub welcome_tour_pending: bool,
    /// UI-only: the welcome spotlight tour has already run at least once.
    /// Lets "replay tour" distinguish a first-time vs. repeat run.
    #[serde(default)]
    pub welcome_tour_completed: bool,
}

/// Persisted settings for the file-content search feature (Free tier).
/// Roots are indexed on demand; exclusions are glob patterns (e.g. "*.tmp").
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileSearchSettings {
    /// Root directories to index.
    pub roots: Vec<std::path::PathBuf>,
    /// Glob patterns to exclude (e.g. "*.tmp", "node_modules").
    pub exclusions: Vec<String>,
    /// False until the first-run default seeding has run.
    /// Distinguishes "never configured" from "user explicitly cleared all folders".
    #[serde(default)]
    pub initialized: bool,
    /// Bind private folders to a driver volume identity, never a reusable letter.
    #[serde(default)]
    pub private_roots: Vec<PrivateSearchRoot>,
    /// Maximum filename rows returned to the Search Files panel. The command
    /// clamps this again so a malformed settings file cannot create an
    /// unbounded Everything request.
    #[serde(
        default = "default_file_search_result_limit",
        rename = "resultLimit",
        alias = "result_limit"
    )]
    pub result_limit: u32,
    /// Hard on-disk budget for all content indexes; 0 = default (2 GiB), minimum 512 MiB,
    /// no maximum (free disk space is the only blocker). Local only (not a Fleet policy).
    #[serde(default, rename = "maxIndexBytes")]
    pub max_index_bytes: u64,
    /// The budget for which the user chose "keep"; the full-index prompt stays quiet until
    /// the index has room again and fills up once more. 0 = no decision recorded.
    #[serde(default, rename = "indexCapAckBytes")]
    pub index_cap_ack_bytes: u64,
    /// Highest built-in exclusion set already merged into `exclusions`, so entries
    /// the user later removes stay removed.
    #[serde(default, rename = "exclusionDefaultsVersion")]
    pub exclusion_defaults_version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivateSearchRoot {
    pub path: std::path::PathBuf,
    pub volume_root: std::path::PathBuf,
    pub relative_path: std::path::PathBuf,
    pub volume_id: String,
}

const fn default_file_search_result_limit() -> u32 {
    200
}

impl Default for FileSearchSettings {
    fn default() -> Self {
        Self {
            roots: Vec::new(),
            exclusions: Vec::new(),
            initialized: false,
            private_roots: Vec::new(),
            result_limit: default_file_search_result_limit(),
            max_index_bytes: 0,
            index_cap_ack_bytes: 0,
            exclusion_defaults_version: 0,
        }
    }
}
/// Fleet agent connection config — persisted to settings.json, read at Pro
/// spawn time to seed the IPC args for the runtime-configurable agent.
/// Mirrors FleetSettings in src/types/settings.ts (camelCase via serde rename).
///
/// The Fleet network client is in Pro (fleet_push.rs). Free only stores the
/// server URL the user entered and passes it to Pro via IPC args.
/// The last signed device-scoped Privacy Shield instruction that Pro verified
/// during check-in. This is intentionally state, not a connection setting:
/// Free needs it to drive the local camera supervisor and send the correlated
/// lifecycle receipt back through Pro. Keeping it typed prevents the generic
/// settings round-trip from silently dropping `shieldDesiredState`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FleetShieldDesiredState {
    pub enabled: bool,
    pub mode: String,
    pub revision: i64,
    pub updated_at: String,
    #[serde(default)]
    pub command_id: Option<String>,
}

/// Durable device-side checkpoint between a verified policy preflight and
/// the matching signed epoch commit. The Shield supervisor must not start an
/// older configuration while this record is present.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ShieldPolicyTransaction {
    pub epoch_version: u32,
    pub epoch_signature_hash: String,
    pub resolution_revision: i64,
    pub shield_revision: i64,
    pub attempt_id: String,
    pub was_running: bool,
    pub was_fleet_owned: bool,
    #[serde(default)]
    pub owner_session_id: Option<u32>,
    #[serde(default)]
    pub pre_pause_mode: Option<String>,
    #[serde(default)]
    pub pre_pause_camera_index: Option<u32>,
    #[serde(default)]
    pub pre_pause_native_options: Option<wincmd_shared::fleet::ShieldNativeOptions>,
    #[serde(default)]
    pub local_stop_requested: bool,
    #[serde(default)]
    pub attempt_count: u8,
    #[serde(default)]
    pub retry_not_before_ms: i64,
    pub expected_hash: String,
    #[serde(default)]
    pub last_stage: Option<wincmd_shared::fleet::ShieldPolicyProgressStage>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ShieldStoppedPolicyHold {
    pub epoch_version: u32,
    pub shield_revision: i64,
    pub command_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[derive(Default)]
pub struct FleetSettings {
    /// false = agent never starts even if serverUrl is set.
    #[serde(default)]
    pub enabled: bool,
    /// Fleet server base address, e.g. "http://fleet.corp.ts.net:8787".
    #[serde(default)]
    pub server_url: String,
    /// Enable command poll + verify in the heartbeat loop.
    #[serde(default)]
    pub dispatch: bool,
    /// Base64-encoded Ed25519 fleet public key (pinned; used to verify signed commands).
    #[serde(default)]
    pub signing_key_pub: String,
    /// Runtime ownership marker for a Privacy Shield session that Fleet started.
    /// This is not an admin policy value: it prevents Fleet enrolment from
    /// retroactively locking an employee's already-manual shield session.
    #[serde(default)]
    pub privacy_shield_session_owned: bool,
    /// Most recent verified device-scoped Fleet Shield instruction. Absent on
    /// existing installs and before the first successful Fleet check-in.
    #[serde(default)]
    pub shield_desired_state: Option<FleetShieldDesiredState>,
    /// Last Fleet Shield desired-state revision confirmed by a local
    /// Start/Stop read-back. This lets a mode update safely reconfigure a
    /// running detector once, rather than claiming an old blur mode matches.
    #[serde(default)]
    pub privacy_shield_applied_revision: Option<i64>,
    /// Command identity paired with `privacy_shield_applied_revision`. A
    /// recovery can replay a revision, so revision alone cannot acknowledge a
    /// different device command. Absent legacy data safely causes one read-back.
    #[serde(default)]
    pub privacy_shield_applied_command_id: Option<String>,
    /// Hash of detector tuning used by the running Fleet session. A policy
    /// epoch can change without a Shield command, so revision alone is not
    /// enough to know whether the detector uses the new blur settings.
    #[serde(default)]
    pub privacy_shield_applied_tuning_hash: Option<String>,
    #[serde(default)]
    pub privacy_shield_policy_transaction: Option<ShieldPolicyTransaction>,
    /// A policy-only update observed the detector stopped. Do not turn that
    /// update into an implicit Start; only a newer desired-state request may.
    #[serde(default)]
    pub privacy_shield_stopped_policy_hold: Option<ShieldStoppedPolicyHold>,
}

/// Paid: decoy-mode preference. Defaults OFF with an empty `display_name`,
/// so a fresh install never ships a process-masquerade identity. When the
/// user enables it without naming one, the real app name is used (no
/// built-in impersonation). See decoy_mode.rs.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[derive(Default)]
pub struct DecoyModeSettings {
    pub enabled: bool,
    pub display_name: String,
}

/// Paid: a single reusable metric alert. The user can enable hysteresis and/or
/// sustained-breach suppression independently so a value hovering near the
/// limit doesn't fire a notification every second. The same shape drives every
/// monitored metric (CPU, upload, download) — see net_traffic_alert.rs.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricAlertSettings {
    /// Master enable for firing this metric's alert. Live readouts are
    /// unaffected — this only gates notifications.
    pub enabled: bool,
    /// Limit in the metric's own unit (CPU = %, upload/download = MB/s).
    pub threshold: f64,
    /// When true, don't re-alert until the value drops below the reset point
    /// (threshold * (1 - hysteresisPct/100)).
    pub hysteresis_enabled: bool,
    /// Reset-band percentage below the threshold. Clamped 1..=90.
    pub hysteresis_pct: u8,
    /// When true, only fire after the value stays above the limit for
    /// `sustained_secs` continuously (brief spikes are ignored).
    pub sustained_enabled: bool,
    /// Seconds of continuous breach required to fire. Clamped 1..=600.
    pub sustained_secs: u32,
    /// Minimum time between separate incidents for this metric. A continuing
    /// breach remains one incident; after recovery, a new breach waits for
    /// this cooldown before notifying again. Clamped 0..=86,400.
    #[serde(default = "default_metric_alert_cooldown_secs")]
    pub cooldown_secs: u32,
    /// Forward this alert to the Fleet console when it fires. Settings path
    /// `notifications.{cpuUsage,ramUsage,networkUsage}.reportToFleet` — an
    /// admin-lockable path via the generic `ConfigEpoch.locked_paths`
    /// mechanism, same as `privacy.privacyShield`. `upload`/`download` share
    /// the single `networkUsage` fleet alert type. `#[serde(default)]` so
    /// settings.json written before this field existed still parse.
    #[serde(default)]
    pub report_to_fleet: bool,
}

impl MetricAlertSettings {
    /// A disabled alert pre-seeded with a sensible threshold for its metric.
    pub fn with_threshold(threshold: f64) -> Self {
        Self {
            enabled: false,
            threshold,
            hysteresis_enabled: true,
            hysteresis_pct: 20,
            sustained_enabled: true,
            sustained_secs: 30,
            cooldown_secs: default_metric_alert_cooldown_secs(),
            report_to_fleet: false,
        }
    }
}

impl Default for MetricAlertSettings {
    fn default() -> Self {
        Self::with_threshold(10.0)
    }
}

/// Paid: the full set of metric alerts. Adding a new monitored metric is a
/// matter of adding a field here + sampling it in net_traffic_alert.rs.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricAlertsSettings {
    pub cpu: MetricAlertSettings,
    #[serde(default = "default_ram_metric_alert")]
    pub ram: MetricAlertSettings,
    pub upload: MetricAlertSettings,
    pub download: MetricAlertSettings,
}

impl Default for MetricAlertsSettings {
    fn default() -> Self {
        Self {
            // CPU defaults to a 50% trip point per the owner's brief.
            cpu: MetricAlertSettings::with_threshold(50.0),
            ram: default_ram_metric_alert(),
            upload: MetricAlertSettings::with_threshold(10.0),
            download: MetricAlertSettings::with_threshold(10.0),
        }
    }
}

fn default_ram_metric_alert() -> MetricAlertSettings {
    MetricAlertSettings::with_threshold(80.0)
}

/// #10: AI Security Advisor (local Ollama). Mirrors AdvisorSettings in
/// src/types/settings.ts.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdvisorSettings {
    #[serde(default = "default_advisor_model")]
    pub model: String,
}

fn default_advisor_model() -> String {
    // Qwen3.5 line is tagged qwen3.5:* in Ollama (verify the exact tag).
    // Keep in sync with DEFAULT_ADVISOR_MODEL (useAdvisor.ts) + llm.rs.
    "qwen3.5:4b".to_string()
}

fn default_bulk_clear_excludes() -> Vec<String> {
    [
        "wlanProfiles",
        "browserFootprints",
        "notepadState",
        "wslData",
        "dockerDesktopData",
        "virtualMachineArtifacts",
        "developerCaches",
        "credentialManager",
        "sshState",
        "passwordManagerCaches",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect()
}

impl Default for AdvisorSettings {
    fn default() -> Self {
        Self {
            model: default_advisor_model(),
        }
    }
}

impl Default for AppPreferences {
    fn default() -> Self {
        Self {
            local_privacy_shield_look_away_delay_seconds: None,
            local_privacy_shield_sensitivity: None,
            theme: default_theme(),
            first_run_complete: false,
            has_seen_mandatory_tour: false,
            auto_update: true,
            update_channel: UpdateChannel::Stable,
            start_minimized: false,
            start_silently_at_sign_in: true,
            context_menu_enabled: false,
            scrub_context_menu_enabled: false,
            safe_copy_context_menu_enabled: false,
            safe_copy_notifications_enabled: true,
            sidebar_collapsed: false,
            bulk_clear_excludes: default_bulk_clear_excludes(),
            cleanup_excludes_customized: false,
            last_panel: default_last_panel(),
            dashboard_view_mode: default_dashboard_view_mode(),
            dashboard_open_cards: Vec::new(),
            ignored_finding_ids: Vec::new(),
            dismissed_needs_attention_ids: Vec::new(),
            experience_level: default_experience_level(),
            density: None,
            capabilities: None,
            persona: None,
            privacy_clean_enabled: false,
            panic_hotkey: default_panic_hotkey(),
            lockdown_timer_sec: default_lockdown_timer_sec(),
            rdp_nodes: Vec::new(),
            selected_rdp_node_id: None,
            notifications: NotificationSettings::default(),
            vault: VaultSettings::default(),
            first_run: FirstRunSettings::default(),
            shortcuts: std::collections::HashMap::new(),
            flows: Vec::new(),
            pro_flows: Vec::new(),
            contingency: crate::contingency_settings::ContingencySettings::default(),
            modules: std::collections::HashMap::new(),
            flow_signing_seed_b64: None,
            dead_mans_switch: None,
            unlock_keyword: None,
            lock_keyword: None,
            locked_panel_ids: None,
            logging_enabled: None,
            advisor: AdvisorSettings::default(),
            internet_kill_switch: false,
            disable_updates: false,
            apply_fix_all_machine_wide: false,
            auto_fix_all: false,
            // None means "auto" — the frontend decides from this machine's cores
            // and RAM. Storing None rather than Some("auto") keeps the key out of
            // settings.json until a user makes an explicit choice.
            low_performance_mode: None,
            metric_alerts: MetricAlertsSettings::default(),
            decoy_mode: DecoyModeSettings::default(),
            hide_notification_bell: false,
            disable_native_notifications: false,
            hidden_sidebar_actions: DEFAULT_HIDDEN_SIDEBAR_ACTIONS
                .iter()
                .map(|action| action.to_string())
                .collect(),
            show_advisor_action: false,
            mute_notifications_when_locked: false,
            permanently_hidden_panels: Some(
                DEFAULT_PERMANENTLY_HIDDEN_PANELS
                    .iter()
                    .map(|panel| panel.to_string())
                    .collect(),
            ),
            hidden_panel_defaults_revision: HIDDEN_PANEL_DEFAULTS_REVISION,
            hide_destruction_sequence: false,
            hide_tour: false,
            borrowed_hidden: None,
            lock_panel_on_close: None,
            file_search: FileSearchSettings::default(),
            fleet: FleetSettings::default(),
            hide_license_panel: false,
            hide_sidebar_preferences: false,
            auto_heal: true,
            pro_install_prompt_dismissed: false,
            last_announced_update_version: None,
            mesh_how_it_works_seen: false,
            welcome_tour_pending: false,
            welcome_tour_completed: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct NotificationSettings {
    #[serde(default = "default_notification_position")]
    pub position: String,
    #[serde(default = "default_notification_timeout")]
    pub timeout: u32,
}

fn default_notification_position() -> String {
    "bottom-right".to_string()
}

fn default_notification_timeout() -> u32 {
    4000
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct QuickMountSlot {
    pub file_path: String,
    pub drive_letter: String,
    /// "letter" (default) or "folder". Absent on slots saved before folder mounts
    /// existed, which are letter slots — hence Option rather than a defaulted enum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mount_target: Option<String>,
    /// Directory to mount at when mount_target is "folder".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mount_point: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct VaultSettings {
    pub default_mount_letter: Option<String>,
    #[serde(default)]
    pub recent_paths: Vec<String>,
    /// Auto-create a RAM disk on PC startup using the embedded spec.
    /// Frontend reads this on splash-complete; Rust itself doesn't
    /// consume it but the field MUST exist on the struct or
    /// patch_settings_cmd's serialize→merge→deserialize round-trip
    /// silently drops it (same class of bug as shred_folders).
    #[serde(default)]
    pub ramdisk_autostart: RamDiskAutostartSettings,
    /// Saved vault slots for the sidebar Quick Mount shortcut.
    /// Must exist here or patch_settings_cmd's round-trip drops it.
    #[serde(default)]
    pub quick_mount_slots: Vec<QuickMountSlot>,
    #[serde(default)]
    pub quick_mount_open_explorer_after_mount: bool,
    /// Who can see a mounted vault's drive letter: "auto" (default), "machine" or
    /// "per-user". "auto" resolves to per-user on multi-session/Server SKUs and
    /// machine on single-user desktops.
    ///
    /// Same rule as the fields above, and it bit this feature already: the frontend
    /// shipped the toggle before this field existed, so every save round-tripped the
    /// user's choice straight back to nothing while the UI showed it as applied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mount_scope: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RamDiskAutostartSettings {
    pub enabled: Option<bool>,
    // TypeScript uses the initialism `MB` in this persisted key.  `rename_all`
    // would produce `sizeMb`, which serde then silently ignores on every
    // settings patch and startup falls back to 256 MB.
    #[serde(rename = "sizeMB", alias = "sizeMb")]
    pub size_mb: Option<u32>,
    pub drive_letter: Option<String>,
    pub filesystem: Option<String>,
    pub label: Option<String>,
    pub read_only: Option<bool>,
    #[serde(default)]
    pub skip_after_lockdown: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct FirstRunSettings {
    #[serde(default)]
    pub selected_blocklists: Vec<String>,
}

fn default_panic_hotkey() -> String {
    "Ctrl+Shift+Q".to_string()
}

fn default_lockdown_timer_sec() -> u32 {
    // Mirrors the frontend default in LockdownTimerRow (src/panels/secret/index.tsx).
    4
}

fn default_experience_level() -> String {
    "standard".to_string()
}

fn default_true() -> bool {
    true
}

fn default_theme() -> String {
    "system".to_string()
}

fn default_last_panel() -> String {
    "dashboard".to_string()
}

fn default_dashboard_view_mode() -> String {
    "map".to_string()
}

// ── Privacy Settings (Desired State) ─────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PrivacySettings {
    #[serde(default)]
    pub telemetry: TelemetrySettings,
    #[serde(default)]
    pub clipboard: ClipboardSettings,
    #[serde(default)]
    pub tracking: TrackingSettings,
    #[serde(default)]
    pub lockscreen: LockScreenSettings,
    #[serde(default)]
    pub app_capabilities: AppCapabilitySettings,
    /// Internet communication restrictions (~20 registry keys)
    #[serde(default)]
    pub internet_communication: InternetCommunicationSettings,
    #[serde(default)]
    pub privacy_protection_enabled: Option<bool>,
    #[serde(default)]
    pub setup_completion_nags_disabled: Option<bool>,
    /// Anti-Acquisition Defenses: continuous WARN-mode watcher toggle —
    /// polls the existing read-only `Scan-AcquisitionThreats` detector from
    /// the frontend. Off by default.
    #[serde(default)]
    pub acquisition_watch_enabled: Option<bool>,
    #[serde(default)]
    pub privacy_shield: PrivacyShieldSettings,
    /// F-2: decoy file monitor — filesystem honeypots.
    #[serde(default)]
    pub decoy_monitor: DecoyMonitorSettings,
    /// F-3: anti-ransomware monitor — mass-modify detection.
    #[serde(default)]
    pub ransomware_monitor: RansomwareMonitorSettings,
    /// #4: remote-access monitor — active incoming-session detector. Paid.
    #[serde(default)]
    pub remote_access_monitor: RemoteAccessMonitorSettings,
    /// Smart-glasses BLE monitor. Free; runtime lives in glasses_detector.
    #[serde(default)]
    pub glasses_monitor: GlassesMonitorSettings,
    /// Access & Session Monitor policy. Runtime authority lives in the Pro
    /// sidecar; this persists its bounded detector and reporting preferences.
    #[serde(default)]
    pub auth_anomaly_monitor: AuthAnomalyMonitorSettings,
    /// USB security runtime arm preferences. Module-specific policies and
    /// allow-lists remain in their bounded local preference files.
    #[serde(default)]
    pub usb_security: UsbSecurityMonitorSettings,
    /// #5: screen-capture detection + own-window capture protection. Paid.
    #[serde(default)]
    pub screen_capture: ScreenCaptureSettings,
    /// F-5: silent panic via typed code-phrase. Paid.
    #[serde(default)]
    pub coercion_phrase: CoercionPhraseSettings,
    /// Customisable lockdown configuration. Read by
    /// `full_lockdown` in backend.rs to decide which privacy
    /// cleaners run, whether to uninstall the app at the end, and
    /// whether to deactivate the licence / shut the system down.
    /// All panic triggers (sidebar button, Ctrl+Shift+Q,
    /// coercion phrase) honour the same config — no per-trigger args.
    #[serde(default)]
    pub self_destruct: SelfDestructSettings,
    #[serde(default)]
    pub startup_pin: StartupPinSettings,
    #[serde(default)]
    pub distress_phrases: Option<Vec<DistressPhraseEntry>>,
    /// Per-browser extension preferences for browser hardening. Keys use
    /// `<detected browser name>::<stable extension slug>`; legacy slug-only
    /// preferences remain readable as a migration fallback in security.ps1.
    #[serde(default)]
    pub browser_extensions: Option<std::collections::HashMap<String, bool>>,
}

/// F-2: filesystem honeypots. This is Free's persisted rearm intent; the
/// watcher and canonical ProgramData registry are Pro-owned. Re-arm merges
/// paths additively, while explicit Pro remove/delete operations unenrol them.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DecoyMonitorSettings {
    pub enabled: Option<bool>,
    pub enrolled_paths: Option<Vec<String>>,
    /// Opt-in Windows Security Log auditing for real decoy reads. Disabled by
    /// default because it changes the local audit policy and needs elevation.
    pub read_audit_enabled: Option<bool>,
    /// When enabled, access events are reported to Fleet as a path-free
    /// tripwire signal through the authenticated agent check-in.
    pub fleet_alert_enabled: Option<bool>,
}

/// F-3: anti-ransomware monitor. Same persistence-layer pattern —
/// runtime authority lives in `ransomware_monitor::CONFIG`, this is
/// the disk side.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RansomwareMonitorSettings {
    pub enabled: Option<bool>,
    pub threshold: Option<u32>,
    pub window_seconds: Option<u32>,
    /// Duplicate alert/action cooldown while detection remains active.
    pub alert_cooldown_seconds: Option<u32>,
    /// Minimum per-process distinct-file evidence before Pro attribution.
    pub attribution_min_files: Option<u32>,
    /// User-added extra watch directories (in addition to the standard
    /// Documents/Pictures/Desktop/Downloads set).
    pub custom_watch_dirs: Option<Vec<String>>,
    /// F-3 v2 automated response on the Pro ETW path:
    /// "monitor" | "suspend" | "kill". None = backend default (suspend).
    pub action: Option<String>,
    /// Send a coarse, path-free ransomware event to Fleet.
    pub report_to_fleet: Option<bool>,
}

/// #4: remote-access monitor. Persistence layer only; runtime authority
/// lives in commander-pro/src/remote_access.rs (TOOL_CATALOGUE + RUNNING),
/// reconciled by the Free-side global hook on every settings change.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RemoteAccessMonitorSettings {
    pub enabled: Option<bool>,
    pub tools: Option<std::collections::HashMap<String, bool>>,
}

/// Background BLE scan for camera-capable smart glasses. Off by default.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GlassesMonitorSettings {
    pub enabled: Option<bool>,
}

/// Security-log access anomaly policy. `None` uses the conservative Pro
/// defaults so older settings files remain valid.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AuthAnomalyMonitorSettings {
    pub enabled: Option<bool>,
    pub failed_burst_threshold: Option<u32>,
    pub failed_burst_window_secs: Option<u32>,
    pub work_start_hour: Option<u32>,
    pub work_end_hour: Option<u32>,
    /// ISO weekday numbers: Monday=1 through Sunday=7. Missing = weekdays.
    pub work_days: Option<Vec<u8>>,
    /// "local" (device time) or "utc".
    pub time_basis: Option<String>,
    pub detect_rdp: Option<bool>,
    pub detect_new_accounts: Option<bool>,
    pub detect_off_hours: Option<bool>,
    pub alert_debounce_secs: Option<u32>,
    pub report_to_fleet: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UsbSecurityMonitorSettings {
    pub monitor_enabled: Option<bool>,
    pub hid_guard_enabled: Option<bool>,
    pub metering_enabled: Option<bool>,
    pub auto_sandbox_enabled: Option<bool>,
    /// Experimental Pro removable-disks policy block. Pro's state is
    /// authoritative; this remembers the choice for a lapsed licence.
    pub policy_block_enabled: Option<bool>,
    pub hid_approval_gate_enabled: Option<bool>,
    /// Unset lets the UI and Pro apply their own fallback.
    pub hid_approval_ttl_secs: Option<u64>,
}

/// #5: screen-capture detection + own-window capture protection. Paid.
/// detection_enabled drives the Pro poller; protect_window drives
/// SetWindowDisplayAffinity on the Free main window.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ScreenCaptureSettings {
    #[serde(default)]
    pub detection_enabled: Option<bool>,
    #[serde(default)]
    pub protect_window: Option<bool>,
    /// Forward each screen-capture-tool detection to the Fleet console.
    /// Admin-lockable via `ConfigEpoch.locked_paths` on
    /// `notifications.screenCapture.reportToFleet`.
    #[serde(default)]
    pub report_to_fleet: Option<bool>,
}

/// F-5: coercion phrase. Persistence layer; runtime authority lives
/// in `coercion_phrase::REGISTERED`.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CoercionPhraseSettings {
    pub enabled: Option<bool>,
    /// SHA-256 digests of registered phrases. NEVER stores plaintext.
    pub phrases: Option<Vec<CoercionPhraseEntry>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct CoercionPhraseEntry {
    pub label: String,
    pub hash: String,
    pub length: usize,
}

/// Startup PIN gate — three hashed PINs, never stores plaintext.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct StartupPinSettings {
    #[serde(default)]
    pub enabled: Option<bool>,
    pub real_hash: Option<String>,
    pub decoy_hash: Option<String>,
    pub destroy_hash: Option<String>,
}

/// Distress phrase entry — keyboard hook (C) + command palette (D).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DistressPhraseEntry {
    pub label: String,
    pub hash: String,
    pub length: usize,
    /// "decoy" | "destroy"
    pub mode: String,
}

/// Customisable lockdown configuration. The orchestrator
/// (`full_lockdown` in backend.rs) reads this once at the start
/// of every cascade and uses it to decide which steps run, whether
/// to uninstall the app at the end, and whether to deactivate the
/// licence / shut the system down. All panic triggers (sidebar
/// button, Ctrl+Shift+Q, coercion phrase) honour the
/// same config — there are no per-trigger overrides.
///
/// `steps` is a sparse map of stable step ID → enabled flag. Missing
/// keys fall back to the step's `default_enabled` value declared in
/// `lockdown_steps::DESTRUCT_STEPS`. This sparse layout lets a user
/// who's never touched the settings get the documented default
/// behaviour, while a customised user only stores deltas.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct VeraCryptDeviceEraseTarget {
    pub device_path: String,
    pub disk_number: u32,
    pub partition_number: u32,
    pub partition_guid: String,
    pub offset_bytes: u64,
    pub size_bytes: u64,
    pub disk_unique_id: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SelfDestructSettings {
    /// Explicit opt-in gate. `None` or `Some(false)` ⇒ all trigger paths
    /// (sidebar button, panic hotkey, coercion phrase, dead-man's switch,
    /// destroy PIN) are refused before any destructive work begins.
    /// Must be `Some(true)` for any lockdown path to execute.
    #[serde(default)]
    pub enabled: Option<bool>,
    pub steps: Option<std::collections::HashMap<String, bool>>,
    /// Skip browsers in the System Cleaner step. Faster but leaves
    /// browser caches/cookies/history. Default: false (cleaner runs
    /// against everything).
    pub exclude_browsers: Option<bool>,
    /// Free the licence seat on the server before clearing. Default false.
    /// Recommended ON only for an intentional device retirement. The signed
    /// server release frees the seat before removal; ordinary updates preserve
    /// the licence and must not release it.
    pub deactivate_license_first: Option<bool>,
    /// Trigger a graceful Windows shutdown after the cascade ends.
    pub shutdown_system: Option<bool>,
    /// F6 — arm the reboot-to-USB wipe extension. When this AND `enabled` are
    /// both `Some(true)` (and a `reboot_usb` distress mode is configured), the
    /// distress cascade may — only after stage-1 crypto-erase succeeds — set the
    /// UEFI BootNext to a provisioned wipe-USB and reboot. Default None/false.
    /// MUST exist on the struct or the patch_settings_cmd serialize→merge→
    /// deserialize round-trip silently drops it (same trap as `shred_folders`).
    #[serde(default)]
    pub reboot_to_usb_enabled: Option<bool>,
    /// Absolute paths of folders the user wants securely deleted during
    /// lockdown. Rust consumes this through the `configured_folders` destruct
    /// step, so it runs for sidebar, hotkey, distress-phrase, dead-man, and
    /// destroy-PIN triggers. This field MUST exist on the Rust struct: otherwise
    /// patch_settings_cmd's serialize-merge-deserialize round-trip silently
    /// drops it and leaves the cascade with an empty deletion list.
    pub shred_folders: Option<Vec<String>>,
    /// Local usernames the user selected for removal during the lockdown
    /// cascade. The `remove_users` destruct step (Pro) securely wipes each
    /// account's user-profile folder (single durable RNG-overwrite pass), then deletes the profile and
    /// the local account. Rust consumes this in the same trigger-complete way as
    /// `shred_folders`:
    /// `run_destruct_step` injects it into the Pro dispatch, so it fires on
    /// every trigger path (sidebar, hotkey, distress phrase, dead-man, destroy
    /// PIN) — not only the frontend `fireSelfDestruct`. Built-in, logged-in,
    /// and current accounts are always skipped on the Pro side. The field MUST
    /// exist on the struct or the patch_settings_cmd round-trip drops it (same
    /// trap as `shred_folders`). None/empty = no users removed.
    pub users_to_remove: Option<Vec<String>>,
    /// Absolute paths of VeraCrypt containers the `veracrypt_header_destroy`
    /// destruct step should crypto-erase on any lockdown trigger (sidebar,
    /// hotkey, distress phrase, dead-man's switch, destroy PIN). Unlike
    /// BitLocker, an unmounted VeraCrypt container has no OS-visible trace
    /// (that's the point of its deniability), so the automated cascade
    /// cannot auto-discover targets the way it can enumerate BitLocker
    /// volumes — the user must pre-configure which containers to destroy.
    /// `run_destruct_step` DOES consume this (mirrors `users_to_remove`):
    /// empty/None means the step cleanly skips (logged, not an error) rather
    /// than dispatching a request with no `Path`, which the Pro handler
    /// always rejects. The field MUST exist on the struct or the
    /// patch_settings_cmd round-trip drops it (same trap as `shred_folders`).
    pub crypto_erase_veracrypt_paths: Option<Vec<String>>,
    /// Raw partitions selected for VeraCrypt header destruction. Unlike a
    /// free-form native path, every entry is bound to immutable partition and
    /// disk identity fields that Pro re-probes immediately before writing.
    pub crypto_erase_veracrypt_devices: Option<Vec<VeraCryptDeviceEraseTarget>>,
    /// Drive letters (e.g. "C:") the `bitlocker_erase` destruct step removes
    /// key protectors from on any lockdown trigger. Previously this step
    /// always dispatched with no `DriveLetter` at all, which the Pro handler
    /// silently defaulted to "C:" — i.e. it always blindly targeted the OS
    /// drive with no way to choose otherwise. This field replaces that
    /// blind default with an explicit, user-selected list (mirrors
    /// `crypto_erase_veracrypt_paths`): empty/None means the step cleanly
    /// skips rather than falling back to "C:". Selecting the system drive
    /// here means it WILL be targeted on the next trigger — the
    /// destroy-PIN/trigger itself is the confirmation; there is no separate
    /// typed nuclear-ack for this automated path the way the manual
    /// selective-erase UI's OS-volume ceremony has. The field MUST exist on
    /// the struct or the patch_settings_cmd round-trip drops it (same trap
    /// as `shred_folders`).
    pub crypto_erase_bitlocker_drives: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct InternetCommunicationSettings {
    /// Blocks publishing wizard, web services, handwriting sharing, HTTP printing, etc.
    pub restricted_enabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TelemetrySettings {
    pub windows_disabled: Option<bool>,
    pub office_disabled: Option<bool>,
    pub powershell7_disabled: Option<bool>,
    pub copilot_disabled: Option<bool>,
    pub activity_history_disabled: Option<bool>,
    pub location_tracking_disabled: Option<bool>,
    pub windows_suggestions_disabled: Option<bool>,
}

/// F-1: per-category enable/disable for the paste monitor. The runtime
/// authority lives in `paste_monitor::ENABLED_CATEGORIES` (a Mutex set
/// by the frontend on every settings change); this struct is the
/// persistence layer. All optional so a partial patch from the UI
/// doesn't clobber unrelated categories.
#[derive(Debug, Clone, Serialize, Deserialize, Default, Copy)]
#[serde(rename_all = "camelCase")]
pub struct PasteMonitorCategories {
    pub cloud_api: Option<bool>,
    pub ai_api: Option<bool>,
    pub dev_tools: Option<bool>,
    pub payment_comms: Option<bool>,
    pub keys_and_crypto: Option<bool>,
    pub personal_data: Option<bool>,
    /// ClickFix / pastejacking defence — encoded PowerShell, mshta
    /// web payloads, iex-irm, curl-pipe-shell.
    pub malicious_command: Option<bool>,
    /// Unicode anomalies — homoglyph URLs, zero-width chars in code-
    /// context, bidi overrides. None = use default (on).
    pub unicode: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardSettings {
    pub history_disabled: Option<bool>,
    pub cloud_sync_disabled: Option<bool>,
    // auto_erase_schedule removed — replaced by per-card auto-erase
    // scheduler (Set-AutoEraseSchedule categoryId='clipboard'). See the
    // tracking settings comment above for the same change for RDP /
    // event log schedules.
    /// F-1: clipboard credential watcher. Driven from the React side via
    /// `start_paste_monitor` / `stop_paste_monitor`; this field lets the
    /// preference persist across launches.
    pub paste_monitor_enabled: Option<bool>,
    /// F-1: per-category enable/disable. None = use defaults (all on).
    pub paste_monitor_categories: Option<PasteMonitorCategories>,
    /// `monitor.paste.crypto-swap` (paid): detect clipboard-hijack
    /// malware that silently overwrites a copied crypto address with the
    /// attacker's. None = backend default (on).
    pub paste_monitor_crypto_swap_enabled: Option<bool>,
    /// `monitor.paste.auto-expire` (paid): clear the clipboard N seconds
    /// after a detection fires, but only if the content hasn't changed
    /// in the meantime. None = backend default (off).
    pub paste_monitor_auto_clear_enabled: Option<bool>,
    /// `monitor.paste.auto-expire`: seconds to wait before clearing.
    /// Backend clamps to [5, 600]. None = backend default (30).
    pub paste_monitor_auto_clear_seconds: Option<u32>,
    /// `monitor.paste.clear-on-lock` (free): erase the clipboard when this
    /// Windows account locks its workstation. None = backend default (off).
    #[serde(default)]
    pub paste_monitor_auto_clear_on_lock: Option<bool>,
    /// Forward only a closed, content-free Clipboard Monitor match summary to
    /// Fleet. Admin-lockable through `privacy.clipboard.pasteMonitorReportToFleet`.
    #[serde(default)]
    pub paste_monitor_report_to_fleet: Option<bool>,
}

fn default_metric_alert_cooldown_secs() -> u32 {
    300
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TrackingSettings {
    pub recent_files_disabled: Option<bool>,
    pub jump_lists_disabled: Option<bool>,
    pub thumbnail_cache_disabled: Option<bool>,
    pub pagefile_disabled: Option<bool>,
    // rdp_auto_erase_schedule + event_log_auto_erase_schedule removed —
    // replaced by per-card auto-erase scheduler (Set-AutoEraseSchedule
    // categoryId='rdpHistory' / 'eventLogs'). Schedule state now lives
    // in Windows Task Scheduler, not settings.json, so there's no
    // settings field to track. Old settings on disk are silently
    // ignored by serde (no compat shim needed).
    /// Windows Recall AI snapshots disabled
    pub recall_snapshots_disabled: Option<bool>,
    /// Autocorrect, spellcheck, text prediction, typing insights disabled
    pub typing_insights_disabled: Option<bool>,
    /// Windows Advertising ID fully nuked
    pub advertising_id_disabled: Option<bool>,
    /// Tailored Experiences with diagnostic data disabled
    pub tailored_experiences_disabled: Option<bool>,
    /// Office Click-to-Run logging/telemetry disabled
    pub office_logging_disabled: Option<bool>,
    /// Microsoft Office is installed (probe only; false hides Office-only toggles)
    pub office_installed: Option<bool>,
    /// Diagnostic Event Tracing (AutoLogger/DiagTrack) disabled
    pub diagnostic_event_tracing_disabled: Option<bool>,
    /// Auto-disconnect RDP sessions on mouse/keyboard inactivity
    pub rdp_idle_disconnect_enabled: Option<bool>,
    /// Timeout in seconds before disconnecting idle RDP sessions (default 120)
    pub rdp_idle_disconnect_timeout: Option<u32>,
    /// Warning countdown shown before idle RDP disconnect fires (default 5)
    pub rdp_idle_warning_seconds: Option<u32>,
    /// Clear RDP history and cache when an idle disconnect fires
    pub rdp_clear_cache_on_disconnect: Option<bool>,
    /// Remove saved RDP credentials from Windows Vault when an idle disconnect fires
    pub rdp_remove_creds_on_disconnect: Option<bool>,
    /// Save safe RDP diagnostic-history entries for RDP monitor transitions
    pub rdp_save_log: Option<bool>,
    /// Dismount local encrypted volumes (VeraCrypt) when an idle disconnect fires
    pub rdp_dismount_vaults_on_disconnect: Option<bool>,
    /// Hide "Recent files" group in File Explorer Quick Access (HKCU ShowRecent=0)
    pub quick_access_recent_disabled: Option<bool>,
    /// Hide "Frequent folders" group in File Explorer Quick Access (HKCU ShowFrequent=0)
    pub quick_access_frequent_disabled: Option<bool>,
    /// Win+R history dropdown disabled (HKCU NoRunMRU=1)
    pub run_mru_disabled: Option<bool>,
    /// Windows Search box "recent searches" disabled (HKCU IsDeviceSearchHistoryEnabled=0)
    pub search_history_disabled: Option<bool>,
    /// PSReadLine persistence disabled in Windows PowerShell and PowerShell 7 profiles
    pub terminal_history_disabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct LockScreenSettings {
    pub privacy_disabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AppCapabilitySettings {
    pub webcam: Option<String>,
    pub microphone: Option<String>,
    pub location: Option<String>,
    pub contacts: Option<String>,
    pub calendar: Option<String>,
    pub call_history: Option<String>,
    pub phone_call: Option<String>,
    pub email: Option<String>,
    pub messaging: Option<String>,
    pub radios: Option<String>,
    pub bluetooth_sync: Option<String>,
    pub app_diagnostics: Option<String>,
    pub documents: Option<String>,
    pub pictures: Option<String>,
    pub videos: Option<String>,
    pub file_system: Option<String>,
    pub notifications: Option<String>,
    pub gaze_input: Option<String>,
    pub user_account_information: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PrivacyShieldSettings {
    /// Local alert behavior. Fleet's signed desired state overrides this while
    /// the endpoint is fleet-managed.
    #[serde(default)]
    pub notify_mode: Option<PrivacyShieldNotifyMode>,
    /// Fleet policy master switch. When true on an enrolled device, the
    /// background supervisor starts the local detector and reports attention
    /// events; it never uploads frames.
    #[serde(default)]
    pub fleet_monitoring_enabled: Option<bool>,
    /// Set only by signed Fleet policy. While true the local card is read-only
    /// and start/stop ownership belongs to the Fleet supervisor.
    #[serde(default)]
    pub fleet_managed: Option<bool>,
    /// Maximum Fleet attention notifications in one rolling window. Zero or
    /// absent means unlimited; this governs only the media-free Fleet alert
    /// bridge and never suppresses local blur or local UI events.
    #[serde(default)]
    pub fleet_notification_limit: Option<u32>,
    /// Length of the Fleet attention-notification rolling window in seconds.
    #[serde(default)]
    pub fleet_notification_window_seconds: Option<u32>,
    pub gaze_detection_enabled: Option<bool>,
    /// Whether Fleet should run the look-away detector at all. Missing means enabled.
    #[serde(default)]
    pub look_away_detection_enabled: Option<bool>,
    /// Signed Fleet look-away delay. Never reused as a local preference.
    #[serde(default)]
    pub look_away_delay_seconds: Option<u32>,
    pub anti_peeping_enabled: Option<bool>,
    pub camera_hunter_enabled: Option<bool>,
    #[serde(default)]
    pub look_away_notifications_enabled: Option<bool>,
    #[serde(default)]
    pub multiple_faces_notifications_enabled: Option<bool>,
    #[serde(default)]
    pub phone_notifications_enabled: Option<bool>,
    pub confidence_threshold: Option<f32>,
    pub wake_delay_seconds: Option<u32>,
    pub blur_opacity: Option<f32>,
    pub model_size: Option<String>,
    pub detection_buffer_frames: Option<u32>,
    pub capture_on_device: Option<bool>,
    pub capture_on_multi_face: Option<bool>,
    /// Explicit opt-in for sending saved incident captures to the linked Fleet.
    /// Attention/status telemetry remains separate and media-free.
    #[serde(default)]
    pub send_incident_captures_to_fleet: bool,
    /// Fleet-managed webcam recording, disabled when absent.
    #[serde(default)]
    pub fleet_capture_on_phone: Option<bool>,
    #[serde(default)]
    pub fleet_capture_on_multi_face: Option<bool>,
    pub capture_speed: Option<u32>,
    pub device_wake_multiplier: Option<f32>,
    pub multi_face_wake_multiplier: Option<f32>,
    /// When true, Privacy Shield starts automatically on app launch.
    /// Serializes as "autostart" (camelCase passthrough). Default false.
    #[serde(default)]
    pub autostart: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PrivacyShieldNotifyMode {
    BlurNotify,
    NotifyOnly,
}

// ── Tweak Settings (Desired State) ───────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TweakSettings {
    #[serde(default)]
    pub security: SecurityTweaks,
    #[serde(default)]
    pub os: OsTweaks,
    #[serde(default)]
    pub ui: UiTweaks,
    #[serde(default)]
    pub boot_kernel: BootKernelTweaks,
    #[serde(default)]
    pub rdp: RdpTweaks,
    /// Windows Server SKU logon, credential, and file-server hardening
    #[serde(default)]
    pub server: ServerTweaks,
    /// Performance / gaming-responsiveness tweaks (MMCSS, kb latency, etc.)
    #[serde(default)]
    pub performance: PerformanceTweaks,
    /// Vendor-specific GPU optimisations (AMD/NVIDIA/Intel)
    #[serde(default)]
    pub gpu: GpuTweaks,
    /// Power-management tweaks (USB selective suspend, CPU throttle, etc.)
    #[serde(default)]
    pub power: PowerTweaks,
    #[serde(default)]
    pub power_plan: Option<String>,
    /// Desired state for each independently reversible Windows AI cleanup
    /// operation. This is intentionally separate from the broad AI policy
    /// toggle because each operation is applied and restored on its own.
    #[serde(default)]
    pub ai_component_cleanup: std::collections::HashMap<String, bool>,
    #[serde(default)]
    pub maintenance_runs: std::collections::HashMap<String, MaintenanceRunInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PerformanceTweaks {
    /// MMCSS gaming profile (SystemResponsiveness=10, NetworkThrottlingIndex off)
    pub mmcss_gaming_profile: Option<bool>,
    /// Keyboard latency optimised (KeyboardDelay=0, KeyboardSpeed=31)
    pub keyboard_latency_optimised: Option<bool>,
    /// Num Lock on at boot (InitialKeyboardIndicators=2)
    pub num_lock_on_boot: Option<bool>,
    /// Hardware-Accelerated GPU Scheduling on (HwSchMode=2)
    pub gpu_scheduling_enabled: Option<bool>,
    /// SvcHostSplitThresholdInKB tuned to physical RAM
    pub svc_host_split_optimised: Option<bool>,
    /// Foreground / accessibility shortcuts disabled (StickyKeys, ToggleKeys, FilterKeys)
    pub accessibility_shortcuts_disabled: Option<bool>,
    /// Menus open instantly (MenuShowDelay=0)
    pub instant_menu_delay: Option<bool>,
    /// Mouse acceleration off (1:1 movement)
    pub mouse_acceleration_disabled: Option<bool>,
    /// Autocorrect / spellcheck / text prediction disabled
    pub autocorrect_disabled: Option<bool>,
    /// Enthusiast mode (more details in Explorer copy dialog)
    pub enthusiast_mode_enabled: Option<bool>,
    /// JPEG wallpaper at 100% quality (Set JPEGImportQuality=100)
    pub wallpaper_full_quality: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct GpuTweaks {
    // AMD-specific
    pub amd_ulps_disabled: Option<bool>,
    pub amd_power_gating_disabled: Option<bool>,
    pub amd_video_clock_gating_disabled: Option<bool>,
    pub amd_aspm_disabled: Option<bool>,
    // NVIDIA-specific
    pub nvidia_dynamic_pstate_disabled: Option<bool>,
    pub nvidia_async_pstates_disabled: Option<bool>,
    // Intel-specific
    pub intel_async_flips_disabled: Option<bool>,
    pub intel_adaptive_vsync_disabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PowerTweaks {
    /// USB selective suspend disabled across all USB root hubs (MSPower_DeviceEnable)
    pub usb_selective_suspend_disabled: Option<bool>,
    /// CPU power throttling disabled (PowerThrottlingOff=1)
    pub cpu_throttling_disabled: Option<bool>,
    // Ultimate Performance plan handled via TweakSettings.power_plan = "ultimate"
    // (unified with Power Saver / Balanced / Performance to avoid two UIs).
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MaintenanceRunInfo {
    pub last_run_at: Option<String>,
    #[serde(default)]
    pub run_count: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RdpTweaks {
    /// TCP keep-alive + single-session-per-user on the RDP host
    pub keep_alive: Option<bool>,
    /// Removes disconnected/idle/connection session timeouts
    pub no_timeouts: Option<bool>,
    /// QoS DSCP 46 policies prioritise RDP traffic on TCP 3389
    pub qos_priority: Option<bool>,
    /// Server-enforced: signs out (not just disconnects) idle INCOMING sessions
    /// via HKLM Group Policy (MaxIdleTime + fResetBroken + MaxDisconnectionTime).
    pub incoming_idle_timeout_enabled: Option<bool>,
    /// Seconds before an idle incoming session is signed out (10–86400). Canonical field.
    pub incoming_idle_timeout_seconds: Option<u32>,
    /// @deprecated Minutes-based field kept for migration reads only.
    pub incoming_idle_timeout_minutes: Option<u32>,
    /// Dismount local VeraCrypt vaults when all incoming RDP sessions end.
    pub incoming_dismount_on_empty: Option<bool>,
    /// Sign off incoming RDP sessions when they become disconnected.
    pub incoming_sign_off_on_disconnect: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ServerTweaks {
    /// RDP visual effects are reapplied after logon and RemoteConnect
    pub persistent_rdp_animations: Option<bool>,
    /// Ctrl+Alt+Del no longer required at the logon screen (DisableCAD=1)
    pub ctrl_alt_del_disabled: Option<bool>,
    /// Logon screen does not prefill the previous username
    pub last_signed_in_user_hidden: Option<bool>,
    /// Machine-level lock after InactivityTimeoutSecs of console idle
    pub console_inactivity_lock: Option<bool>,
    /// Server-only: suppresses the shutdown "reason" dialog
    pub shutdown_tracker_disabled: Option<bool>,
    /// Server-only: Server Manager no longer launches at sign-in
    pub server_manager_at_logon_disabled: Option<bool>,
    /// Server-only: IE Enhanced Security Configuration turned off
    pub ie_enhanced_security_disabled: Option<bool>,
    /// WDigest pinned to 0 so LSASS holds no cleartext credentials
    pub wdigest_blocked: Option<bool>,
    /// LSASS runs as a protected process (RunAsPPL) — needs a reboot
    pub lsa_protection_enabled: Option<bool>,
    /// LmCompatibilityLevel=5 — NTLMv2 only, LM/NTLMv1 refused
    pub legacy_ntlm_blocked: Option<bool>,
    /// SMB signing required on both the server and client roles
    pub smb_signing_required: Option<bool>,
    /// SMBv1 protocol and optional feature removed
    pub smb1_disabled: Option<bool>,
    /// RemoteRegistry service set to Disabled
    pub remote_registry_disabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SecurityTweaks {
    pub defender_disabled: Option<bool>,
    pub windows_update_disabled: Option<bool>,
    pub uac_disabled: Option<bool>,
    pub usb_write_protect: Option<bool>,
    pub usb_storage_lockdown: Option<bool>,
    pub consumer_features_disabled: Option<bool>,
    /// Disables inbound Windows Remote Assistance invitations.
    pub remote_assistance_disabled: Option<bool>,
    /// Blocks anonymous enumeration of local Security Account Manager accounts.
    pub anonymous_sam_enumeration_blocked: Option<bool>,
    /// Virtualization-Based Security + Credential Guard disabled
    pub vbs_disabled: Option<bool>,
    /// Prevents automatic BitLocker device encryption
    pub bitlocker_auto_encrypt_disabled: Option<bool>,
    /// Disables Windows Platform Binary Table execution
    pub wpbt_disabled: Option<bool>,
    /// Disables SmartScreen web content evaluation
    pub smart_screen_disabled: Option<bool>,
    /// Bypasses TPM/CPU/RAM/Storage/SecureBoot checks for future upgrades
    pub oobe_bypass_enabled: Option<bool>,
    /// Disables Game DVR + App Capture
    pub game_dvr_disabled: Option<bool>,
    /// Firefox policy-based hardening (telemetry off, uBlock, strict tracking)
    pub firefox_hardening_enabled: Option<bool>,
    /// Brave hardening (P3A off, no rewards/wallet/VPN/AI chat)
    pub brave_hardening_enabled: Option<bool>,
    /// Chrome hardening (telemetry off, Privacy Sandbox off, extensions)
    pub chrome_hardening_enabled: Option<bool>,
    /// Edge hardening (telemetry off, bloat stripped, extensions)
    pub edge_hardening_enabled: Option<bool>,
    /// Universal extensions deployed to all detected browsers
    pub universal_extensions_deployed: Option<bool>,
    /// Browser extension auto-updates forced (Firefox policy ExtensionUpdate; Chromium force_installed extensions auto-update inherently)
    pub browser_auto_update_forced: Option<bool>,
    /// Copilot & AI components removed (APPX + IFEO + policies)
    pub copilot_ai_removed: Option<bool>,
    /// VSS / System Restore disabled (reducesSecurity — warn required)
    pub system_restore_off: Option<bool>,
    /// Windows Recall AI snapshot recording disabled
    pub recall_off: Option<bool>,
    /// Kernel crash dumps + WER disabled
    pub crash_dumps_off: Option<bool>,
    /// Clipboard history disabled
    pub clipboard_history_off: Option<bool>,
    /// Lock screen on resume + AC sleep disabled
    pub require_pw_on_resume: Option<bool>,
    /// Kernel DMA Protection opportunistic-enable (firmware IOMMU required)
    pub kernel_dma_protect: Option<bool>,
    /// Secure-shred overwrite passes (1–7). Default 1.
    pub shred_passes: Option<i64>,
    /// When true, SSD/NVMe targets are forced to 1 pass (no forensic gain from multi-pass on flash).
    pub shred_media_aware_enabled: Option<bool>,
    /// Wipe MFT-resident data region + file-slack on shredded files. Paid, irreversible, needsAdmin.
    pub shred_mft_slack_enabled: Option<bool>,
    /// RAM-spill control: hibernation off + fast-startup off + ClearPageFileAtShutdown=1. Free.
    pub ram_spill_control_enabled: Option<bool>,
    /// Feature 5: require BitLocker TPM+PIN on every boot (free, reversible).
    pub bitlocker_tpm_pin_enforce: Option<bool>,
    /// Anti-Acquisition: Microsoft vulnerable-driver blocklist enabled (paid, needsAdmin, reboot to apply).
    pub acquisition_driver_blocklist: Option<bool>,
    /// Anti-Acquisition: forensic/imaging tools blocked from launching via IFEO (paid, needsAdmin).
    pub forensic_tool_block: Option<bool>,
    /// Anti-Acquisition: lid close powers the machine fully off (powercfg lid-close
    /// action = Shut down, AC + DC) instead of sleeping, so FDE keys leave RAM
    /// before a seizure can exploit a suspended, key-in-RAM state. Reversible:
    /// disabling restores Windows' stock default (Sleep). Paid, needsAdmin.
    pub lid_close_power_off: Option<bool>,
    pub dep_enabled: Option<bool>,
    pub aslr_mandatory: Option<bool>,
    pub aslr_bottom_up: Option<bool>,
    pub cfg_enabled: Option<bool>,
    pub heap_integrity: Option<bool>,
    pub sehop_enabled: Option<bool>,
    pub asr_rules_enabled: Option<bool>,
    pub controlled_folder_access_enabled: Option<bool>,
    pub network_protection_enabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct OsTweaks {
    pub superfetch_disabled: Option<bool>,
    pub prefetch_disabled: Option<bool>,
    pub hibernation_disabled: Option<bool>,
    pub fast_startup_disabled: Option<bool>,
    pub ntfs_optimizations_enabled: Option<bool>,
    pub detailed_bsod_enabled: Option<bool>,
    /// Memory compression disabled (Disable-MMAgent -mc)
    pub memory_compression_disabled: Option<bool>,
    /// Foreground process priority boost (Win32PrioritySeparation=38)
    pub win32_priority_separation: Option<bool>,
    /// Desktop shell processes run at high CPU and I/O priority for every logon.
    pub desktop_shell_priority_enabled: Option<bool>,
    /// Service kill/hung app timeouts optimized for speed
    pub service_timeouts_optimized: Option<bool>,
    /// Reserved storage disabled (ShippedWithReserves=0)
    pub reserved_storage_disabled: Option<bool>,
    /// Disables Windows Automatic Maintenance and scheduled diagnostics execution.
    pub automatic_maintenance_disabled: Option<bool>,
    /// Enables the Win32 long-path opt-in (requires compatible applications).
    pub win32_long_paths_enabled: Option<bool>,
    /// Disables the SMB client bandwidth throttling behavior.
    pub smb_bandwidth_throttling_disabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BootKernelTweaks {
    /// Intel TSX enabled for improved transaction performance
    pub tsx_enabled: Option<bool>,
    /// First sign-in animation disabled
    pub first_logon_animation_disabled: Option<bool>,
    /// Startup sound disabled
    pub startup_sound_disabled: Option<bool>,
    /// Automatic restart sign-on disabled
    pub auto_restart_signon_disabled: Option<bool>,
    /// Auto-reboot after BSOD disabled
    pub auto_reboot_on_bsod_disabled: Option<bool>,
    /// Crash dump set to small memory dump (64KB)
    pub small_memory_dump_enabled: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UiTweaks {
    pub classic_context_menu: Option<bool>,
    pub file_extensions_visible: Option<bool>,
    pub hidden_files_visible: Option<bool>,
    pub gallery_home_removed: Option<bool>,
    pub bing_search_disabled: Option<bool>,
    pub background_apps_disabled: Option<bool>,
    pub notifications_disabled: Option<bool>,
    pub end_task_on_taskbar: Option<bool>,
    /// Fixes slow media folder loading (FolderType=NotSpecified)
    pub folder_type_discovery_disabled: Option<bool>,
    /// Removes " - Shortcut" text from shortcuts
    pub shortcut_suffix_removed: Option<bool>,
    /// Disables AutoPlay + AutoRun on all drives
    pub auto_play_disabled: Option<bool>,
    /// Always-on: Chat, Widgets, Meet Now, Task View, People, News hidden
    pub taskbar_debloated: Option<bool>,
    /// Always-on: Start menu recommendations disabled
    pub start_recommendations_disabled: Option<bool>,
    /// Disables low disk space warnings
    pub low_disk_check_disabled: Option<bool>,
    /// Explorer opens to "This PC" instead of Quick Access
    pub explorer_opens_this_pc: Option<bool>,
    /// Hides OneDrive/sync/ad notifications in Explorer
    pub sync_provider_notifications_hidden: Option<bool>,
    /// Disables transparency effects + minimize animation
    pub transparency_disabled: Option<bool>,
    /// Shows full path in Explorer title bar
    pub full_path_in_title_bar: Option<bool>,

    // ── Granular UI ────────────────────────────────────────────────────
    /// Show "This PC" icon on desktop
    pub desktop_icon_this_pc: Option<bool>,
    /// Show Recycle Bin on desktop
    pub desktop_icon_recycle_bin: Option<bool>,
    /// Show user profile folder on desktop
    pub desktop_icon_user_files: Option<bool>,
    /// Show Network icon on desktop
    pub desktop_icon_network: Option<bool>,
    /// Show Control Panel on desktop
    pub desktop_icon_control_panel: Option<bool>,
    /// Shortcut-arrow overlay icon removed (Shell Icons\29 blanked)
    pub shortcut_arrow_removed: Option<bool>,
    /// Snap-assist flyout (window snap suggestions) disabled
    pub snap_assist_flyout_disabled: Option<bool>,
    /// File Explorer compact-mode rows
    pub explorer_compact_mode: Option<bool>,
    /// File-selection checkboxes in Explorer (AutoCheckSelect)
    pub explorer_checkboxes_enabled: Option<bool>,
    /// Window shake-to-minimise (DisallowShaking=1 to disable)
    pub window_shake_disabled: Option<bool>,
    /// Show seconds in taskbar clock (ShowSecondsInSystemClock=1)
    pub clock_seconds_visible: Option<bool>,
    /// Windows Terminal's "defaultProfile" set to PowerShell 7 instead of Windows PowerShell 5.1
    pub power_shell7_default: Option<bool>,
}

// ── Network Settings (Desired State) ─────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct NetworkSettings {
    #[serde(default)]
    pub dns: DnsSettings,
    #[serde(default)]
    pub hosts: HostsSettings,
    #[serde(default)]
    pub firewall: FirewallSettings,
    #[serde(default)]
    pub vpn_kill_switch: VpnKillSwitchSettings,
    /// Rogue-AP detector policy and device-local trusted-network baseline.
    #[serde(default)]
    pub wifi_guard: WifiGuardSettings,
}

/// Wi-Fi Guard's policy is stored by Free so the private Pro sidecar can be
/// reconfigured after a restart. Network identifiers remain local: Fleet gets
/// only a coarse alert type when `report_to_fleet` is enabled.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WifiGuardSettings {
    pub enabled: Option<bool>,
    pub learning_window_secs: Option<u64>,
    pub learning_until: Option<String>,
    pub poll_interval_secs: Option<u64>,
    pub alert_debounce_secs: Option<u64>,
    pub baseline: Option<Vec<WifiGuardBaselineEntry>>,
    pub report_to_fleet: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WifiGuardBaselineEntry {
    pub ssid: String,
    pub bssids: Vec<String>,
    pub best_auth_strength: u8,
    pub ssid_hex: Option<String>,
    pub provenance: Option<String>,
    pub auth_algorithm: Option<u32>,
    pub cipher_algorithm: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DnsSettings {
    pub provider: Option<String>,
    pub ipv4_preference: Option<bool>,
    pub swiss_firewall_config: Option<SwissFirewallConfig>,
    pub control_d_filter_slug: Option<String>,
    /// Anti-censorship enforcement: when true, outbound plaintext DNS (port 53)
    /// is firewall-blocked so all name resolution is forced through the
    /// encrypted DoH resolver — the ISP/network can't transparently intercept,
    /// redirect, or censor lookups. Requires Encrypted DNS to be on. Free.
    pub censorship_protection: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SwissFirewallConfig {
    pub doh_id: Option<String>,
    pub device_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct HostsSettings {
    #[serde(default)]
    pub enabled_blocklists: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct FirewallSettings {
    pub lockdown_mode: Option<bool>,
    #[serde(default)]
    pub managed_rules: Vec<ManagedFirewallRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedFirewallRule {
    pub name: String,
    pub direction: String,
    pub action: String,
    pub protocol: String,
    pub port: Option<String>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct VpnKillSwitchSettings {
    /// When true, a VPN tunnel drop cuts all internet via the internet kill switch.
    pub armed: Option<bool>,
    /// Which tunnel to watch: "auto" (default) | "tailscale" | "protonvpn".
    pub provider: Option<String>,
    /// Poll cadence in seconds (default 5).
    pub poll_interval_secs: Option<u64>,
}

// ── Identity Settings ────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct IdentitySettings {
    #[serde(default)]
    pub branding: BrandingSettings,
    pub stealth_mode_enabled: Option<bool>,
    /// When true (or null/absent → treated as true by frontend), hides Server Apps from sidebar.
    pub hide_server_apps: Option<bool>,
    /// When true, hides WinCommander from Start Menu and Installed Apps where possible.
    pub hide_win_commander: Option<bool>,
    /// Global hotkey to peek at WinCommander while it is in hidden mode.
    /// Default "Ctrl+Shift+G". Only active when hide_win_commander is true.
    pub hide_win_commander_hotkey: Option<String>,
    /// When true, the Flows panel becomes visible in the sidebar. Default
    /// hidden — Flows is reserved for the upcoming multi-WinCommander
    /// admin orchestration and is opt-in from Settings.
    pub flows_enabled: Option<bool>,
    /// Operator consent for advanced mode. When true:
    ///   * The Investigator panel becomes visible in the sidebar.
    ///   * The dispatch-layer kill-switch is armed — Clear-* / Erase-* /
    ///     Remove-* / Reset-* PowerShell commands are refused so they
    ///     don't taint evidence (see license::is_advanced_mode).
    ///
    /// When false or absent, both effects are off. The user can flip this
    /// from Settings to step in/out of advanced mode without changing
    /// licence state.
    pub advanced_tools_enabled: Option<bool>,
    /// Pro-gated Settings switch for exposing the Dashboard Risk Matrix view.
    pub risk_matrix_enabled: Option<bool>,
    /// Exposes the Dashboard More Products view. Set from the first-run
    /// Agreement step or the Settings "More Products" switch. Not Pro-gated.
    pub more_products_enabled: Option<bool>,
    /// List of backend app IDs the user has chosen to hide from the OS
    /// (Start Menu, Installed Apps, etc.). Persisted here so the toggle
    /// in the Identity panel stays ON across restarts.
    /// IMPORTANT: This field MUST exist in the Rust struct or serde silently
    /// drops it on every save/load round-trip, making the toggle always reset.
    #[serde(default)]
    pub hide_backend_apps_list: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BrandingSettings {
    pub company_name: Option<String>,
    pub product_name: Option<String>,
    pub pc_name: Option<String>,
    pub manufacturer: Option<String>,
    pub support_url: Option<String>,
}

// ── App Management ───────────────────────────────────────────────────
// LEARNING: AppManagementSettings is used in BOTH ideal and current SystemState.
// - ideal.apps → admin intent (requiredApps, blockedApps, autoUpdate policy, etc.)
// - current.apps → actual PC state (edgeRemoved, onedriveRemoved) + inventory snapshot
// The inventory field is ONLY meaningful in `current` — it holds the persisted
// winget scan results so heartbeat can send cached data without re-shelling.
// Drift detection compares ideal.apps.requiredApps vs current.apps.inventory.manifestApps.

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AppManagementSettings {
    #[serde(default)]
    pub required_apps: Vec<String>,
    #[serde(default)]
    pub blocked_apps: Vec<String>,
    pub edge_removed: Option<bool>,
    pub onedrive_removed: Option<bool>,
    /// Microsoft Teams removed
    pub teams_removed: Option<bool>,
    /// List of removed APPX package family names
    #[serde(default)]
    pub removed_appx: Vec<String>,
    /// List of deprovisioned apps (prevents reinstall via updates)
    #[serde(default)]
    pub deprovisioned_appx: Vec<String>,

    // ── Admin Policy Fields (meaningful in `ideal` only) ──
    /// Should this PC auto-update all apps?
    #[serde(default)]
    pub auto_update: Option<bool>,
    /// Only auto-update manifest apps (not random installed software)?
    #[serde(default)]
    pub auto_update_manifest_only: Option<bool>,
    /// Per-version retry state for automatic package updates. Kept in
    /// `current.apps`: this is observed device state, not administrator intent.
    #[serde(default)]
    pub auto_update_attempts: std::collections::HashMap<String, AppAutoUpdateAttempt>,
    /// Lock specific apps to a version: { "Python.Python.3.12": "3.12.0" }
    #[serde(default)]
    pub pinned_versions: std::collections::HashMap<String, String>,
    /// How often to re-scan installed apps (minutes). Default 60.
    #[serde(default)]
    pub scan_interval_minutes: Option<u32>,

    // ── Inventory Snapshot (meaningful in `current` only) ──
    /// Persisted scan results from Get-AppInventory. Updated on startup + every scanInterval.
    #[serde(default)]
    pub inventory: Option<AppInventorySnapshot>,
}

/// Point-in-time snapshot of all apps on this PC.
/// Written to current.apps.inventory by the scan engine.
/// Sent to admin server via heartbeat (summary + pendingUpdates only for lightweight payload).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AppInventorySnapshot {
    /// When this scan was performed (ISO 8601)
    pub last_scan_at: String,
    /// How long the scan took in milliseconds (perf insight for admin)
    pub scan_duration_ms: Option<u64>,

    /// Apps from the WinCommander manifest catalog that are installed
    #[serde(default)]
    pub manifest_apps: Vec<ManifestAppEntry>,

    /// Apps installed on the PC but NOT in our manifest (admin needs visibility)
    #[serde(default)]
    pub other_apps: Vec<OtherAppEntry>,

    /// Flat list of all apps with pending updates (quick admin view)
    #[serde(default)]
    pub pending_updates: Vec<PendingUpdateEntry>,

    /// Critical dependency status (Encryption Engine, MeshVPN, etc.)
    #[serde(default)]
    pub essentials: EssentialAppsStatus,

    /// Pre-computed counts so admin dashboard doesn't count arrays
    #[serde(default)]
    pub summary: AppInventorySummary,
}

/// Durable retry state for one automatically updated package/version pair.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AppAutoUpdateAttempt {
    pub version: Option<String>,
    #[serde(default)]
    pub attempts: u8,
}

/// An app from the WinCommander manifest catalog
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManifestAppEntry {
    pub id: String,
    pub name: String,
    /// App description from the manifest catalog (for UI display)
    #[serde(default)]
    pub description: String,
    pub category: String,
    pub installed: bool,
    pub installed_version: Option<String>,
    pub latest_version: Option<String>,
    pub update_available: bool,
    /// Base64 PNG data URL extracted from the installed app's EXE icon.
    /// None when the app isn't installed or icon extraction failed.
    #[serde(default)]
    pub icon_data: Option<String>,
}

/// An installed app NOT in the WinCommander manifest
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OtherAppEntry {
    pub id: String,
    pub name: Option<String>,
    pub installed_version: Option<String>,
    pub latest_version: Option<String>,
    pub update_available: bool,
    #[serde(default)]
    pub icon_data: Option<String>,
}

/// An app with a pending update (for quick admin queries)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingUpdateEntry {
    pub id: String,
    pub name: Option<String>,
    pub installed_version: Option<String>,
    pub latest_version: Option<String>,
    /// Package source (e.g. "winget", "msstore")
    #[serde(default)]
    pub source: Option<String>,
    pub in_manifest: bool,
    /// Base64 PNG data URL extracted from the installed app's EXE icon.
    #[serde(default)]
    pub icon_data: Option<String>,
}

/// Status of critical dependencies
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct EssentialAppsStatus {
    #[serde(default)]
    pub mesh_vpn: MeshVPNEssentialInfo,
    #[serde(default)]
    pub productivity_engine: ProductivityEssentialInfo,
    #[serde(default)]
    pub winget: EssentialAppInfo,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct EssentialAppInfo {
    pub installed: bool,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct MeshVPNEssentialInfo {
    pub installed: bool,
    pub version: Option<String>,
    pub connected: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ProductivityEssentialInfo {
    pub installed: bool,
    pub running: Option<bool>,
}

/// Pre-computed summary counts for the admin dashboard
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AppInventorySummary {
    pub total_installed: u32,
    pub manifest_installed: u32,
    pub manifest_total: u32,
    pub manifest_missing: u32,
    pub other_installed: u32,
    pub updates_available: u32,
    pub essentials_ok: bool,
}

// ── Productivity ─────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ProductivitySettings {
    pub tracker_enabled: Option<bool>,
    pub exclude_afk: Option<bool>,
    pub default_range: Option<String>,
}

// ── Server Apps ──────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ServerAppsSettings {
    #[serde(default)]
    pub apps: Vec<ServerAppConfig>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerAppConfig {
    pub id: String,
    pub name: String,
    pub url: String,
    pub icon: String,
    /// Optional CSS injected into the webview to whitelabel the app (hide logos, rename headers, etc.)
    #[serde(default)]
    pub custom_css: Option<String>,
}

// ── Admin Policy ─────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PolicySettings {
    #[serde(default = "default_sync_mode")]
    pub sync_mode: String,
    pub admin_server_url: Option<String>,
    #[serde(default = "default_merge_strategy")]
    pub merge_strategy: String,
    #[serde(default)]
    pub locked_paths: Vec<String>,
    pub last_synced_at: Option<String>,
    pub master_config_version: Option<u32>,
    /// Enrollment generation the epoch floor above was recorded under. Epoch
    /// numbers restart per enrollment generation, so a lower epoch is only
    /// adoptable when it belongs to a different, confirmed generation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub master_config_generation: Option<String>,
    pub organization: Option<String>,
    /// Base64 Ed25519 public key of the Fleet server this device is managed by.
    /// When set, the device is "fleet-managed": every pushed config epoch MUST
    /// carry a valid signature from this key (anti-spoofing — see
    /// `apply_verified_admin_config`). When `None` the device is unmanaged and config
    /// applies as before (local trust).
    #[serde(default)]
    pub fleet_signing_key: Option<String>,
    /// P5 enrollment lock — set from the applied epoch's `managed` flag. When
    /// true, the in-app fleet Disconnect refuses without admin approval (a
    /// deterrent; a determined local admin can still uninstall — see the plan §8).
    #[serde(default)]
    pub managed: bool,
    /// Admin pin for `VaultSettings::mount_scope`, read by
    /// `MountScopeSelector.tsx`. Separate from `locked_paths` because that
    /// generic mechanism is only ever populated by `apply_admin_config` (a
    /// connected admin/Fleet server) — a standalone (`sync_mode:
    /// "standalone"`) box has no server to push that, but still has one
    /// administrator who needs to stop other signed-in users from flipping
    /// a shared vault to per-user scope. `None` = not pinned. Must exist
    /// here or patch_settings_cmd's round-trip drops it, same failure mode
    /// `mount_scope` itself already hit once (see its comment above).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_mount_scope: Option<String>,
}

impl Default for PolicySettings {
    fn default() -> Self {
        Self {
            sync_mode: default_sync_mode(),
            admin_server_url: None,
            merge_strategy: default_merge_strategy(),
            locked_paths: Vec::new(),
            last_synced_at: None,
            master_config_version: None,
            master_config_generation: None,
            organization: None,
            fleet_signing_key: None,
            managed: false,
            pinned_mount_scope: None,
        }
    }
}

fn default_sync_mode() -> String {
    "standalone".to_string()
}

fn default_merge_strategy() -> String {
    "merge".to_string()
}

// ═══════════════════════════════════════════════════════════════════════
// STORAGE ENGINE
// ═══════════════════════════════════════════════════════════════════════

static SETTINGS_CACHE: Mutex<Option<AppSettings>> = Mutex::new(None);
// Serialize persistence without making committed snapshot readers wait for I/O.
static SETTINGS_TRANSACTION_GATE: Mutex<()> = Mutex::new(());

/// Read only the last committed snapshot; never hydrate or contact the service.
pub(crate) fn cached_settings() -> Option<AppSettings> {
    SETTINGS_CACHE.lock().ok().and_then(|cache| cache.clone())
}

/// Test-only committed snapshot (defaults plus `edit`); restores on drop. Hold
/// `GLOBAL_STATE_TEST_LOCK` while one is alive.
#[cfg(test)]
pub(crate) struct TestSnapshot(Option<AppSettings>);

#[cfg(test)]
impl TestSnapshot {
    pub(crate) fn install(edit: impl FnOnce(&mut AppSettings)) -> Self {
        let mut next = create_default_settings();
        edit(&mut next);
        let mut cache = SETTINGS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        Self(cache.replace(next))
    }
}

#[cfg(test)]
impl Drop for TestSnapshot {
    fn drop(&mut self) {
        *SETTINGS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) = self.0.take();
    }
}
/// Inspect the committed toggle without hydrating or cloning the settings store.
#[allow(dead_code)] // not reached in every feature combination or build path
pub(crate) fn cached_advanced_tools_enabled() -> Option<bool> {
    SETTINGS_CACHE.lock().ok().and_then(|cache| {
        cache.as_ref().map(|settings| settings.ideal.identity.advanced_tools_enabled.unwrap_or(false))
    })
}

pub(crate) fn context_notification_preferences() -> Result<(bool, bool, String), String> {
    let value = personal_settings::read_notification_overlay()?;
    context_notification_preferences_from_value(&value)
        .map_err(|_| "notification_preferences_schema_invalid".to_string())
}

fn context_notification_preferences_from_value(
    value: &serde_json::Value,
) -> Result<(bool, bool, String), ()> {
    let app = value
        .get("app")
        .and_then(serde_json::Value::as_object)
        .ok_or(())?;
    let disabled = app
        .get("disableNativeNotifications")
        .and_then(serde_json::Value::as_bool)
        .ok_or(())?;
    let theme = app
        .get("theme")
        .and_then(serde_json::Value::as_str)
        .filter(|theme| matches!(*theme, "light" | "dark" | "system"))
        .ok_or(())?;
    let decoy = match app.get("decoyMode") {
        None | Some(serde_json::Value::Null) => false,
        Some(value) => {
            let decoy = value.as_object().ok_or(())?;
            match decoy.get("enabled") {
                None | Some(serde_json::Value::Null) => false,
                Some(value) => value.as_bool().ok_or(())?,
            }
        }
    };
    Ok((disabled, decoy, theme.to_string()))
}

#[path = "settings_window_policy.rs"]
mod window_policy;
pub(crate) use window_policy::WindowPolicy;

/// Last confirmed window-close policy survives an uncertain settings write.
pub(crate) fn cached_window_policy() -> Option<WindowPolicy> {
    window_policy::cached()
}

#[path = "settings_preload.rs"]
mod preload;
pub(crate) use preload::preload_settings;
#[cfg(windows)]
pub(crate) use preload::read_startup_calculator_lock;

#[cfg(test)]
#[path = "settings_concurrency_tests.rs"]
mod concurrency_tests;
#[cfg(test)]
#[path = "settings_live_personal_recovery_test.rs"]
mod live_personal_recovery_test;

fn generate_device_id() -> String {
    Uuid::new_v4().to_string()
}

/// Keep the device identity compatible with Fleet's Postgres-backed routes.
///
/// Older/imported settings can contain a blank or legacy non-UUID identifier.
/// Those values work until Fleet attempts a database-backed operation such as
/// remote file search or transfer, where `devices.device_id` is a UUID column.
/// Repair the local identity once while loading settings so every subsequent
/// enrollment, command, and transfer uses the same durable UUID.
fn ensure_valid_device_id(settings: &mut AppSettings) {
    if Uuid::parse_str(&settings.device_id).is_err() {
        settings.device_id = generate_device_id();
    }
}

fn now_iso8601() -> String {
    chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn compute_settings_hash(settings: &AppSettings) -> String {
    let json = serde_json::to_string(settings).unwrap_or_default();
    let mut hasher = Sha256::new();
    hasher.update(json.as_bytes());
    hex::encode(hasher.finalize())
}

fn get_app_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// Create default settings with a generated device ID.
pub(crate) fn create_default_settings() -> AppSettings {
    AppSettings {
        snapshot_revision: None,
        settings_version: SETTINGS_VERSION,
        app_version: get_app_version(),
        device_id: generate_device_id(),
        last_seen_at: now_iso8601(),
        created_at: now_iso8601(),
        app: AppPreferences::default(),
        ideal: SystemState::default(),
        current: SystemState::default(),
        policy: PolicySettings::default(),
    }
}

#[cfg(all(windows, any(test, feature = "experimental-settings-generation")))]
pub(crate) fn fresh_machine_settings() -> Result<serde_json::Value, String> {
    let value = serde_json::to_value(create_default_settings())
        .map_err(|_| "Could not create fresh machine settings".to_string())?;
    Ok(split_settings_value(value)?.0)
}

#[cfg(all(windows, feature = "experimental-settings-generation"))]
pub(crate) fn valid_fresh_machine_settings(value: &serde_json::Value) -> bool {
    value.get("deviceId").and_then(serde_json::Value::as_str)
        .is_some_and(|id| Uuid::parse_str(id).is_ok())
        && serde_json::from_value::<AppSettings>(value.clone()).is_ok()
}

#[cfg(all(test, windows, feature = "experimental-settings-generation"))]
#[test]
fn fresh_machine_readiness_rejects_missing_or_invalid_identity_and_schema() {
    let valid = fresh_machine_settings().unwrap();
    assert!(valid_fresh_machine_settings(&valid));
    let mut missing = valid.clone();
    missing.as_object_mut().unwrap().remove("deviceId");
    assert!(!valid_fresh_machine_settings(&missing));
    let mut invalid = valid.clone();
    invalid["deviceId"] = serde_json::json!("invalid");
    assert!(!valid_fresh_machine_settings(&invalid));
    let mut malformed = valid;
    malformed["policy"] = serde_json::json!("invalid");
    assert!(!valid_fresh_machine_settings(&malformed));
}

fn apply_runtime_defaults(settings: &mut AppSettings) {
    match settings.app.permanently_hidden_panels.as_mut() {
        Some(panels) => {
            // `sidecar` was the persisted ID of the retired System Records
            // panel. Drop it while loading older settings so visibility state
            // cannot keep referring to a route that no longer exists.
            panels.retain(|panel| panel != "sidecar");
        }
        None => {
            settings.app.permanently_hidden_panels = Some(
                DEFAULT_PERMANENTLY_HIDDEN_PANELS
                    .iter()
                    .map(|panel| panel.to_string())
                    .collect(),
            );
        }
    }
}

// ── Store-backed load (enc:v1: at rest via datastore) ─────────────────────

/// Parse a settings JSON value, applying schema migration if needed.
fn parse_and_migrate_json_val(json: serde_json::Value) -> Result<AppSettings, String> {
    let version = json
        .get("settingsVersion")
        .and_then(|v| v.as_u64())
        .unwrap_or(1) as u32;
    let mut final_json = if version < SETTINGS_VERSION {
        migrate_settings(json, version)
    } else {
        json
    };
    migrate_legacy_monitor_names(&mut final_json);
    normalize_file_search_result_limit(&mut final_json);
    let mut settings: AppSettings = serde_json::from_value(final_json)
        .map_err(|e| format!("Failed to deserialize settings: {e}"))?;
    ensure_valid_device_id(&mut settings);
    apply_runtime_defaults(&mut settings);
    Ok(settings)
}

fn scope_for_path(path: &str) -> Result<Option<SettingsScope>, String> {
    if path == "app" {
        return Ok(None);
    }
    if path.starts_with("app.") {
        return Ok(Some(
            if path == startup_scope::PATH || path == "app.updateChannel" {
                SettingsScope::Machine
            } else {
                SettingsScope::User
            },
        ));
    }
    if let Some((_, scope)) = ROOT_SETTINGS_SCOPE_TABLE
        .iter()
        .find(|(root_path, _)| *root_path == path)
    {
        return Ok(Some(*scope));
    }

    let Some((_, system_path)) = path.split_once('.') else {
        return Ok(None);
    };
    if !matches!(path.split('.').next(), Some("ideal") | Some("current")) {
        return Err(format!("Unclassified settings path: {path}"));
    }

    if let Some(rule) = settings_scope::SYSTEM_STATE_SCOPE_TABLE
        .iter()
        .find(|rule| rule.path == system_path)
    {
        return Ok(Some(rule.scope));
    }
    let descendant_scopes: std::collections::HashSet<_> = settings_scope::SYSTEM_STATE_SCOPE_TABLE
        .iter()
        .filter(|rule| rule.path.starts_with(&format!("{system_path}.")))
        .map(|rule| rule.scope)
        .collect();
    if descendant_scopes.len() == 1 {
        return Ok(descendant_scopes.into_iter().next());
    }
    if !descendant_scopes.is_empty() {
        return Ok(None);
    }
    Err(format!("Unclassified SystemState leaf: {system_path}"))
}

fn split_settings_value(
    value: serde_json::Value,
) -> Result<(serde_json::Value, serde_json::Value), String> {
    fn split(
        value: serde_json::Value,
        path: &str,
    ) -> Result<(Option<serde_json::Value>, Option<serde_json::Value>), String> {
        match (value, scope_for_path(path)?) {
            (value, Some(SettingsScope::Machine)) => Ok((Some(value), None)),
            (value, Some(SettingsScope::User)) => Ok((None, Some(value))),
            (serde_json::Value::Object(entries), None) => {
                let mut machine = serde_json::Map::new();
                let mut user = serde_json::Map::new();
                for (key, child) in entries {
                    let child_path = if path.is_empty() {
                        key.clone()
                    } else {
                        format!("{path}.{key}")
                    };
                    let (machine_child, user_child) = split(child, &child_path)?;
                    if let Some(value) = machine_child {
                        machine.insert(key.clone(), value);
                    }
                    if let Some(value) = user_child {
                        user.insert(key, value);
                    }
                }
                Ok((
                    (!machine.is_empty()).then_some(serde_json::Value::Object(machine)),
                    (!user.is_empty()).then_some(serde_json::Value::Object(user)),
                ))
            }
            (_, None) => Err(format!("Unclassified settings object: {path}")),
        }
    }

    let mut machine = serde_json::Map::new();
    let mut user = serde_json::Map::new();
    let serde_json::Value::Object(entries) = value else {
        return Ok((
            serde_json::Value::Object(machine),
            serde_json::Value::Object(user),
        ));
    };
    for (key, child) in entries {
        let (machine_child, user_child) = split(child, &key)?;
        if let Some(value) = machine_child {
            machine.insert(key.clone(), value);
        }
        if let Some(value) = user_child {
            user.insert(key, value);
        }
    }
    Ok((
        serde_json::Value::Object(machine),
        serde_json::Value::Object(user),
    ))
}

/// 3.6.0-3.6.9 persisted an explicit `[]` as the default, which the UI must
/// honour as a user choice. Reconcile a profile saved under an older default
/// once, on the raw overlay: after merging, machine-side defaults would mask
/// the missing revision.
fn reconcile_hidden_panel_defaults(overlay: &mut serde_json::Value) {
    let Some(app) = overlay
        .get_mut("app")
        .and_then(serde_json::Value::as_object_mut)
    else {
        return;
    };
    let revision = app
        .get("hiddenPanelDefaultsRevision")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    if revision >= u64::from(HIDDEN_PANEL_DEFAULTS_REVISION) {
        return;
    }
    if let Some(hidden) = app
        .get_mut("permanentlyHiddenPanels")
        .and_then(serde_json::Value::as_array_mut)
    {
        for (_, panels) in HIDDEN_PANEL_REVISIONS
            .iter()
            .filter(|(introduced, _)| u64::from(*introduced) > revision)
        {
            for panel in *panels {
                if !hidden.iter().any(|id| id.as_str() == Some(panel)) {
                    hidden.push(serde_json::json!(panel));
                }
            }
        }
    }
    app.insert(
        "hiddenPanelDefaultsRevision".to_string(),
        serde_json::json!(HIDDEN_PANEL_DEFAULTS_REVISION),
    );
}

fn merge_user_overlay(
    machine: AppSettings,
    mut overlay: serde_json::Value,
) -> Result<AppSettings, String> {
    startup_scope::remove_personal_choice(&mut overlay);
    reconcile_hidden_panel_defaults(&mut overlay);
    // A legacy or hand-edited per-user overlay cannot choose the shared
    // installer channel when settings are read back.
    if let Some(app) = overlay
        .get_mut("app")
        .and_then(serde_json::Value::as_object_mut)
    {
        app.remove("updateChannel");
    }
    normalize_file_search_result_limit(&mut overlay);
    let mut merged = serde_json::to_value(machine)
        .map_err(|error| format!("Failed to serialize machine settings: {error}"))?;
    merge_json(&mut merged, &overlay);
    parse_and_migrate_json_val(merged)
}

/// Normalize this legacy spelling before merging with canonical defaults or
/// snapshots, so the two serde aliases cannot become duplicate fields.
fn normalize_file_search_result_limit(value: &mut serde_json::Value) {
    if let Some(search) = value
        .pointer_mut("/app/fileSearch")
        .and_then(serde_json::Value::as_object_mut)
    {
        if let Some(legacy) = search.remove("result_limit") {
            search.entry("resultLimit".to_string()).or_insert(legacy);
        }
    }
}

fn load_legacy_user_settings_overlay() -> Result<Option<serde_json::Value>, String> {
    let Some(bytes) = crate::datastore::load_user_blob(
        USER_SETTINGS_FILENAME,
        USER_SETTINGS_MAX_PLAINTEXT_BYTES,
    )?
    else {
        return Ok(None);
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|error| format!("Failed to parse per-user settings: {error}"))
}

/// Some released v2 settings used `decoyTripwire`. Settings-version did not
/// change for that rename, so it must be normalized even for current-version
/// files before serde drops the unknown legacy field.
fn migrate_legacy_monitor_names(root: &mut serde_json::Value) {
    for state in ["ideal", "current"] {
        let Some(privacy) = root
            .get_mut(state)
            .and_then(serde_json::Value::as_object_mut)
            .and_then(|state| state.get_mut("privacy"))
            .and_then(serde_json::Value::as_object_mut)
        else {
            continue;
        };
        if !privacy.contains_key("decoyMonitor") {
            if let Some(legacy) = privacy.remove("decoyTripwire") {
                privacy.insert("decoyMonitor".to_string(), legacy);
            }
        }
    }
}

struct LoadedSettings {
    settings: AppSettings,
    machine_store_was_empty: bool,
    // A new machine snapshot must record its generated device identity.  A
    // legacy plaintext source also needs one normal migration commit.  Routine
    // launches deliberately do not write metadata while loading.
    initial_persistence_needed: bool,
}

fn initial_persistence_needed(
    machine_store_was_empty: bool,
    legacy_migration_needed: bool,
    personal_migration_needed: bool,
) -> bool {
    machine_store_was_empty || legacy_migration_needed || personal_migration_needed
}

/// Load settings from the encoded store. If the store section is absent,
/// check for a legacy plaintext settings.json and migrate it on first run.
fn load_settings_for_startup() -> Result<LoadedSettings, String> {
    legacy_migration::clear()?;
    crate::paths::migrate_user_data_layout()
        .map_err(|error| format!("User data migration: {error}"))?;
    let defaults = create_default_settings();
    let (default_machine, default_user_overlay) = split_settings_value(
        serde_json::to_value(&defaults)
            .map_err(|error| format!("Failed to serialize default settings: {error}"))?,
    )?;
    let stored = crate::datastore::load("settings")
        .map_err(|error| format!("Machine settings store: {error}"))?;
    let machine_store_was_empty = stored.as_object().is_some_and(|value| value.is_empty());
    let encrypted_machine_exists = !machine_store_was_empty;
    let mut legacy_user_overlay = None;
    let mut legacy_source = None;
    // Empty object = section file does not yet exist.
    let machine_value = if machine_store_was_empty {
        crate::paths::migrate_legacy_settings_if_required()
            .map_err(|error| format!("Legacy settings migration: {error}"))?;
        let legacy = crate::paths::user_settings_path()?;
        if crate::paths::legacy_settings_exist(&legacy)? {
            let (raw, source) = legacy_migration::read(&legacy)
                .map_err(|error| format!("Legacy settings: {error}"))?;
            if !raw.trim().is_empty() {
                let json: serde_json::Value = serde_json::from_str(&raw)
                    .map_err(|e| format!("Failed to parse legacy settings.json: {e}"))?;
                crate::log_message(
                    "info",
                    "[Settings] Migrating plaintext settings.json to encoded store",
                );
                let mut settings = parse_and_migrate_json_val(json)?;
                // A legacy profile's choice is not consent to change every account.
                settings.app.start_silently_at_sign_in = true;
                let (machine, user) =
                    split_settings_value(serde_json::to_value(settings).map_err(|error| {
                        format!("Failed to serialize legacy settings: {error}")
                    })?)?;
                legacy_user_overlay = Some(user);
                legacy_source = Some(source);
                machine
            } else {
                return Err("Legacy settings are empty; existing data preserved".into());
            }
        } else {
            default_machine
        }
    } else {
        // A pre-F1 machine blob contains every account's old preferences. Keep
        // only its machine partition; the user overlay below is defaults unless
        // this Windows profile already owns user-settings.dat.
        split_settings_value(stored)?.0
    };
    let machine = parse_and_migrate_json_val(machine_value)?;
    let loaded = personal_settings::load()
        .map_err(|error| format!("Personal settings: {error}"))?;
    let personal_overlay = loaded.value;
    let encrypted_personal_exists = personal_overlay.is_some();
    let legacy_migration_needed = legacy_source.is_some();
    if personal_overlay.is_none() && !loaded.safe_defaults {
        if let Some(source) = legacy_source {
            legacy_migration::remember(source)?;
        }
    }
    let user_overlay = personal_overlay
        .or(legacy_user_overlay)
        .unwrap_or(default_user_overlay);
    let mut settings = merge_user_overlay(machine, user_overlay)?;
    if loaded.safe_defaults {
        apply_personal_recovery_defaults(&mut settings);
    }
    if encrypted_machine_exists
        && encrypted_personal_exists
        && loaded.service_backed
        && !loaded.safe_defaults
        && !DECOY_MODE.load(std::sync::atomic::Ordering::Relaxed)
    {
        let (machine, user) = split_settings_value(
            serde_json::to_value(&settings)
                .map_err(|_| "Could not verify completed settings migration")?,
        )?;
        legacy_migration::resume_committed(&machine, &user);
    }
    Ok(LoadedSettings {
        settings,
        machine_store_was_empty,
        initial_persistence_needed: initial_persistence_needed(
            machine_store_was_empty,
            legacy_migration_needed,
            loaded.migration_persistence_needed,
        ),
    })
}


/// General cold readers need only the resolved snapshot.  Startup uses the
/// richer result above to make the one required first-run migration commit.
fn load_settings_from_store() -> Result<AppSettings, String> {
    load_settings_for_startup().map(|loaded| loaded.settings)
}

fn apply_personal_recovery_defaults(settings: &mut AppSettings) {
    // Preserve decoded machine PIN/policy, but don't invent the lost user's automation intent.
    settings.app.auto_heal = false;
    settings.app.auto_fix_all = false;
    settings.app.auto_update = false;
    settings.app.first_run_complete = true;
    settings.app.welcome_tour_pending = false;
    settings.app.flows.clear();
    settings.app.pro_flows.clear();
    settings.app.contingency = Default::default();
    settings.app.dead_mans_switch = None;
    settings.app.disable_native_notifications = true;
}

/// Read settings from disk, or create defaults if file doesn't exist.
pub fn read_settings() -> Result<AppSettings, String> {
    let res = (|| {
        if let Ok(guard) = SETTINGS_CACHE.lock() {
            if let Some(ref cached) = *guard {
                return Ok(cached.clone());
            }
        }

        // Serialize only the cold path.  Recheck after waiting because another
        // startup caller may have populated the cache while this call waited.
        let _transaction = SETTINGS_TRANSACTION_GATE
            .lock()
            .map_err(|_| "Settings initialization lock poisoned".to_string())?;
        if let Ok(guard) = SETTINGS_CACHE.lock() {
            if let Some(ref cached) = *guard {
                return Ok(cached.clone());
            }
        }

        let loaded = load_settings_for_startup()?;
        let mut settings = loaded.settings;
        settings.last_seen_at = now_iso8601();
        settings.app_version = get_app_version();

        // Routine settings reads must not write metadata.  A service-backed
        // personal write can wait on a service restart and previously held the
        // cold-read transaction until the renderer timed out. `last_seen_at`
        // remains current for this running session. The only exceptions are a
        // first install or required legacy migration: the generated machine
        // identity and readable legacy overlay must be committed once.
        if loaded.initial_persistence_needed
            && !DECOY_MODE.load(std::sync::atomic::Ordering::Relaxed)
        {
            // Another account/process may have initialized the machine store
            // after our first read. Re-read under the same cross-process lease
            // that guards the commit and adopt its PIN/policy before opening.
            if initialize_settings_under_lease(&settings, loaded.machine_store_was_empty)? {
                // Do not hold the machine lease across a potentially slow
                // personal-settings service read.
                settings = load_settings_from_store()?;
            }
        }
        settings.snapshot_revision = Some(Uuid::new_v4());
        *SETTINGS_CACHE
            .lock()
            .map_err(|_| "Settings cache lock poisoned".to_string())? = Some(settings.clone());
        window_policy::publish(&settings);
        crate::set_logging_enabled_flag(settings.app.logging_enabled.unwrap_or(true));

        Ok(settings)
    })();

    if let Err(ref e) = res {
        crate::log_message("error", &format!("[Settings] read_settings failed: {}", e));
    }
    res
}

fn initialize_settings_under_lease(settings: &AppSettings, initially_empty: bool) -> Result<bool, String> {
    let elevated = crate::process_privileges::current_process_elevation()?;
    let machine_writer = startup_scope::acquire_writer(
        elevated,
        crate::paths::current_user_install_uses_local_datastore(),
    )?;
    let stored = crate::datastore::load("settings")?;
    let (candidate, _) = split_settings_value(serde_json::to_value(settings)
        .map_err(|_| "Could not compare initial settings".to_string())?)?;
    if initial_snapshot_needs_reload(initially_empty, &stored, &candidate)? {
        return Ok(true);
    }
    if !personal_settings::initial_persistence_available() {
        // A temporary session cannot commit personal settings. Do not wait for
        // its service recovery while holding the machine writer lease.
        return initial_persistence_failure(initially_empty, machine_writer.is_some(), "Personal settings are temporarily unavailable");
    }
    if let Err(error) = write_settings_under_lease(settings, elevated, machine_writer.is_some()) {
        if personal_settings::is_conflict(&error) {
            return Ok(true);
        }
        crate::log_message(
            "warn",
            &format!("[Settings] initial settings persistence skipped: {error}"),
        );
        return initial_persistence_failure(initially_empty, machine_writer.is_some(), &error);
    }
    Ok(false)
}

fn initial_persistence_failure(initially_empty: bool, has_machine_lease: bool, reason: &str) -> Result<bool, String> {
    if initially_empty && has_machine_lease {
        return Err(format!("Initial machine settings could not be committed safely: {reason}"));
    }
    // Without a machine lease another process may have won during our attempt.
    // The caller reloads after this function has released any lease.
    Ok(!has_machine_lease)
}

fn initial_snapshot_needs_reload(initially_empty: bool, stored: &serde_json::Value, candidate: &serde_json::Value) -> Result<bool, String> {
    let empty_now = stored.as_object().is_some_and(|value| value.is_empty());
    if initially_empty {
        return Ok(!empty_now);
    }
    if empty_now {
        // A formerly existing security snapshot disappearing is not first run.
        return Err("Machine settings disappeared during startup".into());
    }
    machine_settings_changed(&split_settings_value(stored.clone())?.0, candidate)
}

/// Write settings via the app-data store (encoded at rest, atomic write).
fn write_settings_internal(settings: &AppSettings) -> Result<(), String> {
    // Anti-coercion backstop: while a decoy session is active, refuse EVERY
    // settings write at the single choke point all writers funnel through
    // (set_settings, import_settings, apply_admin_config, patch_settings, the
    // startup-PIN register/clear commands, flow/monitor persistence). A coerced
    // decoy session must never persist over — or erase — the real config, even
    // via a direct `invoke`. read_settings guards its own cold-read write so it
    // never trips this error.
    if DECOY_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        return Err("Settings are read-only in decoy mode.".to_string());
    }
    let elevated = crate::process_privileges::current_process_elevation()?;
    // All device-store writers share this lease from disk read through persistence.
    // A current-user install owns its local store; standard users of a machine
    // install only save their overlay and never need the protected lockfile.
    let machine_writer = startup_scope::acquire_writer(
        elevated,
        crate::paths::current_user_install_uses_local_datastore(),
    )?;
    capture_preferences::restrict_before_save(settings)?;
    write_settings_under_lease(settings, elevated, machine_writer.is_some())?;
    capture_preferences::publish(settings)
}

fn write_settings_under_lease(
    settings: &AppSettings,
    elevated: bool,
    machine_writer: bool,
) -> Result<(), String> {
    if is_decoy_mode() {
        return Err("Settings are read-only in decoy mode.".to_string());
    }
    let stored_machine = split_settings_value(crate::datastore::load("settings")?)?.0;
    // A current-user install can write its own machine partition without an
    // elevated token. The update channel still controls which installer all
    // users receive, so enforce approval here as well as in the dedicated UI
    // command; generic settings patches must not bypass it.
    let stored_channel = stored_machine
        .pointer("/app/updateChannel")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("stable");
    let requested_channel = match settings.app.update_channel {
        UpdateChannel::Stable => "stable",
        UpdateChannel::Beta => "beta",
    };
    if stored_channel != requested_channel && !elevated {
        return Err("Administrator approval is required to change the update channel.".into());
    }
    let cached_silent = SETTINGS_CACHE
        .lock()
        .map_err(|_| "Settings cache lock poisoned")?
        .as_ref()
        .map(|cached| cached.app.start_silently_at_sign_in);
    startup_scope::authorize_write(
        &stored_machine,
        settings.app.start_silently_at_sign_in,
        cached_silent,
        || Ok(elevated),
    )?;
    let value = serde_json::to_value(settings)
        .map_err(|e| format!("Failed to serialize settings: {}", e))?;
    let (machine, user) = split_settings_value(value)?;
    let machine_changed = machine_settings_changed(&stored_machine, &machine)?;
    if machine_changed && !machine_writer {
        return Err("Administrator privileges are required to change machine settings.".into());
    }
    // Check and hold the machine key before persisting the personal partition.
    let material = if machine_changed {
        Some(crate::datastore::settings_write_material()?)
    } else {
        None
    };
    legacy_migration::before_persistence(&machine, &user)?;
    let service_backed = personal_settings::save(&user)?;

    // A standard account must be able to persist its own overlay, but never
    // needs to rewrite the read-only machine blob when no device policy changed.
    // Compare partitions so user writes do not fail merely because ProgramData
    // is (correctly) protected.
    let res = if !machine_changed {
        Ok(())
    } else {
        crate::datastore::save_with_material(
            "settings",
            &machine,
            material.as_ref().ok_or("Settings key unavailable")?,
        )
        .map_err(|error| format!("Failed to persist machine-scoped settings: {error}"))
    };
    if let Err(ref e) = res {
        crate::log_message(
            "error",
            &format!("[Settings] write_settings_internal failed: {}", e),
        );
    }
    legacy_migration::after_persistence(res.is_ok() && service_backed, &machine, &user);
    res
}

fn machine_settings_changed(
    stored: &serde_json::Value,
    candidate: &serde_json::Value,
) -> Result<bool, String> {
    if stored.as_object().is_some_and(|value| value.is_empty()) {
        return Ok(true);
    }
    let normalized = parse_and_migrate_json_val(stored.clone())?;
    let (mut before, _) = split_settings_value(
        serde_json::to_value(normalized)
            .map_err(|_| "Could not compare machine settings".to_string())?,
    )?;
    let mut after = candidate.clone();
    // Reading a newer client must not require an ordinary user to rewrite machine metadata.
    for value in [&mut before, &mut after] {
        if let Some(object) = value.as_object_mut() {
            object.remove("appVersion");
        }
    }
    Ok(before != after)
}

/// Write full settings (public API).
pub fn write_settings(settings: &AppSettings) -> Result<(), String> {
    write_settings_with(settings, write_settings_internal)
}

fn write_settings_with(
    settings: &AppSettings,
    persist: impl FnOnce(&AppSettings) -> Result<(), String>,
) -> Result<(), String> {
    let _transaction = SETTINGS_TRANSACTION_GATE
        .lock()
        .map_err(|_| "Settings transaction lock poisoned".to_string())?;
    if is_decoy_mode() {
        return Err("Settings are read-only in decoy mode.".to_string());
    }
    let current = cached_settings().ok_or("Settings changed; reload before saving")?;
    if settings.snapshot_revision.is_none()
        || settings.snapshot_revision != current.snapshot_revision
    {
        return Err("Settings changed; reload before saving".into());
    }
    // 3.7.0 rollout: Group Policy / Fleet locks apply to this full-object write too (it is how the
    // startup PIN commands save), not only to the renderer's patch / replace / import.
    let settings = &local_write::enforce_policy_locks(&current, settings.clone())?;
    if let Err(error) = persist(settings) {
        // A transport timeout or later machine-store failure can follow a committed personal CAS.
        invalidate_cache_locked();
        return Err(error);
    }
    let mut committed = settings.clone();
    committed.snapshot_revision = Some(Uuid::new_v4());
    *SETTINGS_CACHE
        .lock()
        .map_err(|_| "Settings cache lock poisoned".to_string())? = Some(committed);
    window_policy::publish(settings);
    crate::set_logging_enabled_flag(settings.app.logging_enabled.unwrap_or(true));
    Ok(())
}

/// Invalidate in-memory cache (force re-read from disk).
#[allow(dead_code)]
pub fn invalidate_cache() {
    let _transaction = SETTINGS_TRANSACTION_GATE
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    invalidate_cache_locked();
}

fn invalidate_cache_locked() {
    if let Ok(mut guard) = SETTINGS_CACHE.lock() {
        *guard = None;
    }
}

// ═══════════════════════════════════════════════════════════════════════
// PARTIAL UPDATE — Deep-merge a JSON patch into settings
// ═══════════════════════════════════════════════════════════════════════

/// Apply a partial JSON patch to settings.
/// Only provided fields are updated (merge semantics).
/// A separate transaction gate protects the entire read-modify-write cycle.
pub fn patch_settings(patch: serde_json::Value) -> Result<AppSettings, String> {
    // Device identity probes must not hold the shared settings mutex on cold boot.
    let paid = crate::license::has_paid_entitlement();
    patch_settings_with(patch, paid, write_settings_internal, |old, new| {
        crate::flow_bridge::on_settings_written(old, new);
    })
}

fn prepare_calculator_lock(settings: &AppSettings, enabled: bool) -> Result<AppSettings, String> {
    if enabled && settings.ideal.privacy.startup_pin.real_hash.is_none() {
        return Err("Set a Real PIN before turning on the calculator lock.".into());
    }
    let mut updated = settings.clone();
    updated.ideal.privacy.startup_pin.enabled = Some(enabled);
    Ok(updated)
}

/// `RequireStartupPin` locks the startup-PIN switch on: a user cannot turn the lock off here.
fn prepare_calculator_lock_under_policy(settings: &AppSettings, enabled: bool) -> Result<AppSettings, String> {
    let updated = prepare_calculator_lock(settings, enabled)?;
    local_write::enforce_policy_locks(settings, updated)
}

pub(crate) fn set_calculator_lock_enabled(enabled: bool) -> Result<AppSettings, String> {
    mutate_settings_with(
        |settings| prepare_calculator_lock_under_policy(settings, enabled),
        crate::license::has_paid_entitlement(),
        write_settings_internal,
        crate::flow_bridge::on_settings_written,
    )
}

fn patch_settings_with(
    mut patch: serde_json::Value,
    paid: bool,
    persist: impl FnOnce(&AppSettings) -> Result<(), String>,
    notify: impl FnOnce(&serde_json::Value, &serde_json::Value),
) -> Result<AppSettings, String> {
    normalize_file_search_result_limit(&mut patch);
    mutate_settings_with(
        |settings| {
            let mut current =
                serde_json::to_value(settings).map_err(|e| format!("Serialization error: {e}"))?;
            merge_json(&mut current, &patch);
            serde_json::from_value(current).map_err(|e| format!("Failed to apply patch: {e}"))
        },
        paid,
        persist,
        notify,
    )
}

/// Keep authorization and persistence serialized while reads use the committed snapshot.
fn mutate_settings_with(
    prepare: impl FnOnce(&AppSettings) -> Result<AppSettings, String>,
    paid: bool,
    persist: impl FnOnce(&AppSettings) -> Result<(), String>,
    notify: impl FnOnce(&serde_json::Value, &serde_json::Value),
) -> Result<AppSettings, String> {
    mutate_settings_from(
        prepare,
        paid,
        || {
            let cached = SETTINGS_CACHE
                .lock()
                .map_err(|_| "Settings cache lock poisoned".to_string())?
                .clone();
            match cached {
                Some(cached) => Ok(cached),
                None => load_settings_from_store(),
            }
        },
        persist,
        notify,
    )
}

fn mutate_settings_from(
    prepare: impl FnOnce(&AppSettings) -> Result<AppSettings, String>,
    paid: bool,
    load: impl FnOnce() -> Result<AppSettings, String>,
    persist: impl FnOnce(&AppSettings) -> Result<(), String>,
    notify: impl FnOnce(&serde_json::Value, &serde_json::Value),
) -> Result<AppSettings, String> {
    let transaction = SETTINGS_TRANSACTION_GATE
        .lock()
        .map_err(|_| "Settings transaction lock poisoned".to_string())?;
    if is_decoy_mode() {
        return Err("Settings are read-only in decoy mode.".to_string());
    }
    let settings = load().inspect_err(|_error| {
        invalidate_cache_locked();
    })?;
    let mut updated = prepare(&settings)?;
    updated.last_seen_at = now_iso8601();
    let old_json = if paid {
        serde_json::to_value(&settings).ok()
    } else {
        None
    };
    if let Err(error) = persist(&updated) {
        // An error is not proof that neither store committed; reread before another mutation.
        invalidate_cache_locked();
        return Err(error);
    }
    updated.snapshot_revision = Some(Uuid::new_v4());
    *SETTINGS_CACHE
        .lock()
        .map_err(|_| "Settings cache lock poisoned".to_string())? = Some(updated.clone());
    window_policy::publish(&updated);
    crate::set_logging_enabled_flag(updated.app.logging_enabled.unwrap_or(true));
    drop(transaction);
    if let Some(old_json) = old_json {
        if let Ok(new_json) = serde_json::to_value(&updated) {
            notify(&old_json, &new_json);
        }
    }
    Ok(updated)
}

#[path = "settings_local_write.rs"]
mod local_write;

#[path = "settings_adoption.rs"]
mod adoption;

#[path = "settings_fleet_enrollment.rs"]
pub(crate) mod fleet_enrollment;

/// Deep merge: patch values override base values. Objects are merged recursively.
fn merge_json(base: &mut serde_json::Value, patch: &serde_json::Value) {
    match (base, patch) {
        (serde_json::Value::Object(base_map), serde_json::Value::Object(patch_map)) => {
            for (key, patch_val) in patch_map {
                let base_val = base_map
                    .entry(key.clone())
                    .or_insert(serde_json::Value::Null);
                merge_json(base_val, patch_val);
            }
        }
        (base, patch) => {
            *base = patch.clone();
        }
    }
}

// ═══════════════════════════════════════════════════════════════════════
// DRIFT DETECTION — Compare desired vs. actual
// ═══════════════════════════════════════════════════════════════════════

/// Computes a SHA-256 hash of the current settings for sync comparison.
pub fn get_settings_hash() -> Result<String, String> {
    let settings = read_settings()?;
    Ok(compute_settings_hash(&settings))
}

// ═══════════════════════════════════════════════════════════════════════
// ADMIN POLICY — Locked settings enforcement
// ═══════════════════════════════════════════════════════════════════════

/// Check if a setting path is locked by admin policy.
pub fn is_path_locked(path: &str) -> Result<bool, String> {
    let settings = read_settings()?;
    let path = canonical_file_search_result_limit_path(path);
    Ok(settings
        .policy
        .locked_paths
        .iter()
        .any(|p| path.starts_with(canonical_file_search_result_limit_path(p))))
}

/// Resolve the historical spelling only for comparisons. Signed policy paths
/// remain byte-for-byte unchanged in the settings snapshot.
fn canonical_file_search_result_limit_path(path: &str) -> &str {
    match path {
        "app.fileSearch.result_limit" => "app.fileSearch.resultLimit",
        _ => path,
    }
}

// ═══════════════════════════════════════════════════════════════════════
// EXPORT / IMPORT — For backup and admin distribution
// ═══════════════════════════════════════════════════════════════════════

/// Export current settings as a JSON string (for backup or admin review).
#[allow(dead_code)]
pub fn export_settings() -> Result<String, String> {
    let settings = read_settings()?;
    serde_json::to_string_pretty(&settings).map_err(|e| format!("Export failed: {}", e))
}

/// Import settings from a JSON string (for restore or admin push).
pub fn import_settings(json: &str) -> Result<AppSettings, String> {
    local_write::apply(local_write::Mutation::Import(json.to_string()))
}

// ═══════════════════════════════════════════════════════════════════════
// TAURI IPC COMMANDS
// ═══════════════════════════════════════════════════════════════════════

/// Get the full settings object.
#[tauri::command]
pub async fn get_settings(refresh_personal: Option<bool>) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        get_settings_sync_with_refresh(refresh_personal.unwrap_or(false))
    })
    .await
    .map_err(|error| format!("Settings task failed: {error}"))?
}

#[cfg(test)]
fn get_settings_sync() -> Result<serde_json::Value, String> {
    get_settings_sync_with_refresh(false)
}

fn get_settings_sync_with_refresh(recheck_locked: bool) -> Result<serde_json::Value, String> {
    let settings = if recheck_locked && !is_decoy_mode() {
        // Explicit picker/save readbacks must adopt the persisted service revision,
        // even when the running session is healthy. Never present cached defaults
        // as fresh reservations when the authenticated service cannot be read.
        reload_verified_settings_with(|| {
            let fresh = load_settings_from_store()?;
            if !personal_settings::persisted_service_available() {
                return Err("Personal settings could not be verified; refresh before choosing a drive letter".into());
            }
            Ok(fresh)
        })?
    } else {
        // Routine startup reads retain the existing bounded recovery cadence.
        if !is_decoy_mode() && personal_settings::session_needs_refresh(false) {
            let _transaction = SETTINGS_TRANSACTION_GATE
                .lock()
                .map_err(|_| "Settings transaction lock poisoned".to_string())?;
            if personal_settings::refresh_session_if_due(false) {
                invalidate_cache_locked();
            }
        }
        read_settings()?
    };
    let mut v =
        serde_json::to_value(&settings).map_err(|e| format!("Serialization error: {}", e))?;
    v["personalSettingsStatus"] = serde_json::to_value(personal_settings::status())
        .map_err(|_| "Could not encode personal settings status".to_string())?;
    Ok(v)
}

// The explicit read and publication share the same gate as all settings writes.
// A failed loader can have adopted a newer service revision before overlay validation.
// Drop the old cache so no subsequent writer combines that revision with old preferences.
fn reload_verified_settings_with(
    load: impl FnOnce() -> Result<AppSettings, String>,
) -> Result<AppSettings, String> {
    let _transaction = SETTINGS_TRANSACTION_GATE
        .lock()
        .map_err(|_| "Settings transaction lock poisoned".to_string())?;
    let mut fresh = match load() {
        Ok(fresh) => fresh,
        Err(error) => {
            invalidate_cache_locked();
            return Err(error);
        }
    };
    fresh.snapshot_revision = Some(Uuid::new_v4());
    *SETTINGS_CACHE
        .lock()
        .map_err(|_| "Settings cache lock poisoned".to_string())? = Some(fresh.clone());
    window_policy::publish(&fresh);
    crate::set_logging_enabled_flag(fresh.app.logging_enabled.unwrap_or(true));
    Ok(fresh)
}

/// Replace the full settings object.
#[tauri::command]
pub async fn set_settings(settings: serde_json::Value) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || set_settings_sync(settings))
        .await
        .map_err(|error| format!("Settings task failed: {error}"))?
}

fn set_settings_sync(settings: serde_json::Value) -> Result<serde_json::Value, String> {
    let updated = local_write::apply(local_write::Mutation::Replace(settings))?;
    serde_json::to_value(updated).map_err(|e| format!("Serialization error: {e}"))
}

/// While ON, all settings writes are refused (see patch_settings_cmd). Set by
/// the frontend when a decoy PIN unlocks the decoy view so a coerced decoy
/// session can never persist over the real configuration. In-memory only —
/// resets to OFF on relaunch, matching the frontend's in-memory AuthMode.
static DECOY_MODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(test)]
pub(crate) static GLOBAL_STATE_TEST_LOCK: Mutex<()> = Mutex::new(());

/// Enable/disable decoy read-only mode. Called from the calculator-gate auth
/// handler with `on = (mode == "decoy")`.
#[tauri::command]
pub fn set_decoy_mode(on: bool) {
    DECOY_MODE.store(on, std::sync::atomic::Ordering::Relaxed);
    // An organisation-only clipboard watch must not run in a decoy session.
    crate::paste_monitor::reconcile_watch_demand();
}

/// Whether a decoy session is currently active. Surfaces that the diagnostic
/// log must not be revealed (the in-app Error Center reads the log directly,
/// bypassing the frontend's decoy null-gate).
pub fn is_decoy_mode() -> bool {
    DECOY_MODE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether the floating desktop-alert overlay window is suppressed.
/// Reads from the settings cache — returns false if the cache is not yet warm.
pub fn is_native_notifications_disabled() -> bool {
    SETTINGS_CACHE
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|s| s.app.disable_native_notifications))
        .unwrap_or(false)
}

/// Patch settings with a partial JSON object (deep merge).
#[tauri::command]
pub async fn patch_settings_cmd(patch: serde_json::Value) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || patch_settings_cmd_sync(patch))
        .await
        .map_err(|error| format!("Settings task failed: {error}"))?
}

fn patch_settings_cmd_sync(patch: serde_json::Value) -> Result<serde_json::Value, String> {
    let updated = local_write::apply(local_write::Mutation::Patch(patch))?;
    serde_json::to_value(updated).map_err(|e| format!("Serialization error: {e}"))
}

#[tauri::command]
pub async fn adopt_current_state(patch: serde_json::Value) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        serde_json::to_value(adoption::apply(patch)?)
            .map_err(|error| format!("Serialization error: {error}"))
    })
    .await
    .map_err(|error| format!("Settings task failed: {error}"))?
}

/// Get a single setting value by dot-path (e.g., "privacy.telemetry.windowsDisabled").
#[tauri::command]
pub async fn get_setting(path: String) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || get_setting_sync(path))
        .await
        .map_err(|error| format!("Settings task failed: {error}"))?
}

pub(crate) fn get_setting_sync(path: String) -> Result<serde_json::Value, String> {
    let settings = read_settings()?;
    let json =
        serde_json::to_value(&settings).map_err(|e| format!("Serialization error: {}", e))?;

    let mut current = &json;
    for segment in path.split('.') {
        current = current
            .get(segment)
            .ok_or_else(|| format!("Setting path '{}' not found", path))?;
    }
    Ok(current.clone())
}

/// Get the settings hash for sync comparison.
#[tauri::command]
pub async fn get_settings_hash_cmd() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(get_settings_hash)
        .await
        .map_err(|error| format!("Settings task failed: {error}"))?
}

/// Get device identity info for registration/heartbeat.
#[tauri::command]
pub async fn get_device_identity() -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(get_device_identity_sync)
        .await
        .map_err(|error| format!("Settings task failed: {error}"))?
}

fn get_device_identity_sync() -> Result<serde_json::Value, String> {
    let settings = read_settings()?;
    Ok(serde_json::json!({
        "deviceId": settings.device_id,
        "appVersion": settings.app_version,
        "lastSeenAt": settings.last_seen_at,
        "createdAt": settings.created_at,
        "settingsHash": compute_settings_hash(&settings),
        "settingsVersion": settings.settings_version,
        "syncMode": settings.policy.sync_mode,
        "organization": settings.policy.organization,
        "masterConfigVersion": settings.policy.master_config_version,
    }))
}

/// Native-only policy ingestion. Renderer callers may request a native Fleet
/// refresh, but cannot select or replay an arbitrary policy envelope.
#[allow(clippy::too_many_arguments)]
fn verified_admin_epoch(
    config: serde_json::Value,
    locked_paths: Vec<String>,
    strategy: String,
    config_version: u32,
    signature: Option<String>,
    signer_key: Option<String>,
    target_kind: Option<String>,
    target_id: Option<String>,
    managed: Option<bool>,
) -> epoch_write::Epoch {
    epoch_write::Epoch {
        config,
        locked_paths,
        strategy,
        version: config_version,
        signature,
        signer_key,
        target_kind,
        target_id,
        managed: managed.unwrap_or(false),
        generation: None,
        floor_reset: false,
        keep_transaction_hash: None,
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn preview_verified_admin_config(
    config: serde_json::Value,
    locked_paths: Vec<String>,
    strategy: String,
    config_version: u32,
    signature: Option<String>,
    signer_key: Option<String>,
    target_kind: Option<String>,
    target_id: Option<String>,
    managed: Option<bool>,
) -> Result<AppSettings, String> {
    let epoch = verified_admin_epoch(
        config,
        locked_paths,
        strategy,
        config_version,
        signature,
        signer_key,
        target_kind,
        target_id,
        managed,
    );
    epoch_write::preflight(&epoch)
}

/// Verify that persisted desired settings match a signed equal-version epoch.
/// This does not establish that Windows or any monitor applied those settings.
pub(crate) fn recovery_signed_settings_readback(settings: &AppSettings, config: &wincmd_shared::fleet::ConfigEpoch) -> Result<bool, String> {
    let version=u32::try_from(config.version).map_err(|_| "Fleet policy version is outside the supported range")?;
    let epoch=verified_admin_epoch(config.config_json.clone(),config.locked_paths.clone(),"merge".into(),version,Some(config.signature.clone()),Some(config.signer_key.clone()),Some(config.target_kind.clone()),config.target_id.clone(),Some(config.managed));
    epoch_write::readback_equal(settings,&epoch)
}

pub(crate) fn read_settings_for_recovery_readback() -> Result<AppSettings, String> {
    if is_decoy_mode() { return Err("Recovery settings readback is unavailable in decoy mode".into()); }
    reload_verified_settings_with(|| {
        let fresh=load_settings_from_store()?;
        if !personal_settings::persisted_service_available() { return Err("Recovery settings readback is unavailable".into()); }
        Ok(fresh)
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_verified_admin_config(
    config: serde_json::Value,
    locked_paths: Vec<String>,
    strategy: String,
    config_version: u32,
    signature: Option<String>,
    signer_key: Option<String>,
    target_kind: Option<String>,
    target_id: Option<String>,
    managed: Option<bool>,
) -> Result<serde_json::Value, String> {
    let epoch = verified_admin_epoch(
        config,
        locked_paths,
        strategy,
        config_version,
        signature,
        signer_key,
        target_kind,
        target_id,
        managed,
    );
    commit_verified_epoch(epoch)
}

fn commit_verified_epoch(epoch: epoch_write::Epoch) -> Result<serde_json::Value, String> {
    let updated = epoch_write::apply(&epoch)?;
    crate::net_traffic_alert::reload_from_settings(&updated);
    // Open windows keep their own copy of settings, and the policy was adopted
    // behind their back: without this a pushed monitor switch waits for a restart.
    crate::flow_bridge::announce_settings_reload();
    // Never announce/relay an epoch that failed its local authority transaction.
    if let (Some(signature), Some(pinned)) = (
        epoch.signature.as_deref(),
        updated.policy.fleet_signing_key.as_deref(),
    ) {
        spawn_clipboard_guard_epoch_relay(
            &epoch.config,
            i64::from(epoch.version),
            &epoch.locked_paths,
            epoch.managed,
            epoch.target_kind.as_deref(),
            epoch.target_id.as_deref(),
            signature,
            pinned,
        );
    }
    serde_json::to_value(&updated).map_err(|e| format!("Serialization error: {e}"))
}

/// The enrollment generation a signed epoch belongs to, and whether the
/// caller has proved that generation's trust with the protected service
/// (which permits adopting an epoch number below the recorded floor of an
/// earlier generation).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EpochGeneration {
    pub generation: String,
    pub floor_reset: bool,
    /// SHA-256 of the epoch signature. On a floor reset, an unfinished Shield
    /// transaction for any OTHER signed epoch is void and is cleared in the
    /// same settings write that commits the epoch.
    pub epoch_hash: Option<String>,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn preview_verified_admin_config_in_generation(
    config: serde_json::Value,
    locked_paths: Vec<String>,
    strategy: String,
    config_version: u32,
    signature: Option<String>,
    signer_key: Option<String>,
    target_kind: Option<String>,
    target_id: Option<String>,
    managed: Option<bool>,
    binding: &EpochGeneration,
) -> Result<AppSettings, String> {
    let mut epoch = verified_admin_epoch(
        config, locked_paths, strategy, config_version, signature, signer_key, target_kind,
        target_id, managed,
    );
    epoch.generation = Some(binding.generation.clone());
    epoch.floor_reset = binding.floor_reset;
    epoch.keep_transaction_hash = binding.epoch_hash.clone();
    epoch_write::preflight(&epoch)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn apply_verified_admin_config_in_generation(
    config: serde_json::Value,
    locked_paths: Vec<String>,
    strategy: String,
    config_version: u32,
    signature: Option<String>,
    signer_key: Option<String>,
    target_kind: Option<String>,
    target_id: Option<String>,
    managed: Option<bool>,
    binding: &EpochGeneration,
) -> Result<serde_json::Value, String> {
    let mut epoch = verified_admin_epoch(
        config, locked_paths, strategy, config_version, signature, signer_key, target_kind,
        target_id, managed,
    );
    epoch.generation = Some(binding.generation.clone());
    epoch.floor_reset = binding.floor_reset;
    epoch.keep_transaction_hash = binding.epoch_hash.clone();
    commit_verified_epoch(epoch)
}

#[path = "settings_epoch_write.rs"]
mod epoch_write;

// ═══════════════════════════════════════════════════════════════════════
// CLIPBOARD GUARD / INK RECEIPT — verified-epoch subtree relay into svc
// (plan §4.4, §2.4 finding 1; task C6)
// ═══════════════════════════════════════════════════════════════════════
//
// Extends the epoch-verification pattern directly above
// (`apply_verified_admin_config`) rather than duplicating it: the
// `clipboardGuard`/`inkReceipt` subtrees ride the SAME signed
// `config_json` Privacy Shield uses for `privacy.privacyShield`, so
// signing, org/group/device scoping, `locked_paths`, and monotonic
// versioning are already proven by the time any code below ever runs.
//
// `commander-svc` — not Free — is the durable owner of the installed
// policy (plan §3): Free's job here is (1) a local sanity/health gate so
// a malformed subtree is visible without a live round trip, and (2)
// relaying the full verified epoch to svc over `\\.\pipe\wincmd-svc` so
// svc can independently re-verify it (plan §2.4 finding 1 / D-7's
// reasoning applied one hop further — svc must never trust "Free already
// checked it"). Free never trusts an unverified epoch's subtree, and an
// absent subtree is always "no change", never "disabled" — conflating
// those would let a truncated epoch silently turn a security feature off.

/// The `clipboardGuard` subtree of a verified epoch's `config_json` (plan
/// §4.4). Field shape mirrors `wincmd_clip_rules::Rule`/`RuleSetLimits`
/// exactly (same crate, same camelCase convention) so a rule that
/// validates in the fleet console can never re-parse differently here.
///
/// No `deny_unknown_fields`, matching `PrivacyShieldSettings` above: a
/// forward-compatible Fleet schema addition must not brick an older Free
/// client into reporting unhealthy.
///
/// Deliberately carries NO enable/disable field — plan §4.4 puts
/// `clipboard_guard_enabled` in `org_settings` (mirroring
/// `fleet_privacy_shield_enabled`) precisely so flipping it doesn't burn
/// an org-wide monotonic epoch version.
// `rules`/`limits` are never read after a successful parse — this type
// exists purely so `serde`'s (hand-written, for `RuleId`) `Deserialize`
// impls enforce the real shape (valid rule ids, closed enum values, ...)
// as a gate BEFORE relaying to svc. Only the Ok/Err outcome is used; the
// parsed value itself is intentionally discarded (see
// `parse_epoch_policy_subtrees`).
#[allow(dead_code)]
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClipboardGuardSubtree {
    rules: Vec<wincmd_clip_rules::Rule>,
    /// Overrides `wincmd_clip_rules::RuleSetLimits::default()` when
    /// present. Not enforced here — `compile()` against these limits is
    /// commander-svc's atomic-install step (plan §4.4) — only
    /// deserialized so a malformed override is caught as such rather than
    /// silently ignored.
    #[serde(default)]
    limits: Option<wincmd_clip_rules::RuleSetLimits>,
}

/// Structural-only gate for the `inkReceipt` epoch subtree. Ink Receipt's
/// concrete policy schema (managed destinations, printer classes, ticket
/// requirement, offline behaviour, failure stance, watermark template —
/// plan §5.3) belongs to commander-pro's policy resolver: a separately-
/// scoped, later workflow in the private repo that must verify the epoch
/// signature itself (D-7) rather than trust this relay. Inventing
/// field-level validation here would let this file drift out of sync with
/// whatever schema that workflow ships, so the only thing checked at this
/// layer is that a PRESENT `inkReceipt` value is at least JSON-object
/// shaped, not e.g. a bare string/number/array/null that could never be a
/// policy object.
fn ink_receipt_subtree_is_well_formed(value: &serde_json::Value) -> bool {
    value.is_object()
}

/// Whether one epoch subtree was present, and if so, whether it parsed.
/// `Absent` and `Malformed` are kept distinct everywhere in this module —
/// conflating "not mentioned" with "present but broken" is exactly the
/// hazard that would let a truncated epoch silently disable a security
/// feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SubtreeOutcome {
    /// The key was not present in `config_json` at all.
    Absent,
    /// Present and deserialized (clipboardGuard) or shape-checked
    /// (inkReceipt) successfully.
    Valid,
    /// Present but failed. Caller must keep whatever policy it already
    /// had and report unhealthy — never install nothing/blank in its
    /// place.
    Malformed,
}

/// Result of inspecting one verified epoch's `config_json` for the
/// `clipboardGuard` / `inkReceipt` subtrees.
#[derive(Debug, Clone, Copy)]
struct ParsedEpochSubtrees {
    clipboard_guard: SubtreeOutcome,
    content_rules: SubtreeOutcome,
    ink_receipt: SubtreeOutcome,
}

impl ParsedEpochSubtrees {
    /// Nothing new for svc to install — both subtrees absent. Distinct
    /// from "attempt a relay" so an epoch that never mentions either
    /// subtree behaves exactly as it always has.
    fn is_no_op(&self) -> bool {
        matches!(self.clipboard_guard, SubtreeOutcome::Absent)
            && matches!(self.content_rules, SubtreeOutcome::Absent)
            && matches!(self.ink_receipt, SubtreeOutcome::Absent)
    }

    /// At least one PRESENT subtree failed its shape check.
    fn any_malformed(&self) -> bool {
        matches!(self.clipboard_guard, SubtreeOutcome::Malformed)
            || matches!(self.content_rules, SubtreeOutcome::Malformed)
            || matches!(self.ink_receipt, SubtreeOutcome::Malformed)
    }
}

/// Inspect a verified epoch's `config_json` for the `clipboardGuard` and
/// `inkReceipt` subtrees. Pure — no I/O, no global state, no signature
/// re-check — so it is directly unit-testable. Callers MUST only invoke
/// this on a `config` whose epoch signature has already verified: this
/// function trusts that precondition and does not re-check it.
fn parse_epoch_policy_subtrees(config: &serde_json::Value) -> ParsedEpochSubtrees {
    let clipboard_guard = match config.get("clipboardGuard") {
        None => SubtreeOutcome::Absent,
        Some(v) => match serde_json::from_value::<ClipboardGuardSubtree>(v.clone()) {
            Ok(_) => SubtreeOutcome::Valid,
            Err(_) => SubtreeOutcome::Malformed,
        },
    };
    let content_rules = match config.get("contentRules") {
        None => SubtreeOutcome::Absent,
        Some(value) => match serde_json::from_value::<wincmd_clip_rules::ContentRulesSubtree>(value.clone()) {
            Ok(subtree) if wincmd_clip_rules::compile_content_rules(&subtree).is_ok() => SubtreeOutcome::Valid,
            _ => SubtreeOutcome::Malformed,
        },
    };
    let ink_receipt = match config.get("inkReceipt") {
        None => SubtreeOutcome::Absent,
        Some(v) => {
            if ink_receipt_subtree_is_well_formed(v) {
                SubtreeOutcome::Valid
            } else {
                SubtreeOutcome::Malformed
            }
        }
    };
    ParsedEpochSubtrees {
        clipboard_guard,
        content_rules,
        ink_receipt,
    }
}

/// Local, best-effort mirror of "did the most recently verified epoch's
/// Clipboard Guard / Ink Receipt subtrees parse, and did the relay to
/// commander-svc succeed" — plan §4.4's last-valid-retention rule,
/// applied at this layer. `commander-svc` is the durable owner of the
/// installed policy (plan §3); this only backs Free's own health surface.
/// A malformed subtree or an unreachable svc must never blank this back
/// to "never verified" — it simply stops advancing, exactly like svc
/// keeps its last-valid ruleset on a failed atomic install.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClipboardGuardEpochHealth {
    /// `false` after the most recent verified epoch's clipboardGuard or
    /// inkReceipt subtree failed to deserialize, or after a subsequent
    /// relay attempt to commander-svc failed or was rejected. An epoch
    /// whose subtrees were simply absent never flips this — "no change",
    /// never "unhealthy".
    pub healthy: bool,
    /// Highest epoch `policy_version` whose present subtree(s) all parsed
    /// AND relayed successfully. Held at its previous value across a
    /// malformed epoch or a failed relay — the "last known good" marker.
    pub last_valid_policy_version: Option<i64>,
}

impl Default for ClipboardGuardEpochHealth {
    fn default() -> Self {
        Self {
            healthy: true,
            last_valid_policy_version: None,
        }
    }
}

static CLIPBOARD_GUARD_EPOCH_HEALTH: Mutex<ClipboardGuardEpochHealth> =
    Mutex::new(ClipboardGuardEpochHealth {
        healthy: true,
        last_valid_policy_version: None,
    });

/// Snapshot of the current Clipboard Guard / Ink Receipt epoch-relay
/// health (see [`ClipboardGuardEpochHealth`]). Mirrors
/// `is_native_notifications_disabled`'s lock-and-default pattern above.
/// Not yet wired into any GUI/health surface — `#[allow(dead_code)]`
/// mirrors `export_settings`'s precedent above for a public accessor with
/// no in-tree caller yet (exercised directly by this module's tests).
#[allow(dead_code)]
pub fn clipboard_guard_epoch_health() -> ClipboardGuardEpochHealth {
    CLIPBOARD_GUARD_EPOCH_HEALTH
        .lock()
        .map(|g| *g)
        .unwrap_or_default()
}

/// The `svc.*` verb this module relays a verified epoch to (plan §4.3
/// caller 3, D-2). Classified `SessionHelper` in
/// `wincmd_shared::svc::classify_verb` — svc must independently
/// re-verify the signature before trusting anything in the payload.
const INSTALL_EPOCH_VERB: &str = "svc.policy.install_epoch";

/// Wire payload for [`INSTALL_EPOCH_VERB`]. Every field is exactly what
/// `wincmd_shared::fleet::EpochSigningInput` binds into the epoch
/// preimage, plus the signature and the pinned signer key Free just
/// verified against — so commander-svc can rebuild the IDENTICAL preimage
/// via `epoch_preimage` and call `verify_signature_b64` itself. This is
/// deliberate: svc must never trust "Free already checked it" — sending
/// anything less than the full signed material would make that
/// impossible.
///
/// Field names are snake_case, matching `wincmd_shared`/`fleet_proto`'s
/// backend-to-backend wire convention (e.g. `ClipboardEventReport`,
/// `Envelope::Request`) — NOT the camelCase this file uses for
/// `AppSettings`'s own on-disk/frontend JSON.
#[derive(Debug, Clone, Serialize)]
struct InstallEpochArgs {
    /// The epoch's monotonic version. svc must reject any value that is
    /// not strictly greater than what it already holds (plan §4.3).
    policy_version: i64,
    /// The FULL verified `config_json` — not just the clipboardGuard/
    /// inkReceipt subtrees. `epoch_preimage` signs over the whole config,
    /// so re-verifying a subtree in isolation is not possible; svc reads
    /// only the two subtrees it cares about back out of this.
    config: serde_json::Value,
    locked_paths: Vec<String>,
    managed: bool,
    target_kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_id: Option<String>,
    /// Base64 Ed25519 signature over `epoch_preimage(EpochSigningInput {
    /// version: policy_version, config: &config, locked_paths:
    /// &locked_paths, managed, target_kind: &target_kind, target_id:
    /// target_id.as_deref() })`.
    signature: String,
    /// Base64 Ed25519 public key Free verified `signature` against
    /// (`settings.policy.fleet_signing_key`) — svc pins/compares this the
    /// same way Free does, never trusting Free's verdict alone.
    signer_key: String,
}

/// Kick off the Clipboard Guard / Ink Receipt epoch-subtree handling for a
/// JUST-VERIFIED epoch. Call this ONLY from inside
/// `apply_verified_admin_config`'s `if let Some(pinned) = ...` branch, after
/// `verify_signature_b64` has already returned `true` — this function
/// does not itself re-check the signature, and reaching it on an
/// unverified epoch would defeat the entire "verify before use, always"
/// rule.
///
/// Fire-and-forget: spawns the actual parse+relay work on Tauri's
/// background runtime (matching every other detached task in this crate —
/// see e.g. `file_monitor.rs`) so a slow or absent
/// commander-svc can never block this Tauri command or the rest of the
/// config apply that follows it. Outcomes are only ever observable via
/// [`clipboard_guard_epoch_health`] afterward.
#[allow(clippy::too_many_arguments)]
fn spawn_clipboard_guard_epoch_relay(
    config: &serde_json::Value,
    policy_version: i64,
    locked_paths: &[String],
    managed: bool,
    target_kind: Option<&str>,
    target_id: Option<&str>,
    signature: &str,
    signer_key: &str,
) {
    let args = InstallEpochArgs {
        policy_version,
        config: config.clone(),
        locked_paths: locked_paths.to_vec(),
        managed,
        target_kind: target_kind.unwrap_or("org").to_string(),
        target_id: target_id.map(str::to_string),
        signature: signature.to_string(),
        signer_key: signer_key.to_string(),
    };
    tauri::async_runtime::spawn(async move {
        handle_clipboard_guard_epoch_subtrees(args).await;
    });
}

pub(crate) fn relay_committed_content_epoch(epoch: &wincmd_shared::fleet::ConfigEpoch) -> Result<(), String> {
    let settings=read_settings()?;
    if epoch.version != i64::from(settings.policy.master_config_version.unwrap_or(0)) { return Ok(()); }
    let pinned=settings.policy.fleet_signing_key.as_deref().ok_or("Fleet signing key is unavailable")?;
    let preimage=wincmd_shared::fleet::epoch_preimage(&wincmd_shared::fleet::EpochSigningInput {
        version:epoch.version,config:&epoch.config_json,locked_paths:&epoch.locked_paths,
        managed:epoch.managed,target_kind:&epoch.target_kind,target_id:epoch.target_id.as_deref(),
    });
    if epoch.signer_key != pinned || !wincmd_shared::fleet::verify_signature_b64(pinned,&preimage,&epoch.signature) {
        return Err("Fleet content epoch signature is invalid".into());
    }
    spawn_clipboard_guard_epoch_relay(&epoch.config_json,epoch.version,&epoch.locked_paths,epoch.managed,
        Some(&epoch.target_kind),epoch.target_id.as_deref(),&epoch.signature,pinned);
    Ok(())
}

/// Extend a JUST-VERIFIED epoch's handling with the Clipboard Guard / Ink
/// Receipt subtrees and relay to commander-svc over the real `wincmd-svc`
/// pipe. Only ever reachable from [`spawn_clipboard_guard_epoch_relay`] in
/// production — see that function's doc comment for the "verified before
/// use" precondition.
async fn handle_clipboard_guard_epoch_subtrees(args: InstallEpochArgs) {
    handle_clipboard_guard_epoch_subtrees_via(wincmd_shared::svc::SVC_PIPE_NAME, args).await;
    let _ = crate::paste_monitor::refresh_managed_clipboard_guard_rules().await;
}

/// Same as [`handle_clipboard_guard_epoch_subtrees`], but with the target
/// pipe name injectable so tests can point this at a private test pipe
/// instead of the real system service (mirrors
/// `commander-svc/src/pipe.rs`'s own integration-test pattern of a
/// `wincmd-svc-test-<suffix>` pipe name).
async fn handle_clipboard_guard_epoch_subtrees_via(pipe_name: &str, args: InstallEpochArgs) {
    let parsed = parse_epoch_policy_subtrees(&args.config);

    if parsed.is_no_op() {
        // Neither subtree was mentioned — behave exactly as this epoch
        // always has: no health change, no relay attempt.
        return;
    }

    if parsed.any_malformed() {
        // Keep last_valid_policy_version exactly where it was — do not
        // advance it, do not clear it — and report unhealthy. Skip the
        // relay entirely: commander-svc's own atomic install would reach
        // the identical parse failure on the identical bytes, so a round
        // trip could not accomplish anything but spend one.
        if let Ok(mut health) = CLIPBOARD_GUARD_EPOCH_HEALTH.lock() {
            health.healthy = false;
        }
        crate::log_message(
            "warn",
            "[ClipboardGuard] verified epoch's clipboardGuard/inkReceipt subtree failed to deserialize — keeping last-valid policy",
        );
        return;
    }

    // At least one subtree is present and parsed. Relay the FULL verified
    // epoch so commander-svc can independently re-verify (never trusting
    // that Free already did) and atomically install it.
    let policy_version = args.policy_version;
    match relay_epoch_to_svc(pipe_name, &args).await {
        Ok(()) => {
            if let Ok(mut health) = CLIPBOARD_GUARD_EPOCH_HEALTH.lock() {
                health.healthy = true;
                health.last_valid_policy_version = Some(policy_version);
            }
        }
        Err(reason) => {
            // svc absent, unreachable, or it rejected the epoch. Surface
            // as a health signal only — never touch
            // last_valid_policy_version, since the previous value is
            // still the best information available about what svc
            // actually has installed. Never panic here: an absent svc is
            // an expected runtime condition, not a bug.
            if let Ok(mut health) = CLIPBOARD_GUARD_EPOCH_HEALTH.lock() {
                health.healthy = false;
            }
            crate::log_message(
                "warn",
                &format!("[ClipboardGuard] epoch relay to commander-svc failed: {reason}"),
            );
        }
    }
}

/// Dial `pipe_name`, perform the `wincmd-svc` Hello handshake, send
/// [`INSTALL_EPOCH_VERB`], and report whether svc accepted the epoch.
///
/// Pipe name is a parameter (rather than hardcoding
/// `wincmd_shared::svc::SVC_PIPE_NAME` directly) purely so tests can point
/// this at a private test pipe instead of the real system service.
///
/// Never panics on a failure that is expected in production (svc absent,
/// svc rejects, pipe busy, timeout) — every step maps to `Err(String)`.
/// The error text is protocol-level only (connect/timeout/frame-shape
/// failures, or svc's own `error_kind`) — never rule names, patterns, or
/// clipboard text, so it is safe to log verbatim.
async fn relay_epoch_to_svc(pipe_name: &str, args: &InstallEpochArgs) -> Result<(), String> {
    let args_json =
        serde_json::to_value(args).map_err(|e| format!("args serialize failed: {e}"))?;
    crate::svc_client::call_via(pipe_name, INSTALL_EPOCH_VERB, args_json)
        .await
        .map(|_| ())
}

/// Check if a setting is locked by admin.
#[tauri::command]
pub fn is_setting_locked(path: String) -> Result<bool, String> {
    is_path_locked(&path)
}

/// Import settings from JSON string.
#[tauri::command]
pub fn import_settings_cmd(json: String) -> Result<serde_json::Value, String> {
    let updated = import_settings(&json)?;
    serde_json::to_value(&updated).map_err(|e| format!("Serialization error: {}", e))
}

// ═══════════════════════════════════════════════════════════════════════
// MIGRATION — Auto-upgrade settings schema across versions
// ═══════════════════════════════════════════════════════════════════════

/// Migrate settings JSON from an older version to the current version.
fn migrate_settings(mut root: serde_json::Value, from_version: u32) -> serde_json::Value {
    if from_version < 2 {
        // v1 → v2: Move system state fields under "ideal", add empty "current"
        if let Some(obj) = root.as_object_mut() {
            let mut ideal = serde_json::Map::new();
            let state_fields = [
                "privacy",
                "tweaks",
                "network",
                "identity",
                "apps",
                "productivity",
            ];
            for field in &state_fields {
                if let Some(val) = obj.remove(*field) {
                    ideal.insert(field.to_string(), val);
                }
            }
            obj.insert("ideal".to_string(), serde_json::Value::Object(ideal));
            obj.insert(
                "current".to_string(),
                serde_json::Value::Object(serde_json::Map::new()),
            );
            obj.insert(
                "settingsVersion".to_string(),
                serde_json::json!(SETTINGS_VERSION),
            );
        }
    }
    root
}

// ═══════════════════════════════════════════════════════════════════════
// CONVERGENCE ENGINE — Diff ideal vs current, map to commands
// ═══════════════════════════════════════════════════════════════════════

/// Flatten a nested JSON value into a HashMap of dot-paths → leaf values.
/// Skips null values and recursively descends into objects.
pub fn flatten_value(
    value: &serde_json::Value,
    prefix: &str,
) -> std::collections::HashMap<String, serde_json::Value> {
    let mut result = std::collections::HashMap::new();
    match value {
        serde_json::Value::Object(map) => {
            for (key, val) in map {
                let path = if prefix.is_empty() {
                    key.clone()
                } else {
                    format!("{}.{}", prefix, key)
                };
                result.extend(flatten_value(val, &path));
            }
        }
        serde_json::Value::Null => {
            // Skip nulls — null in ideal means "no preference"
        }
        _ => {
            result.insert(prefix.to_string(), value.clone());
        }
    }
    result
}

/// Reverse command map: given a settings dot-path and desired boolean value,
/// returns the PowerShell command that would achieve that state.
/// This is the exact INVERSE of backend.rs::get_settings_sync_patch().
pub fn get_convergence_command(path: &str, desired: bool) -> Option<&'static str> {
    match (path, desired) {
        // ── Privacy: Telemetry ───────────────────────────────────────
        ("privacy.telemetry.windowsDisabled", true) => Some("Disable-Telemetry"),
        ("privacy.telemetry.windowsDisabled", false) => Some("Enable-Telemetry"),
        ("privacy.telemetry.powershell7Disabled", true) => Some("Disable-Telemetry"),
        ("privacy.telemetry.powershell7Disabled", false) => Some("Enable-Telemetry"),
        ("privacy.telemetry.officeDisabled", true) => Some("Disable-Telemetry"),
        ("privacy.telemetry.officeDisabled", false) => Some("Enable-Telemetry"),
        ("privacy.telemetry.copilotDisabled", true) => Some("Disable-Copilot"),
        ("privacy.telemetry.copilotDisabled", false) => Some("Enable-Copilot"),
        ("privacy.telemetry.activityHistoryDisabled", true) => Some("Disable-ActivityHistory"),
        ("privacy.telemetry.activityHistoryDisabled", false) => Some("Enable-ActivityHistory"),
        ("privacy.telemetry.locationTrackingDisabled", true) => Some("Disable-LocationTracking"),
        ("privacy.telemetry.locationTrackingDisabled", false) => Some("Enable-LocationTracking"),
        ("privacy.telemetry.windowsSuggestionsDisabled", true) => {
            Some("Disable-WindowsSuggestions")
        }
        ("privacy.telemetry.windowsSuggestionsDisabled", false) => {
            Some("Enable-WindowsSuggestions")
        }

        // ── Privacy: Lock Screen ─────────────────────────────────────
        ("privacy.lockscreen.privacyDisabled", true) => Some("Disable-LockScreenPrivacy"),
        ("privacy.lockscreen.privacyDisabled", false) => Some("Enable-LockScreenPrivacy"),

        // ── Privacy: Setup Nags ──────────────────────────────────────
        ("privacy.setupCompletionNagsDisabled", true) => Some("Disable-SetupCompletionNags"),
        ("privacy.setupCompletionNagsDisabled", false) => Some("Enable-SetupCompletionNags"),

        // ── Privacy: Clipboard ───────────────────────────────────────
        ("privacy.clipboard.historyDisabled", true) => Some("Disable-ClipboardHistory"),
        ("privacy.clipboard.historyDisabled", false) => Some("Enable-ClipboardHistory"),
        ("privacy.clipboard.cloudSyncDisabled", true) => Some("Disable-CloudClipboardSync"),
        ("privacy.clipboard.cloudSyncDisabled", false) => Some("Enable-CloudClipboardSync"),

        // ── Privacy: Tracking ────────────────────────────────────────
        ("privacy.tracking.recentFilesDisabled", true) => Some("Disable-RecentFilesTracking"),
        ("privacy.tracking.recentFilesDisabled", false) => Some("Enable-RecentFilesTracking"),
        ("privacy.tracking.jumpListsDisabled", true) => Some("Disable-JumpLists"),
        ("privacy.tracking.jumpListsDisabled", false) => Some("Enable-JumpLists"),
        ("privacy.tracking.thumbnailCacheDisabled", true) => Some("Disable-ThumbnailCache"),
        ("privacy.tracking.thumbnailCacheDisabled", false) => Some("Enable-ThumbnailCache"),
        ("privacy.tracking.pagefileDisabled", true) => Some("Disable-Pagefile"),
        ("privacy.tracking.pagefileDisabled", false) => Some("Enable-Pagefile"),
        // privacy.tracking.rdpAutoEraseSchedule + eventLogAutoEraseSchedule
        // and privacy.clipboard.autoEraseSchedule were replaced by the
        // per-card auto-erase scheduler in Privacy Clean
        // (Set-AutoEraseSchedule). No mapping needed: those settings paths
        // are gone from the registry.

        // ── Privacy: Protection & Shield ─────────────────────────────
        ("privacy.privacyProtectionEnabled", true) => Some("Enable-PrivacyProtection"),
        ("privacy.privacyProtectionEnabled", false) => Some("Disable-PrivacyProtection"),

        // ── Tweaks: Security ─────────────────────────────────────────
        // Free reports this drift but never turns Defender off on its own;
        // only the interactive toggle can request it (forwarded to Pro).
        ("tweaks.security.defenderDisabled", true) => None,
        ("tweaks.security.defenderDisabled", false) => Some("Enable-WindowsDefender"),
        ("tweaks.security.windowsUpdateDisabled", true) => Some("Disable-WindowsUpdate"),
        ("tweaks.security.windowsUpdateDisabled", false) => Some("Enable-WindowsUpdate"),
        ("tweaks.security.uacDisabled", true) => Some("Disable-UAC"),
        ("tweaks.security.uacDisabled", false) => Some("Enable-UAC"),
        ("tweaks.security.usbWriteProtect", true) => Some("Enable-USBWriteProtect"),
        ("tweaks.security.usbWriteProtect", false) => Some("Disable-USBWriteProtect"),
        ("tweaks.security.usbStorageLockdown", true) => Some("Enable-USBStorageLockdown"),
        ("tweaks.security.usbStorageLockdown", false) => Some("Disable-USBStorageLockdown"),
        ("tweaks.security.lidClosePowerOff", true) => Some("Enable-LidClosePowerOff"),
        ("tweaks.security.lidClosePowerOff", false) => Some("Disable-LidClosePowerOff"),
        ("tweaks.security.consumerFeaturesDisabled", true) => Some("Disable-ConsumerFeatures"),
        ("tweaks.security.consumerFeaturesDisabled", false) => Some("Enable-ConsumerFeatures"),

        // ── Tweaks: OS ───────────────────────────────────────────────
        ("tweaks.os.superfetchDisabled", true) => Some("Disable-Superfetch"),
        ("tweaks.os.superfetchDisabled", false) => Some("Enable-Superfetch"),
        ("tweaks.os.prefetchDisabled", true) => Some("Disable-Prefetch"),
        ("tweaks.os.prefetchDisabled", false) => Some("Enable-Prefetch"),
        ("tweaks.os.hibernationDisabled", true) => Some("Disable-Hibernation"),
        ("tweaks.os.hibernationDisabled", false) => Some("Enable-Hibernation"),
        ("tweaks.os.fastStartupDisabled", true) => Some("Disable-FastStartup"),
        ("tweaks.os.fastStartupDisabled", false) => Some("Enable-FastStartup"),
        ("tweaks.os.ntfsOptimizationsEnabled", true) => Some("Enable-NTFSOptimizations"),
        ("tweaks.os.ntfsOptimizationsEnabled", false) => Some("Disable-NTFSOptimizations"),
        ("tweaks.os.detailedBsodEnabled", true) => Some("Enable-DetailedBSOD"),
        ("tweaks.os.detailedBsodEnabled", false) => Some("Disable-DetailedBSOD"),
        ("tweaks.os.automaticMaintenanceDisabled", true) => Some("Disable-AutomaticMaintenance"),
        ("tweaks.os.automaticMaintenanceDisabled", false) => Some("Enable-AutomaticMaintenance"),
        ("tweaks.os.win32LongPathsEnabled", true) => Some("Enable-Win32LongPaths"),
        ("tweaks.os.win32LongPathsEnabled", false) => Some("Disable-Win32LongPaths"),
        ("tweaks.os.smbBandwidthThrottlingDisabled", true) => {
            Some("Disable-SmbBandwidthThrottling")
        }
        ("tweaks.os.smbBandwidthThrottlingDisabled", false) => {
            Some("Enable-SmbBandwidthThrottling")
        }

        // ── Tweaks: Windows Server ───────────────────────────────────
        ("tweaks.server.persistentRdpAnimations", true) => Some("Enable-PersistentRdpAnimations"),
        ("tweaks.server.persistentRdpAnimations", false) => Some("Disable-PersistentRdpAnimations"),
        ("tweaks.server.ctrlAltDelDisabled", true) => Some("Disable-CtrlAltDelLogon"),
        ("tweaks.server.ctrlAltDelDisabled", false) => Some("Enable-CtrlAltDelLogon"),
        ("tweaks.server.lastSignedInUserHidden", true) => Some("Enable-HideLastSignedInUser"),
        ("tweaks.server.lastSignedInUserHidden", false) => Some("Disable-HideLastSignedInUser"),
        ("tweaks.server.consoleInactivityLock", true) => Some("Enable-ConsoleInactivityLock"),
        ("tweaks.server.consoleInactivityLock", false) => Some("Disable-ConsoleInactivityLock"),
        ("tweaks.server.shutdownTrackerDisabled", true) => Some("Disable-ShutdownEventTracker"),
        ("tweaks.server.shutdownTrackerDisabled", false) => Some("Enable-ShutdownEventTracker"),
        ("tweaks.server.serverManagerAtLogonDisabled", true) => {
            Some("Disable-ServerManagerAtLogon")
        }
        ("tweaks.server.serverManagerAtLogonDisabled", false) => {
            Some("Enable-ServerManagerAtLogon")
        }
        ("tweaks.server.ieEnhancedSecurityDisabled", true) => Some("Disable-IEEnhancedSecurity"),
        ("tweaks.server.ieEnhancedSecurityDisabled", false) => Some("Enable-IEEnhancedSecurity"),
        ("tweaks.server.wdigestBlocked", true) => Some("Block-WDigestCredentials"),
        ("tweaks.server.wdigestBlocked", false) => Some("Allow-WDigestCredentials"),
        ("tweaks.server.lsaProtectionEnabled", true) => Some("Enable-LsaProtection"),
        ("tweaks.server.lsaProtectionEnabled", false) => Some("Disable-LsaProtection"),
        ("tweaks.server.legacyNtlmBlocked", true) => Some("Block-LegacyNtlm"),
        ("tweaks.server.legacyNtlmBlocked", false) => Some("Allow-LegacyNtlm"),
        ("tweaks.server.smbSigningRequired", true) => Some("Enable-SmbSigningRequired"),
        ("tweaks.server.smbSigningRequired", false) => Some("Disable-SmbSigningRequired"),
        ("tweaks.server.smb1Disabled", true) => Some("Disable-Smb1Protocol"),
        ("tweaks.server.smb1Disabled", false) => Some("Enable-Smb1Protocol"),
        ("tweaks.server.remoteRegistryDisabled", true) => Some("Disable-RemoteRegistryService"),
        ("tweaks.server.remoteRegistryDisabled", false) => Some("Enable-RemoteRegistryService"),

        // ── Tweaks: UI ───────────────────────────────────────────────
        ("tweaks.ui.classicContextMenu", true) => Some("Enable-ClassicContextMenu"),
        ("tweaks.ui.classicContextMenu", false) => Some("Disable-ClassicContextMenu"),
        ("tweaks.ui.fileExtensionsVisible", true) => Some("Show-FileExtensions"),
        ("tweaks.ui.fileExtensionsVisible", false) => Some("Hide-FileExtensions"),
        ("tweaks.ui.hiddenFilesVisible", true) => Some("Show-HiddenFiles"),
        ("tweaks.ui.hiddenFilesVisible", false) => Some("Hide-HiddenFiles"),
        ("tweaks.ui.galleryHomeRemoved", true) => Some("Enable-RemoveGalleryHome"),
        ("tweaks.ui.galleryHomeRemoved", false) => Some("Disable-RemoveGalleryHome"),
        ("tweaks.ui.bingSearchDisabled", true) => Some("Disable-BingSearch"),
        ("tweaks.ui.bingSearchDisabled", false) => Some("Enable-BingSearch"),
        ("tweaks.ui.backgroundAppsDisabled", true) => Some("Disable-BackgroundApps"),
        ("tweaks.ui.backgroundAppsDisabled", false) => Some("Enable-BackgroundApps"),
        ("tweaks.ui.notificationsDisabled", true) => Some("Disable-Notifications"),
        ("tweaks.ui.notificationsDisabled", false) => Some("Enable-Notifications"),
        ("tweaks.ui.endTaskOnTaskbar", true) => Some("Enable-EndTaskOnTaskbar"),
        ("tweaks.ui.endTaskOnTaskbar", false) => Some("Disable-EndTaskOnTaskbar"),
        ("tweaks.ui.folderTypeDiscoveryDisabled", true) => Some("Disable-FolderTypeDiscovery"),
        ("tweaks.ui.folderTypeDiscoveryDisabled", false) => Some("Enable-FolderTypeDiscovery"),
        ("tweaks.ui.shortcutSuffixRemoved", true) => Some("Remove-ShortcutSuffix"),
        ("tweaks.ui.shortcutSuffixRemoved", false) => Some("Restore-ShortcutSuffix"),
        ("tweaks.ui.autoPlayDisabled", true) => Some("Disable-AutoPlay"),
        ("tweaks.ui.autoPlayDisabled", false) => Some("Enable-AutoPlay"),
        ("tweaks.ui.lowDiskCheckDisabled", true) => Some("Disable-LowDiskCheck"),
        ("tweaks.ui.lowDiskCheckDisabled", false) => Some("Enable-LowDiskCheck"),
        ("tweaks.ui.explorerOpensThisPc", true) => Some("Set-ExplorerOpensThisPC"),
        ("tweaks.ui.explorerOpensThisPc", false) => Some("Set-ExplorerOpensQuickAccess"),
        ("tweaks.performance.enthusiastModeEnabled", true) => Some("Enable-EnthusiastMode"),
        ("tweaks.performance.enthusiastModeEnabled", false) => Some("Disable-EnthusiastMode"),
        ("tweaks.ui.syncProviderNotificationsHidden", true) => {
            Some("Hide-SyncProviderNotifications")
        }
        ("tweaks.ui.syncProviderNotificationsHidden", false) => {
            Some("Show-SyncProviderNotifications")
        }
        ("tweaks.ui.transparencyDisabled", true) => Some("Disable-TransparencyEffects"),
        ("tweaks.ui.transparencyDisabled", false) => Some("Enable-TransparencyEffects"),
        ("tweaks.ui.fullPathInTitleBar", true) => Some("Enable-FullPathInTitleBar"),
        ("tweaks.ui.fullPathInTitleBar", false) => Some("Disable-FullPathInTitleBar"),
        ("tweaks.ui.desktopIconThisPc", true) => Some("Show-DesktopIconThisPc"),
        ("tweaks.ui.desktopIconThisPc", false) => Some("Hide-DesktopIconThisPc"),
        ("tweaks.ui.desktopIconRecycleBin", true) => Some("Show-DesktopIconRecycleBin"),
        ("tweaks.ui.desktopIconRecycleBin", false) => Some("Hide-DesktopIconRecycleBin"),
        ("tweaks.ui.clockSecondsVisible", true) => Some("Show-ClockSeconds"),
        ("tweaks.ui.clockSecondsVisible", false) => Some("Hide-ClockSeconds"),
        ("tweaks.ui.powerShell7Default", true) => Some("Enable-PowerShell7DefaultShell"),
        ("tweaks.ui.powerShell7Default", false) => Some("Disable-PowerShell7DefaultShell"),

        // ── Tweaks: Security (new) ───────────────────────────────────
        ("tweaks.security.vbsDisabled", true) => Some("Disable-VBS"),
        ("tweaks.security.vbsDisabled", false) => Some("Enable-VBS"),
        ("tweaks.security.bitlockerAutoEncryptDisabled", true) => {
            Some("Disable-BitLockerAutoEncrypt")
        }
        ("tweaks.security.bitlockerAutoEncryptDisabled", false) => {
            Some("Enable-BitLockerAutoEncrypt")
        }
        ("tweaks.security.wpbtDisabled", true) => Some("Disable-WPBT"),
        ("tweaks.security.wpbtDisabled", false) => Some("Enable-WPBT"),
        ("tweaks.security.smartScreenDisabled", true) => Some("Disable-SmartScreen"),
        ("tweaks.security.smartScreenDisabled", false) => Some("Enable-SmartScreen"),
        ("tweaks.security.oobeBypassEnabled", true) => Some("Set-OOBEBypass"),
        ("tweaks.security.oobeBypassEnabled", false) => Some("Clear-OOBEBypass"),
        ("tweaks.security.gameDvrDisabled", true) => Some("Disable-GameDVR"),
        ("tweaks.security.gameDvrDisabled", false) => Some("Enable-GameDVR"),
        ("tweaks.security.remoteAssistanceDisabled", true) => Some("Disable-RemoteAssistance"),
        ("tweaks.security.remoteAssistanceDisabled", false) => Some("Enable-RemoteAssistance"),
        ("tweaks.security.anonymousSamEnumerationBlocked", true) => {
            Some("Block-AnonymousSamEnumeration")
        }
        ("tweaks.security.anonymousSamEnumerationBlocked", false) => {
            Some("Allow-AnonymousSamEnumeration")
        }

        // ── Tweaks: OS (new) ─────────────────────────────────────────
        ("tweaks.os.memoryCompressionDisabled", true) => Some("Disable-MemoryCompression"),
        ("tweaks.os.memoryCompressionDisabled", false) => Some("Enable-MemoryCompression"),
        ("tweaks.os.win32PrioritySeparation", true) => Some("Set-Win32PrioritySeparation"),
        ("tweaks.os.win32PrioritySeparation", false) => Some("Reset-Win32PrioritySeparation"),
        ("tweaks.os.desktopShellPriorityEnabled", true) => Some("Set-DesktopShellPriority"),
        ("tweaks.os.desktopShellPriorityEnabled", false) => Some("Reset-DesktopShellPriority"),
        ("tweaks.os.serviceTimeoutsOptimized", true) => Some("Set-OptimizedTimeouts"),
        ("tweaks.os.serviceTimeoutsOptimized", false) => Some("Reset-OptimizedTimeouts"),
        ("tweaks.os.reservedStorageDisabled", true) => Some("Disable-ReservedStorage"),
        ("tweaks.os.reservedStorageDisabled", false) => Some("Enable-ReservedStorage"),

        // ── Tweaks: Boot & Kernel (new) ──────────────────────────────
        ("tweaks.bootKernel.tsxEnabled", true) => Some("Enable-TSX"),
        ("tweaks.bootKernel.tsxEnabled", false) => Some("Disable-TSX"),
        ("tweaks.bootKernel.firstLogonAnimationDisabled", true) => {
            Some("Disable-FirstLogonAnimation")
        }
        ("tweaks.bootKernel.firstLogonAnimationDisabled", false) => {
            Some("Enable-FirstLogonAnimation")
        }
        ("tweaks.bootKernel.startupSoundDisabled", true) => Some("Disable-StartupSound"),
        ("tweaks.bootKernel.startupSoundDisabled", false) => Some("Enable-StartupSound"),
        ("tweaks.bootKernel.autoRestartSignonDisabled", true) => Some("Disable-AutoRestartSignon"),
        ("tweaks.bootKernel.autoRestartSignonDisabled", false) => Some("Enable-AutoRestartSignon"),
        ("tweaks.bootKernel.autoRebootOnBsodDisabled", true) => Some("Disable-AutoRebootOnBSOD"),
        ("tweaks.bootKernel.autoRebootOnBsodDisabled", false) => Some("Enable-AutoRebootOnBSOD"),
        ("tweaks.bootKernel.smallMemoryDumpEnabled", true) => Some("Set-SmallMemoryDump"),
        ("tweaks.bootKernel.smallMemoryDumpEnabled", false) => Some("Reset-SmallMemoryDump"),

        // ── Tweaks: RDP stability ────────────────────────────────────
        ("tweaks.rdp.keepAlive", true) => Some("Enable-RdpKeepAlive"),
        ("tweaks.rdp.keepAlive", false) => Some("Disable-RdpKeepAlive"),
        ("tweaks.rdp.noTimeouts", true) => Some("Enable-RdpNoTimeouts"),
        ("tweaks.rdp.noTimeouts", false) => Some("Disable-RdpNoTimeouts"),
        ("tweaks.rdp.qosPriority", true) => Some("Enable-RdpQosPriority"),
        ("tweaks.rdp.qosPriority", false) => Some("Disable-RdpQosPriority"),

        // ── Privacy: Tracking (new) ──────────────────────────────────
        ("privacy.tracking.recallSnapshotsDisabled", true) => Some("Disable-RecallSnapshots"),
        ("privacy.tracking.recallSnapshotsDisabled", false) => Some("Enable-RecallSnapshots"),
        ("privacy.tracking.typingInsightsDisabled", true) => Some("Disable-TypingInsights"),
        ("privacy.tracking.typingInsightsDisabled", false) => Some("Enable-TypingInsights"),
        ("privacy.tracking.advertisingIdDisabled", true) => Some("Disable-AdvertisingID"),
        ("privacy.tracking.advertisingIdDisabled", false) => Some("Enable-AdvertisingID"),
        ("privacy.tracking.tailoredExperiencesDisabled", true) => {
            Some("Disable-TailoredExperiences")
        }
        ("privacy.tracking.tailoredExperiencesDisabled", false) => {
            Some("Enable-TailoredExperiences")
        }
        ("privacy.tracking.officeLoggingDisabled", true) => Some("Disable-OfficeLogging"),
        ("privacy.tracking.officeLoggingDisabled", false) => Some("Enable-OfficeLogging"),
        ("privacy.tracking.diagnosticEventTracingDisabled", true) => {
            Some("Disable-DiagnosticEventTracing")
        }
        ("privacy.tracking.diagnosticEventTracingDisabled", false) => {
            Some("Enable-DiagnosticEventTracing")
        }

        // ── Privacy: Tracking (Phase E hide-recent toggles) ──────────
        ("privacy.tracking.quickAccessRecentDisabled", true) => Some("Disable-QuickAccessRecent"),
        ("privacy.tracking.quickAccessRecentDisabled", false) => Some("Enable-QuickAccessRecent"),
        ("privacy.tracking.quickAccessFrequentDisabled", true) => {
            Some("Disable-QuickAccessFrequent")
        }
        ("privacy.tracking.quickAccessFrequentDisabled", false) => {
            Some("Enable-QuickAccessFrequent")
        }
        ("privacy.tracking.runMruDisabled", true) => Some("Disable-RunMRU"),
        ("privacy.tracking.runMruDisabled", false) => Some("Enable-RunMRU"),
        ("privacy.tracking.searchHistoryDisabled", true) => Some("Disable-SearchHistory"),
        ("privacy.tracking.searchHistoryDisabled", false) => Some("Enable-SearchHistory"),
        ("privacy.tracking.terminalHistoryDisabled", true) => Some("Disable-TerminalHistory"),
        ("privacy.tracking.terminalHistoryDisabled", false) => Some("Enable-TerminalHistory"),

        // ── Privacy: Internet Communication (new) ────────────────────
        ("privacy.internetCommunication.restrictedEnabled", true) => {
            Some("Disable-InternetCommunication")
        }
        ("privacy.internetCommunication.restrictedEnabled", false) => {
            Some("Enable-InternetCommunication")
        }

        // ── Network ──────────────────────────────────────────────────
        ("network.dns.ipv4Preference", true) => Some("Enable-IPv4Preference"),
        ("network.dns.ipv4Preference", false) => Some("Disable-IPv4Preference"),
        ("network.firewall.lockdownMode", true) => Some("Enable-LockdownMode"),
        ("network.firewall.lockdownMode", false) => Some("Disable-LockdownMode"),

        // ── Productivity ─────────────────────────────────────────────
        ("productivity.trackerEnabled", true) => Some("Start-ProductivityTracker"),
        ("productivity.trackerEnabled", false) => Some("Stop-ProductivityTracker"),

        _ => None,
    }
}

/// Represents a single drift between ideal and current state.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DriftItem {
    pub path: String,
    pub ideal_value: serde_json::Value,
    pub current_value: serde_json::Value,
    pub command: Option<String>,
}

/// Compare ideal vs current system state and return all drifts.
/// Only non-null ideal values that differ from current count as drift.
/// Also computes app compliance drift (requiredApps/blockedApps vs inventory).
pub fn compute_drift(settings: &AppSettings) -> Result<Vec<DriftItem>, String> {
    let ideal_json =
        serde_json::to_value(&settings.ideal).map_err(|e| format!("Serialize ideal: {}", e))?;
    let current_json =
        serde_json::to_value(&settings.current).map_err(|e| format!("Serialize current: {}", e))?;

    let ideal_flat = flatten_value(&ideal_json, "");
    let current_flat = flatten_value(&current_json, "");

    let mut drifts = Vec::new();

    // ── Standard boolean toggle drift (existing logic) ──
    for (path, ideal_val) in &ideal_flat {
        // Skip app inventory/policy fields from flat comparison — they're handled below
        if path.starts_with("apps.inventory.")
            || path.starts_with("apps.requiredApps.")
            || path.starts_with("apps.blockedApps.")
            || path.starts_with("apps.pinnedVersions.")
            || path.starts_with("apps.autoUpdate")
            || path.starts_with("apps.scanIntervalMinutes")
        {
            continue;
        }

        let current_val = current_flat
            .get(path)
            .cloned()
            .unwrap_or(serde_json::Value::Null);

        if *ideal_val != current_val {
            let command = ideal_val
                .as_bool()
                .and_then(|b| get_convergence_command(path, b))
                .map(String::from);

            drifts.push(DriftItem {
                path: path.clone(),
                ideal_value: ideal_val.clone(),
                current_value: current_val,
                command,
            });
        }
    }

    // ── App Compliance Drift ──
    // LEARNING: requiredApps/blockedApps are arrays, not booleans.
    // We can't use the flat value comparison — need to check each app ID
    // against the inventory snapshot in current.apps.inventory.
    if let Some(ref inventory) = settings.current.apps.inventory {
        // Build a set of installed app IDs from inventory
        let mut installed_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        for app in &inventory.manifest_apps {
            if app.installed {
                installed_ids.insert(app.id.clone());
            }
        }
        for app in &inventory.other_apps {
            installed_ids.insert(app.id.clone());
        }

        // Required apps: admin wants them installed, but they're not
        for required_id in &settings.ideal.apps.required_apps {
            if !installed_ids.contains(required_id) {
                drifts.push(DriftItem {
                    path: format!("apps.compliance.required.{}", required_id),
                    ideal_value: serde_json::json!("installed"),
                    current_value: serde_json::json!("missing"),
                    command: Some(format!("Install-WingetApps -AppIds {}", required_id)),
                });
            }
        }

        // Blocked apps: admin wants them gone, but they're installed
        for blocked_id in &settings.ideal.apps.blocked_apps {
            if installed_ids.contains(blocked_id) {
                drifts.push(DriftItem {
                    path: format!("apps.compliance.blocked.{}", blocked_id),
                    ideal_value: serde_json::json!("removed"),
                    current_value: serde_json::json!("installed"),
                    command: None, // Uninstall requires manual action or BCU
                });
            }
        }

        // Stale scan: inventory older than 24 hours
        if !inventory.last_scan_at.is_empty() {
            if let Ok(scan_time) = chrono::DateTime::parse_from_rfc3339(&inventory.last_scan_at) {
                let age = chrono::Utc::now().signed_duration_since(scan_time);
                if age.num_hours() > 24 {
                    drifts.push(DriftItem {
                        path: "apps.compliance.scanAge".to_string(),
                        ideal_value: serde_json::json!("fresh"),
                        current_value: serde_json::json!(format!("{}h old", age.num_hours())),
                        command: Some("Get-AppInventory".to_string()),
                    });
                }
            }
        }
    } else if !settings.ideal.apps.required_apps.is_empty()
        || !settings.ideal.apps.blocked_apps.is_empty()
    {
        // No inventory at all but admin has compliance requirements
        drifts.push(DriftItem {
            path: "apps.compliance.scanAge".to_string(),
            ideal_value: serde_json::json!("scanned"),
            current_value: serde_json::json!("never"),
            command: Some("Get-AppInventory".to_string()),
        });
    }

    Ok(drifts)
}

/// Get the drift report: list of all settings where ideal ≠ current.
#[tauri::command]
pub async fn get_drift_report() -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(get_drift_report_sync)
        .await
        .map_err(|error| format!("Settings task failed: {error}"))?
}

pub(crate) fn get_drift_report_sync() -> Result<serde_json::Value, String> {
    let settings = read_settings()?;
    let drifts = compute_drift(&settings)?;
    serde_json::to_value(&drifts).map_err(|e| format!("Serialization error: {}", e))
}

/// Update the current state from a probe result (called after Get-WCSystemProbe).
#[tauri::command]
pub async fn update_current_state(probe: serde_json::Value) -> Result<serde_json::Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let patch = serde_json::json!({"current": probe});
        let updated = patch_settings(patch)?;
        serde_json::to_value(&updated).map_err(|e| format!("Serialization error: {}", e))
    })
    .await
    .map_err(|error| format!("Settings task failed: {error}"))?
}

// ═══════════════════════════════════════════════════════════════════════
// DATASTORE SEAM — P0 stubs; P1 routes covert config through these
// ═══════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_search_result_limit_reads_legacy_snake_case_without_resetting_saved_choice() {
        let settings: FileSearchSettings = serde_json::from_value(serde_json::json!({
            "roots": [], "exclusions": [], "result_limit": 500
        }))
        .unwrap();
        assert_eq!(settings.result_limit, 500);
        let saved = serde_json::to_value(settings).unwrap();
        let restarted: FileSearchSettings = serde_json::from_value(saved).unwrap();
        assert_eq!(restarted.result_limit, 500);
    }

    #[test]
    fn file_search_result_limit_serializes_only_canonical_camel_case() {
        let settings = FileSearchSettings {
            result_limit: 1_000,
            ..FileSearchSettings::default()
        };
        let saved = serde_json::to_value(settings).unwrap();
        assert_eq!(saved["resultLimit"], 1_000);
        assert!(saved.get("result_limit").is_none());
    }

    #[test]
    fn file_search_result_limit_defaults_to_200_when_legacy_settings_omit_it() {
        let settings: FileSearchSettings = serde_json::from_value(serde_json::json!({
            "roots": [], "exclusions": []
        }))
        .unwrap();
        assert_eq!(settings.result_limit, 200);
        assert_eq!(FileSearchSettings::default().result_limit, 200);
    }

    #[test]
    fn file_search_result_limit_legacy_overlay_overrides_canonical_machine_defaults() {
        let settings = merge_user_overlay(
            create_default_settings(),
            serde_json::json!({"app": {"fileSearch": {"result_limit": 500}}}),
        )
        .unwrap();
        assert_eq!(settings.app.file_search.result_limit, 500);
    }

    #[test]
    fn file_search_result_limit_canonical_overlay_wins_when_both_spellings_exist() {
        let settings = merge_user_overlay(
            create_default_settings(),
            serde_json::json!({"app": {"fileSearch": {"result_limit": 500, "resultLimit": 50}}}),
        )
        .unwrap();
        assert_eq!(settings.app.file_search.result_limit, 50);
    }

    #[test]
    fn file_search_result_limit_machine_load_and_legacy_patch_keep_the_selected_value() {
        let mut persisted = serde_json::to_value(create_default_settings()).unwrap();
        let search = persisted["app"]["fileSearch"].as_object_mut().unwrap();
        search.remove("resultLimit");
        search.insert("result_limit".into(), serde_json::json!(1_000));
        let settings = parse_and_migrate_json_val(persisted).unwrap();
        assert_eq!(settings.app.file_search.result_limit, 1_000);

        let mut snapshot = serde_json::to_value(settings).unwrap();
        let mut patch =
            serde_json::json!({"app": {"fileSearch": {"result_limit": 500, "resultLimit": 50}}});
        normalize_file_search_result_limit(&mut patch);
        merge_json(&mut snapshot, &patch);
        let settings = parse_and_migrate_json_val(snapshot).unwrap();
        assert_eq!(settings.app.file_search.result_limit, 50);
    }

    #[test]
    fn only_first_run_or_legacy_migration_requires_a_cold_read_commit() {
        assert!(initial_persistence_needed(true, false, false));
        assert!(initial_persistence_needed(false, true, false));
        assert!(initial_persistence_needed(false, false, true));
        assert!(initial_persistence_needed(true, true, true));
        assert!(!initial_persistence_needed(false, false, false));
    }

    #[test]
    fn second_first_launch_adopts_committed_pin_and_policy_without_writing() {
        let mut winner = create_default_settings();
        winner.ideal.privacy.startup_pin.enabled = Some(true);
        winner.ideal.privacy.startup_pin.real_hash = Some("committed-pin-hash".into());
        winner.policy.managed = true;
        let (machine, _) = split_settings_value(serde_json::to_value(&winner).unwrap()).unwrap();
        let (stale, _) = split_settings_value(serde_json::to_value(create_default_settings()).unwrap()).unwrap();
        assert!(initial_snapshot_needs_reload(true, &machine, &stale).unwrap());
        let actual = parse_and_migrate_json_val(machine).unwrap();
        assert_eq!(actual.ideal.privacy.startup_pin.enabled, Some(true));
        assert_eq!(actual.ideal.privacy.startup_pin.real_hash.as_deref(), Some("committed-pin-hash"));
        assert!(actual.policy.managed);
    }

    #[test]
    fn disappearing_existing_machine_settings_fail_closed() {
        let (candidate, _) = split_settings_value(serde_json::to_value(create_default_settings()).unwrap()).unwrap();
        assert!(initial_snapshot_needs_reload(false, &serde_json::json!({}), &candidate).is_err());
        assert!(!initial_snapshot_needs_reload(true, &serde_json::json!({}), &candidate).unwrap());
    }

    #[test]
    fn failed_first_machine_commit_does_not_open_with_uncommitted_defaults() {
        assert!(initial_persistence_failure(true, true, "write denied").is_err());
        assert!(initial_persistence_failure(true, false, "write denied").unwrap());
        assert!(!initial_persistence_failure(false, true, "write denied").unwrap());
    }

    #[test]
    fn explorer_setup_defaults_have_reversible_convergence_commands() {
        let mappings = [
            (
                "tweaks.ui.syncProviderNotificationsHidden",
                "Hide-SyncProviderNotifications",
                "Show-SyncProviderNotifications",
            ),
            (
                "tweaks.performance.enthusiastModeEnabled",
                "Enable-EnthusiastMode",
                "Disable-EnthusiastMode",
            ),
            (
                "tweaks.ui.desktopIconThisPc",
                "Show-DesktopIconThisPc",
                "Hide-DesktopIconThisPc",
            ),
            (
                "tweaks.ui.desktopIconRecycleBin",
                "Show-DesktopIconRecycleBin",
                "Hide-DesktopIconRecycleBin",
            ),
            (
                "tweaks.ui.clockSecondsVisible",
                "Show-ClockSeconds",
                "Hide-ClockSeconds",
            ),
            (
                "tweaks.ui.explorerOpensThisPc",
                "Set-ExplorerOpensThisPC",
                "Set-ExplorerOpensQuickAccess",
            ),
        ];

        for (path, enable_command, disable_command) in mappings {
            assert_eq!(get_convergence_command(path, true), Some(enable_command));
            assert_eq!(get_convergence_command(path, false), Some(disable_command));
        }
    }

    #[test]
    fn silent_sign_in_is_restored_from_the_machine_partition() {
        for silent in [false, true] {
            let mut original = create_default_settings();
            original.app.start_silently_at_sign_in = silent;
            let (machine, personal) =
                split_settings_value(serde_json::to_value(original).unwrap()).unwrap();
            assert_eq!(machine["app"]["startSilentlyAtSignIn"], silent);
            assert!(personal["app"].get("startSilentlyAtSignIn").is_none());
            let machine = parse_and_migrate_json_val(machine).unwrap();
            assert_eq!(machine.app.start_silently_at_sign_in, silent);
            let restored = merge_user_overlay(machine, personal).unwrap();
            assert_eq!(restored.app.start_silently_at_sign_in, silent);
        }
    }

    #[test]
    fn beta_channel_is_machine_scoped_and_old_settings_default_to_stable() {
        let old: AppPreferences = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(old.update_channel, UpdateChannel::Stable);
        let mut settings = create_default_settings();
        settings.app.update_channel = UpdateChannel::Beta;
        let (machine, personal) =
            split_settings_value(serde_json::to_value(settings).unwrap()).unwrap();
        assert_eq!(machine["app"]["updateChannel"], "beta");
        assert!(personal["app"].get("updateChannel").is_none());
        let restored =
            merge_user_overlay(parse_and_migrate_json_val(machine).unwrap(), personal).unwrap();
        assert_eq!(restored.app.update_channel, UpdateChannel::Beta);
        let with_stale_user_choice = merge_user_overlay(
            restored,
            serde_json::json!({ "app": { "updateChannel": "stable" } }),
        )
        .unwrap();
        assert_eq!(
            with_stale_user_choice.app.update_channel,
            UpdateChannel::Beta
        );
    }

    #[test]
    fn silent_sign_in_preserves_existing_installations_and_round_trips_the_explicit_choice() {
        assert!(AppPreferences::default().start_silently_at_sign_in);
        for old_preferences in [
            serde_json::json!({}),
            serde_json::json!({"startMinimized": false}),
            serde_json::json!({"startMinimized": true}),
        ] {
            let parsed: AppPreferences = serde_json::from_value(old_preferences).unwrap();
            assert!(parsed.start_silently_at_sign_in);
        }
        for silent in [false, true] {
            let parsed: AppPreferences = serde_json::from_value(serde_json::json!({
                "startMinimized": false,
                "startSilentlyAtSignIn": silent
            }))
            .unwrap();
            assert_eq!(parsed.start_silently_at_sign_in, silent);
            let serialized = serde_json::to_value(parsed).unwrap();
            assert_eq!(serialized["startSilentlyAtSignIn"], silent);
        }
    }

    #[test]
    fn ramdisk_autostart_preserves_the_typescript_size_mb_key() {
        let parsed: RamDiskAutostartSettings = serde_json::from_value(serde_json::json!({
            "enabled": true,
            "sizeMB": 4096,
            "driveLetter": "J"
        }))
        .unwrap();

        assert_eq!(parsed.size_mb, Some(4096));
        assert_eq!(
            serde_json::to_value(parsed).unwrap()["sizeMB"],
            serde_json::json!(4096),
            "the persisted key must match the frontend contract exactly"
        );
    }

    #[test]
    fn privacy_shield_notify_mode_round_trips_through_settings_json() {
        let shield: PrivacyShieldSettings = serde_json::from_value(serde_json::json!({
            "notifyMode": "notify_only"
        }))
        .unwrap();

        assert_eq!(
            shield.notify_mode,
            Some(PrivacyShieldNotifyMode::NotifyOnly)
        );
        assert_eq!(
            serde_json::to_value(shield).unwrap()["notifyMode"],
            serde_json::json!("notify_only")
        );
    }

    #[test]
    fn fleet_shield_desired_state_survives_settings_round_trip() {
        let fleet: FleetSettings = serde_json::from_value(serde_json::json!({
            "enabled": true,
            "shieldDesiredState": {
                "enabled": true,
                "mode": "notify_only",
                "revision": 1,
                "updatedAt": "2026-09-15T09:32:29Z",
                "commandId": "f11ff2e0-5aff-4700-b1f3-eae160df083d"
            }
        }))
        .unwrap();

        assert_eq!(
            fleet
                .shield_desired_state
                .as_ref()
                .and_then(|state| state.command_id.as_deref()),
            Some("f11ff2e0-5aff-4700-b1f3-eae160df083d")
        );
        assert_eq!(
            serde_json::to_value(fleet).unwrap()["shieldDesiredState"]["mode"],
            serde_json::json!("notify_only")
        );
    }

    #[test]
    fn runtime_defaults_remove_the_retired_sidecar_panel_id() {
        let mut settings = create_default_settings();
        settings.app.permanently_hidden_panels =
            Some(vec!["sidecar".to_string(), "productivity".to_string()]);

        apply_runtime_defaults(&mut settings);

        assert_eq!(
            settings.app.permanently_hidden_panels,
            Some(vec!["productivity".to_string()])
        );
    }

    const DEFAULT_HIDDEN: [&str; 4] = ["productivity", "server-apps", "flows", "dev"];

    fn hidden_panels(settings: &AppSettings) -> Vec<String> {
        settings
            .app
            .permanently_hidden_panels
            .clone()
            .unwrap_or_default()
    }

    fn restore_profile(personal: serde_json::Value) -> AppSettings {
        let (machine, _) =
            split_settings_value(serde_json::to_value(create_default_settings()).unwrap()).unwrap();
        merge_user_overlay(parse_and_migrate_json_val(machine).unwrap(), personal).unwrap()
    }

    #[test]
    fn fresh_install_hides_productivity_saved_sites_flows_and_dev_tools() {
        let fresh = restore_profile(
            split_settings_value(serde_json::to_value(create_default_settings()).unwrap())
                .unwrap()
                .1,
        );

        assert_eq!(hidden_panels(&fresh), DEFAULT_HIDDEN);
        assert_eq!(
            fresh.app.hidden_panel_defaults_revision,
            HIDDEN_PANEL_DEFAULTS_REVISION
        );
    }

    #[test]
    fn unconfigured_or_missing_hidden_panel_list_gets_the_defaults() {
        let mut settings = create_default_settings();
        settings.app.permanently_hidden_panels = None;
        apply_runtime_defaults(&mut settings);
        assert_eq!(hidden_panels(&settings), DEFAULT_HIDDEN);

        for personal in [
            serde_json::json!({}),
            serde_json::json!({ "app": {} }),
            serde_json::json!({ "app": { "permanentlyHiddenPanels": null } }),
        ] {
            assert_eq!(hidden_panels(&restore_profile(personal)), DEFAULT_HIDDEN);
        }
    }

    fn saved_revision(restored: &AppSettings) -> serde_json::Value {
        let (_, personal) = split_settings_value(serde_json::to_value(restored).unwrap()).unwrap();
        personal["app"]["hiddenPanelDefaultsRevision"].clone()
    }

    #[test]
    fn profile_saved_by_3_6_9_with_an_empty_list_hides_all_four_once() {
        // 3.6.0-3.6.9 saved `[]` and no revision; the upgrade hides all four panels.
        for (saved, expected) in [
            (serde_json::json!([]), DEFAULT_HIDDEN.to_vec()),
            (
                serde_json::json!(["fleet", "flows"]),
                vec!["fleet", "flows", "productivity", "server-apps", "dev"],
            ),
            (serde_json::json!(["dev"]), vec!["dev", "productivity", "server-apps", "flows"]),
        ] {
            let restored =
                restore_profile(serde_json::json!({ "app": { "permanentlyHiddenPanels": saved } }));
            assert_eq!(hidden_panels(&restored), expected);
            assert_eq!(saved_revision(&restored), HIDDEN_PANEL_DEFAULTS_REVISION);
        }
    }

    #[test]
    fn dev_tools_revealed_after_the_upgrade_stays_visible_on_restart() {
        let upgraded = restore_profile(serde_json::json!({ "app": { "permanentlyHiddenPanels": [] } }));
        assert_eq!(hidden_panels(&upgraded), DEFAULT_HIDDEN);

        let mut revealed = upgraded;
        revealed
            .app
            .permanently_hidden_panels
            .as_mut()
            .unwrap()
            .retain(|panel| panel != "dev");
        let (_, personal) = split_settings_value(serde_json::to_value(&revealed).unwrap()).unwrap();
        for _restart in 0..2 {
            let restarted = restore_profile(personal.clone());
            assert_eq!(hidden_panels(&restarted), ["productivity", "server-apps", "flows"]);
            assert_eq!(saved_revision(&restarted), HIDDEN_PANEL_DEFAULTS_REVISION);
        }
    }

    #[test]
    fn profile_from_a_revision_1_build_gets_only_dev_tools_added() {
        let restored = restore_profile(serde_json::json!({
            "app": { "permanentlyHiddenPanels": ["fleet"], "hiddenPanelDefaultsRevision": 1 }
        }));
        assert_eq!(hidden_panels(&restored), ["fleet", "dev"]);

        // A revision-1 profile whose user already revealed Saved Sites keeps that choice.
        let restored = restore_profile(serde_json::json!({
            "app": { "permanentlyHiddenPanels": ["productivity", "flows"], "hiddenPanelDefaultsRevision": 1 }
        }));
        assert_eq!(hidden_panels(&restored), ["productivity", "flows", "dev"]);
    }

    #[test]
    fn a_list_saved_at_the_current_revision_is_never_changed() {
        for saved in [vec![], vec!["productivity", "server-apps", "flows"], vec!["fleet"]] {
            let restored = restore_profile(serde_json::json!({
                "app": { "permanentlyHiddenPanels": saved, "hiddenPanelDefaultsRevision": HIDDEN_PANEL_DEFAULTS_REVISION }
            }));
            assert_eq!(hidden_panels(&restored), saved);
        }
    }

    #[test]
    fn panel_revealed_after_reconciliation_stays_visible() {
        let restored = restore_profile(serde_json::json!({
            "app": {
                "permanentlyHiddenPanels": ["server-apps"],
                "hiddenPanelDefaultsRevision": HIDDEN_PANEL_DEFAULTS_REVISION,
            }
        }));

        assert_eq!(hidden_panels(&restored), ["server-apps"]);
    }

    #[test]
    fn per_user_overlay_never_inherits_shared_user_intent() {
        let mut account_a = serde_json::to_value(create_default_settings()).unwrap();
        account_a["app"]["theme"] = serde_json::json!("light");
        account_a["ideal"]["privacy"]["clipboard"]["cloudClipboardDisabled"] =
            serde_json::json!(true);
        account_a["ideal"]["privacy"]["startupPin"]["enabled"] = serde_json::json!(true);

        let (machine, account_a_overlay) = split_settings_value(account_a).unwrap();
        assert!(machine.pointer("/ideal/privacy/clipboard").is_none());
        assert_eq!(
            machine.pointer("/ideal/privacy/startupPin/enabled"),
            Some(&serde_json::json!(true)),
            "Startup PIN remains machine scoped"
        );

        let (_, fresh_account_overlay) =
            split_settings_value(serde_json::to_value(create_default_settings()).unwrap()).unwrap();
        let mut account_a_view = machine.clone();
        merge_json(&mut account_a_view, &account_a_overlay);
        let mut fresh_account_view = machine;
        merge_json(&mut fresh_account_view, &fresh_account_overlay);

        assert_eq!(
            account_a_view.pointer("/app/theme"),
            Some(&serde_json::json!("light"))
        );
        assert_ne!(
            fresh_account_view.pointer("/app/theme"),
            Some(&serde_json::json!("light")),
            "a profile without user-settings.dat must use defaults"
        );
        assert_eq!(
            account_a_view.pointer("/ideal/privacy/clipboard/cloudClipboardDisabled"),
            Some(&serde_json::json!(true))
        );
        assert_ne!(
            fresh_account_view.pointer("/ideal/privacy/clipboard/cloudClipboardDisabled"),
            Some(&serde_json::json!(true)),
            "fresh user scope must not import the shared blob"
        );
        assert_eq!(
            fresh_account_view.pointer("/ideal/privacy/startupPin/enabled"),
            Some(&serde_json::json!(true)),
            "machine policy is shared with every account"
        );
    }

    #[test]
    fn machine_wide_fix_all_opt_in_is_per_user_and_defaults_off() {
        let defaults = create_default_settings();
        assert!(!defaults.app.apply_fix_all_machine_wide);
        assert!(!defaults.app.auto_fix_all);

        let mut opted_in = serde_json::to_value(defaults).unwrap();
        opted_in["app"]["applyFixAllMachineWide"] = serde_json::json!(true);
        let (machine, user_overlay) = split_settings_value(opted_in).unwrap();

        assert!(machine.pointer("/app/applyFixAllMachineWide").is_none());
        assert_eq!(
            user_overlay.pointer("/app/applyFixAllMachineWide"),
            Some(&serde_json::json!(true))
        );

        let (_, fresh_user_overlay) =
            split_settings_value(serde_json::to_value(create_default_settings()).unwrap()).unwrap();
        let fresh = merge_user_overlay(
            parse_and_migrate_json_val(machine).unwrap(),
            fresh_user_overlay,
        )
        .unwrap();
        assert!(!fresh.app.apply_fix_all_machine_wide);
    }

    #[test]
    fn automatic_fix_all_opt_in_is_per_user_and_defaults_off() {
        let defaults = create_default_settings();
        let mut opted_in = serde_json::to_value(defaults).unwrap();
        opted_in["app"]["autoFixAll"] = serde_json::json!(true);
        let (machine, user_overlay) = split_settings_value(opted_in).unwrap();

        assert!(machine.pointer("/app/autoFixAll").is_none());
        assert_eq!(
            user_overlay.pointer("/app/autoFixAll"),
            Some(&serde_json::json!(true))
        );

        let (_, fresh_user_overlay) =
            split_settings_value(serde_json::to_value(create_default_settings()).unwrap()).unwrap();
        let fresh = merge_user_overlay(
            parse_and_migrate_json_val(machine).unwrap(),
            fresh_user_overlay,
        )
        .unwrap();
        assert!(!fresh.app.auto_fix_all);
    }

    #[test]
    fn old_settings_with_the_removed_productivity_stealth_flag_still_load() {
        let mut stored = serde_json::to_value(create_default_settings()).unwrap();
        for side in ["ideal", "current"] {
            stored[side]["productivity"]["productivityEngineStealthEnabled"] =
                serde_json::Value::Bool(true);
        }

        // The stored JSON still splits into partitions, and the removed key is
        // ignored (then dropped) when it is read back as AppSettings.
        split_settings_value(stored.clone()).unwrap();
        let loaded = parse_and_migrate_json_val(stored).unwrap();
        let reserialized = serde_json::to_value(loaded).unwrap();
        for side in ["ideal", "current"] {
            assert!(reserialized
                .pointer(&format!("/{side}/productivity/productivityEngineStealthEnabled"))
                .is_none());
        }
    }

    #[test]
    fn every_system_state_leaf_has_one_explicit_scope() {
        fn collect_paths(value: &serde_json::Value, path: &str, paths: &mut Vec<String>) {
            if settings_scope::SYSTEM_STATE_SCOPE_TABLE
                .iter()
                .any(|rule| rule.path == path)
            {
                paths.push(path.to_string());
                return;
            }
            let serde_json::Value::Object(entries) = value else {
                let descendants: Vec<_> = settings_scope::SYSTEM_STATE_SCOPE_TABLE
                    .iter()
                    .filter_map(|rule| rule.path.strip_prefix(&format!("{path}.")))
                    .collect();
                assert!(
                    !descendants.is_empty(),
                    "unclassified SystemState leaf: {path}"
                );
                paths.extend(
                    descendants
                        .into_iter()
                        .map(|suffix| format!("{path}.{suffix}")),
                );
                return;
            };
            for (key, child) in entries {
                let child_path = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                collect_paths(child, &child_path, paths);
            }
        }

        let state = serde_json::to_value(SystemState::default()).unwrap();
        let mut serialized_paths = Vec::new();
        collect_paths(&state, "", &mut serialized_paths);
        let table_paths: std::collections::HashSet<_> = settings_scope::SYSTEM_STATE_SCOPE_TABLE
            .iter()
            .map(|rule| rule.path)
            .collect();
        let serialized_paths: std::collections::HashSet<_> =
            serialized_paths.iter().map(String::as_str).collect();

        assert_eq!(
            settings_scope::SYSTEM_STATE_SCOPE_TABLE.len(),
            table_paths.len(),
            "SystemState scope entries must be unique"
        );
        assert_eq!(
            table_paths, serialized_paths,
            "every SystemState leaf must have exactly one explicit scope"
        );
        assert_eq!(
            scope_for_path("ideal.privacy.telemetry.activityHistoryDisabled").unwrap(),
            Some(SettingsScope::User)
        );
        assert!(scope_for_path("ideal.privacy.unknown").is_err());
    }

    #[test]
    fn invalid_legacy_device_id_is_replaced_with_a_uuid() {
        let mut raw = serde_json::to_value(create_default_settings()).unwrap();
        raw["deviceId"] = serde_json::json!("legacy-machine-42");

        let settings = parse_and_migrate_json_val(raw).unwrap();

        assert!(Uuid::parse_str(&settings.device_id).is_ok());
        assert_ne!(settings.device_id, "legacy-machine-42");
    }

    #[test]
    fn valid_device_id_is_preserved() {
        let mut settings = create_default_settings();
        let expected = settings.device_id.clone();

        ensure_valid_device_id(&mut settings);

        assert_eq!(settings.device_id, expected);
    }

    #[test]
    fn current_version_decoy_tripwire_settings_are_preserved_as_decoy_monitor() {
        let mut raw = serde_json::to_value(create_default_settings()).unwrap();
        raw["ideal"]["privacy"] = serde_json::json!({
            "decoyTripwire": {
                "enabled": true,
                "enrolledPaths": ["C:\\\\Users\\\\Admin\\\\Desktop\\\\personal-passwords.txt"],
                "readAuditEnabled": true,
                "fleetAlertEnabled": true
            }
        });

        let settings = parse_and_migrate_json_val(raw).unwrap();
        let decoy = settings.ideal.privacy.decoy_monitor;

        assert_eq!(decoy.enabled, Some(true));
        assert_eq!(decoy.read_audit_enabled, Some(true));
        assert_eq!(decoy.fleet_alert_enabled, Some(true));
        assert_eq!(decoy.enrolled_paths.unwrap().len(), 1);
    }

    #[test]
    fn fleet_master_alert_payload_survives_the_exact_epoch_merge_and_reread() {
        let payload = serde_json::json!({
            "security": { "requireAllDeviceAlertsInFleet": true }
        });
        let locked_paths = vec!["security.requireAllDeviceAlertsInFleet".to_string()];
        let mut raw = serde_json::to_value(create_default_settings()).unwrap();
        merge_json(&mut raw, &serde_json::json!({ "ideal": payload }));
        let mut applied: AppSettings = serde_json::from_value(raw).unwrap();
        applied.policy.locked_paths = locked_paths.clone();
        applied.policy.sync_mode = "managed".to_string();

        // Re-serialize and re-read exactly as the settings store does after a
        // signed ConfigEpoch merge. This prevents a new Fleet key from being
        // accepted by JSON merge but silently discarded by the Rust schema.
        let reread: AppSettings =
            serde_json::from_value(serde_json::to_value(&applied).unwrap()).unwrap();
        assert!(reread.ideal.security.require_all_device_alerts_in_fleet);
        assert_eq!(reread.policy.locked_paths, locked_paths);
    }

    #[test]
    fn fleet_monitor_reporting_payload_survives_the_exact_epoch_merge_and_reread() {
        let payload = serde_json::json!({
            "security": { "monitorAlertReporting": {
                "remoteAccess": true,
                "driverHealth": true,
                "networkHoneypot": true,
                "print": true,
                "usb": true,
                "dlp": true,
                "tamper": true
            }}
        });
        let locked_paths = vec![
            "security.monitorAlertReporting.remoteAccess".to_string(),
            "security.monitorAlertReporting.driverHealth".to_string(),
            "security.monitorAlertReporting.networkHoneypot".to_string(),
            "security.monitorAlertReporting.print".to_string(),
            "security.monitorAlertReporting.usb".to_string(),
            "security.monitorAlertReporting.dlp".to_string(),
            "security.monitorAlertReporting.tamper".to_string(),
        ];
        let mut raw = serde_json::to_value(create_default_settings()).unwrap();
        merge_json(&mut raw, &serde_json::json!({ "ideal": payload }));
        let mut applied: AppSettings = serde_json::from_value(raw).unwrap();
        applied.policy.locked_paths = locked_paths.clone();
        applied.policy.sync_mode = "managed".to_string();

        let reread: AppSettings =
            serde_json::from_value(serde_json::to_value(&applied).unwrap()).unwrap();
        assert_eq!(
            reread.ideal.security.monitor_alert_reporting.remote_access,
            Some(true)
        );
        assert_eq!(
            reread.ideal.security.monitor_alert_reporting.driver_health,
            Some(true)
        );
        assert_eq!(
            reread
                .ideal
                .security
                .monitor_alert_reporting
                .network_honeypot,
            Some(true)
        );
        assert_eq!(
            reread.ideal.security.monitor_alert_reporting.print,
            Some(true)
        );
        assert_eq!(
            reread.ideal.security.monitor_alert_reporting.usb,
            Some(true)
        );
        assert_eq!(
            reread.ideal.security.monitor_alert_reporting.dlp,
            Some(true)
        );
        assert_eq!(
            reread.ideal.security.monitor_alert_reporting.tamper,
            Some(true)
        );
        assert_eq!(reread.policy.locked_paths, locked_paths);
    }

    #[test]
    fn calculator_lock_toggle_preserves_a_concurrent_settings_change() {
        let _lock = GLOBAL_STATE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        warm_cache_with_defaults();
        mutate_settings_with(
            |settings| {
                let mut updated = settings.clone();
                updated.ideal.privacy.startup_pin.real_hash = Some("test-hash".into());
                Ok(updated)
            },
            false,
            |_| Ok(()),
            |_, _| {},
        )
        .unwrap();
        let stale = cached_settings().unwrap();
        patch_settings_with(
            serde_json::json!({"app": {"theme": "light"}}),
            false,
            |_| Ok(()),
            |_, _| {},
        )
        .unwrap();
        assert!(write_settings_with(&stale, |_| Ok(())).is_err());
        let committed = mutate_settings_with(
            |settings| prepare_calculator_lock(settings, true),
            false,
            |_| Ok(()),
            |_, _| {},
        )
        .unwrap();
        assert_eq!(committed.app.theme, "light");
        assert_eq!(committed.ideal.privacy.startup_pin.enabled, Some(true));
        assert_eq!(committed.ideal.privacy.startup_pin.real_hash.as_deref(), Some("test-hash"));
        assert!(prepare_calculator_lock(&create_default_settings(), true).is_err());
    }

    #[test]
    fn patch_observers_can_read_committed_settings_without_deadlocking() {
        let _lock = GLOBAL_STATE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        warm_cache_with_defaults();
        let result = patch_settings_with(
            serde_json::json!({"app": {"theme": "light"}}),
            true,
            |_| Ok(()),
            |_, updated| {
                let cache = SETTINGS_CACHE
                    .try_lock()
                    .expect("observer must not inherit the write lock");
                let actual = serde_json::to_value(cache.as_ref().unwrap()).unwrap();
                assert_eq!(actual, *updated);
                drop(cache);
                assert!(read_settings().is_ok());
            },
        );
        assert!(result.is_ok());
    }

    #[test]
    fn failed_patch_does_not_notify_observers_and_invalidates_uncertain_cached_settings() {
        let _lock = GLOBAL_STATE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        warm_cache_with_defaults();
        let result = patch_settings_with(
            serde_json::json!({"app": {"theme": "light"}}),
            true,
            |_| Err("test persistence failure".to_string()),
            |_, _| panic!("a failed write must not notify observers"),
        );
        assert!(result.is_err());
        assert!(SETTINGS_CACHE.lock().unwrap().is_none());
    }

    fn mac_addresses_from(value: serde_json::Value) -> Vec<String> {
        serde_json::from_value::<DeviceIdentifiers>(serde_json::json!({ "macAddresses": value }))
            .unwrap()
            .mac_addresses
    }

    #[test]
    fn mac_addresses_accept_powershell_unrolled_scalars() {
        let mac = "02-00-00-00-00-01";
        assert_eq!(mac_addresses_from(serde_json::json!(mac)), vec![mac]);
        assert!(mac_addresses_from(serde_json::json!("")).is_empty());
        assert!(mac_addresses_from(serde_json::Value::Null).is_empty());
        assert_eq!(
            mac_addresses_from(serde_json::json!(["02-00-00-00-00-04", "", null, 7, mac])),
            vec!["02-00-00-00-00-04", mac]
        );
        let missing: DeviceIdentifiers = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(missing.mac_addresses.is_empty());
    }

    #[test]
    fn probe_patch_with_scalar_mac_addresses_is_applied_not_rejected() {
        let _lock = GLOBAL_STATE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        warm_cache_with_defaults();
        let mac = "02-00-00-00-00-01";
        let updated = patch_settings_with(
            serde_json::json!({
                "ideal": {"device": {"macAddresses": ""}},
                "current": {"device": {"macAddresses": mac}},
            }),
            false,
            |_| Ok(()),
            |_, _| {},
        )
        .expect("a probe-shaped patch must not be rejected");
        assert_eq!(updated.current.device.mac_addresses, vec![mac]);
        assert!(updated.ideal.device.mac_addresses.is_empty());
        let later = patch_settings_with(
            serde_json::json!({"app": {"theme": "light"}}),
            false,
            |_| Ok(()),
            |_, _| {},
        )
        .expect("later settings writes keep working");
        assert_eq!(later.current.device.mac_addresses, vec![mac]);
    }

    #[test]
    fn stored_settings_with_scalar_mac_addresses_still_load() {
        let mut stored = serde_json::to_value(create_default_settings()).unwrap();
        stored["current"]["device"]["macAddresses"] = serde_json::json!("02-00-00-00-00-01");
        stored["ideal"]["device"]["macAddresses"] = serde_json::json!("");
        let loaded = parse_and_migrate_json_val(stored).expect("loading must self-heal");
        assert_eq!(
            loaded.current.device.mac_addresses,
            vec!["02-00-00-00-00-01"]
        );
        assert!(loaded.ideal.device.mac_addresses.is_empty());
    }

    #[test]
    fn probe_patch_with_null_device_strings_is_applied_not_rejected() {
        let _lock = GLOBAL_STATE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        warm_cache_with_defaults();
        let device = serde_json::json!({
            "disks": [{"model": null, "sizeGb": 476.94, "diskType": null}],
            "users": [{"username": null, "enabled": true, "isAdmin": false, "lastLogon": null, "sid": null}],
            "bitlockerStatus": [{"drive": null, "encrypted": false, "status": null}],
        });
        let updated = patch_settings_with(
            serde_json::json!({"ideal": {"device": device}, "current": {"device": device}}),
            false,
            |_| Ok(()),
            |_, _| {},
        )
        .expect("a null WMI string must not reject the probe write");
        let disk = &updated.current.device.disks[0];
        assert_eq!((disk.model.as_str(), disk.disk_type.as_str()), ("", ""));
        assert!((disk.size_gb - 476.94).abs() < 0.01);
        assert_eq!(updated.current.device.users[0].sid, "");
        assert_eq!(updated.current.device.bitlocker_status[0].drive, "");
        assert_eq!(updated.ideal.device.disks.len(), 1);
    }

    #[test]
    fn probe_patch_with_unrolled_device_lists_keeps_the_single_entry() {
        let _lock = GLOBAL_STATE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        warm_cache_with_defaults();
        let updated = patch_settings_with(
            serde_json::json!({"current": {"device": {
                "disks": {"model": 7, "sizeGb": 100, "diskType": "SSD"},
                "users": {"username": "alice", "enabled": true, "isAdmin": true, "sid": "S-1-5-21-1-2-3-1001"},
                "bitlockerStatus": null,
            }}}),
            false,
            |_| Ok(()),
            |_, _| {},
        )
        .expect("a one-item PowerShell list must not reject the probe write");
        let device = &updated.current.device;
        assert_eq!(device.disks.len(), 1);
        assert_eq!(device.disks[0].model, "7");
        assert_eq!(device.users.len(), 1);
        assert!(device.users[0].is_admin);
        assert!(device.bitlocker_status.is_empty());
    }

    #[test]
    fn unreadable_device_list_entries_are_dropped_not_fatal() {
        let device: DeviceIdentifiers = serde_json::from_value(serde_json::json!({
            "disks": ["not a disk", {"model": "Samsung SSD", "sizeGb": null}, {"model": "NVMe", "sizeGb": 1}],
            "users": [{}],
            "gpuDetection": {"gpuName": "RTX"},
        }))
        .expect("device identifiers must load");
        assert_eq!(device.disks.len(), 1);
        assert_eq!(device.disks[0].model, "NVMe");
        assert_eq!(device.users.len(), 1);
        assert!(!device.gpu_detection.unwrap().gpu_found);
    }

    #[test]
    fn stored_settings_with_null_device_strings_still_load() {
        let mut stored = serde_json::to_value(create_default_settings()).unwrap();
        stored["current"]["device"]["disks"] =
            serde_json::json!({"model": null, "sizeGb": 1, "diskType": "HDD"});
        stored["current"]["device"]["users"] =
            serde_json::json!([{"username": "a", "enabled": true, "isAdmin": false, "sid": null}]);
        let loaded = parse_and_migrate_json_val(stored).expect("loading must self-heal");
        assert_eq!(loaded.current.device.disks[0].disk_type, "HDD");
        assert_eq!(loaded.current.device.users[0].username, "a");
    }
    // ── Decoy-mode write refusal (write_settings_internal choke point) ──
    //
    // DECOY_MODE and SETTINGS_CACHE are process-global statics shared by every
    // test in this binary (cargo test runs #[test] fns on separate threads in
    // parallel). GLOBAL_STATE_TEST_LOCK serializes tests that mutate or rely
    // on those values so a cache warm-up / decoy toggle cannot interleave with
    // another global-state assertion.
    /// Held for the lifetime of one decoy-mode test: serializes against the
    /// other global-state tests (via GLOBAL_STATE_TEST_LOCK) and flips
    /// DECOY_MODE on immediately, guaranteeing it's always flipped back off
    /// on drop (even on panic) so no later test can observe it stuck on.
    struct DecoyModeGuard<'a> {
        _lock: std::sync::MutexGuard<'a, ()>,
    }
    impl DecoyModeGuard<'_> {
        fn engage() -> Self {
            let lock = super::GLOBAL_STATE_TEST_LOCK
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            DECOY_MODE.store(true, std::sync::atomic::Ordering::Relaxed);
            DecoyModeGuard { _lock: lock }
        }
    }
    impl Drop for DecoyModeGuard<'_> {
        fn drop(&mut self) {
            DECOY_MODE.store(false, std::sync::atomic::Ordering::Relaxed);
        }
    }

    fn warm_cache_with_defaults() {
        let mut guard = SETTINGS_CACHE.lock().unwrap();
        *guard = Some(create_default_settings());
    }

    #[test]
    fn cached_advanced_toggle_tracks_committed_changes_and_missing_cache() {
        let _lock = GLOBAL_STATE_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        struct RestoreCache(Option<AppSettings>);
        impl Drop for RestoreCache {
            fn drop(&mut self) { *SETTINGS_CACHE.lock().unwrap() = self.0.take(); }
        }
        let original = SETTINGS_CACHE.lock().unwrap().take();
        let _restore = RestoreCache(original);
        assert_eq!(cached_advanced_tools_enabled(), None);
        let mut settings = create_default_settings();
        settings.ideal.identity.advanced_tools_enabled = Some(false);
        *SETTINGS_CACHE.lock().unwrap() = Some(settings.clone());
        assert_eq!(cached_advanced_tools_enabled(), Some(false));
        settings.ideal.identity.advanced_tools_enabled = Some(true);
        *SETTINGS_CACHE.lock().unwrap() = Some(settings);
        assert_eq!(cached_advanced_tools_enabled(), Some(true));
    }

    /// While decoy mode is active, set_settings — the direct full-object
    /// writer — must refuse to persist. If this ever silently succeeded, a
    /// coerced decoy session could overwrite the real on-disk configuration
    /// via a direct `invoke("set_settings", …)` call.
    #[test]
    fn decoy_mode_refuses_all_settings_writes_via_set_settings() {
        let _decoy = DecoyModeGuard::engage();
        warm_cache_with_defaults();

        let payload = serde_json::to_value(create_default_settings()).unwrap();
        let result = set_settings_sync(payload);

        assert!(
            result.is_err(),
            "set_settings must refuse to write while decoy mode is active"
        );
    }

    /// While decoy mode is active, import_settings must refuse to persist —
    /// an admin/backup JSON import must not be able to clobber the real
    /// config from inside a coerced decoy session.
    #[test]
    fn decoy_mode_refuses_all_settings_writes_via_import_settings() {
        let _decoy = DecoyModeGuard::engage();
        warm_cache_with_defaults();

        let json = serde_json::to_string(&create_default_settings()).unwrap();
        let result = import_settings(&json);

        assert!(
            result.is_err(),
            "import_settings must refuse to write while decoy mode is active"
        );
    }

    /// While decoy mode is active, apply_admin_config must refuse to persist
    /// on BOTH the merge and overwrite strategies — a fleet/MDM policy push
    /// arriving mid-coercion must not land in the real store.
    #[test]
    fn decoy_mode_refuses_all_settings_writes_via_apply_admin_config() {
        let _decoy = DecoyModeGuard::engage();
        warm_cache_with_defaults();
        for strategy in ["merge", "overwrite"] {
            let result = apply_verified_admin_config(
                serde_json::json!({}),
                vec![],
                strategy.into(),
                1,
                None,
                None,
                None,
                None,
                Some(true),
            );
            assert_eq!(
                result,
                Err("Settings are read-only in decoy mode.".to_string())
            );
        }
    }

    /// While decoy mode is active, patch_settings — the deep-merge partial
    /// writer used by patch_settings_cmd/update_current_state — must refuse
    /// to persist.
    #[test]
    fn decoy_mode_refuses_all_settings_writes_via_patch_settings() {
        let _decoy = DecoyModeGuard::engage();
        warm_cache_with_defaults();

        let patch =
            serde_json::json!({"ideal": {"privacy": {"telemetry": {"windowsDisabled": true}}}});
        let result = patch_settings(patch);

        assert!(
            result.is_err(),
            "patch_settings must refuse to write while decoy mode is active"
        );
    }

    /// While decoy mode is active, the startup-PIN register/clear commands
    /// (which funnel through settings::write_settings) must refuse to
    /// persist too — otherwise a coerced decoy session could register a new
    /// startup PIN or clear the destroy/decoy hashes on the real config.
    #[tokio::test]
    async fn decoy_mode_refuses_all_settings_writes_via_startup_pin_commands() {
        let _decoy = DecoyModeGuard::engage();
        warm_cache_with_defaults();

        let register_result =
            crate::startup_auth::register_startup_pin("decoy".to_string(), "246801".to_string())
                .await;
        assert!(
            register_result.is_err(),
            "register_startup_pin must refuse to write while decoy mode is active"
        );

        let clear_result = crate::startup_auth::clear_startup_pin("destroy".to_string()).await;
        assert!(
            clear_result.is_err(),
            "clear_startup_pin must refuse to write while decoy mode is active"
        );
    }

    /// Routine cold reads do not persist metadata, and the exceptional initial
    /// migration path is skipped in decoy mode. This keeps the direct write
    /// choke point as the relevant runtime assertion here.
    #[test]
    fn decoy_cold_read_has_no_persistence_path_and_direct_writes_are_refused() {
        let _decoy = DecoyModeGuard::engage();
        warm_cache_with_defaults();

        // Control: the choke point itself must refuse a write under decoy mode.
        let direct_write = write_settings_internal(&create_default_settings());
        assert!(
            direct_write.is_err(),
            "control check failed: write_settings_internal must refuse under decoy mode"
        );
    }

    // ── Clipboard Guard / Ink Receipt epoch subtree relay (task C6) ──────

    /// A minimally valid `wincmd_clip_rules::Rule` as JSON — camelCase
    /// top-level fields, snake_case `matcher.params` fields (see
    /// `wincmd-clip-rules/tests/serde_shape.rs`, the authoritative wire
    /// shape check for this crate).
    fn valid_clipboard_guard_rule_json() -> serde_json::Value {
        serde_json::json!({
            "id": "0e8f1a2b3c4d5e6f7a8b9c0d1e2f3a4b",
            "revision": 1,
            "name": "test-rule",
            "enabled": true,
            "priority": 100,
            "matcher": {"kind": "phrase", "params": {"value": "secret", "case_sensitive": false}},
            "severity": "warn",
            "actions": ["notify_user"],
            "cooldownSeconds": 30,
            "snoozable": true,
            "locked": false
        })
    }

    fn sample_install_epoch_args(policy_version: i64) -> InstallEpochArgs {
        InstallEpochArgs {
            policy_version,
            config: serde_json::json!({
                "clipboardGuard": {"rules": [valid_clipboard_guard_rule_json()]}
            }),
            locked_paths: vec![],
            managed: true,
            target_kind: "org".to_string(),
            target_id: None,
            signature: "test-signature".to_string(),
            signer_key: "test-signer-key".to_string(),
        }
    }

    fn set_clipboard_guard_health_for_test(health: ClipboardGuardEpochHealth) {
        let mut guard = CLIPBOARD_GUARD_EPOCH_HEALTH
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *guard = health;
    }

    fn warm_cache_with_pinned_fleet_key(pubkey_b64: &str) {
        let mut settings = create_default_settings();
        settings.policy.fleet_signing_key = Some(pubkey_b64.to_string());
        let mut guard = SETTINGS_CACHE.lock().unwrap();
        *guard = Some(settings);
    }

    // ── parse_epoch_policy_subtrees: pure, no I/O, no globals ────────────

    #[test]
    fn absent_subtrees_are_absent_not_malformed() {
        let config = serde_json::json!({"privacy": {"telemetry": {}}});
        let parsed = parse_epoch_policy_subtrees(&config);
        assert_eq!(parsed.clipboard_guard, SubtreeOutcome::Absent);
        assert_eq!(parsed.ink_receipt, SubtreeOutcome::Absent);
        assert!(parsed.is_no_op());
        assert!(!parsed.any_malformed());
    }

    #[test]
    fn valid_clipboard_guard_subtree_parses() {
        let config = serde_json::json!({
            "clipboardGuard": {"rules": [valid_clipboard_guard_rule_json()]}
        });
        let parsed = parse_epoch_policy_subtrees(&config);
        assert_eq!(parsed.clipboard_guard, SubtreeOutcome::Valid);
        assert!(!parsed.is_no_op());
        assert!(!parsed.any_malformed());
    }

    #[test]
    fn clipboard_guard_subtree_with_invalid_rule_id_is_malformed() {
        let mut bad_rule = valid_clipboard_guard_rule_json();
        // "not-a-uuid" is the exact known-bad fixture from
        // wincmd-clip-rules/src/ids.rs's own RuleId tests.
        bad_rule["id"] = serde_json::json!("not-a-uuid");
        let config = serde_json::json!({"clipboardGuard": {"rules": [bad_rule]}});
        let parsed = parse_epoch_policy_subtrees(&config);
        assert_eq!(parsed.clipboard_guard, SubtreeOutcome::Malformed);
        assert!(parsed.any_malformed());
    }

    #[test]
    fn ink_receipt_subtree_as_json_object_is_valid() {
        // Free deliberately does not model Ink Receipt's field-level
        // schema (that's commander-pro's job) — any JSON object passes.
        let config = serde_json::json!({"inkReceipt": {"anything": "goes-for-now"}});
        let parsed = parse_epoch_policy_subtrees(&config);
        assert_eq!(parsed.ink_receipt, SubtreeOutcome::Valid);
        assert!(!parsed.any_malformed());
    }

    #[test]
    fn ink_receipt_subtree_as_non_object_is_malformed() {
        let config = serde_json::json!({"inkReceipt": "not-an-object"});
        let parsed = parse_epoch_policy_subtrees(&config);
        assert_eq!(parsed.ink_receipt, SubtreeOutcome::Malformed);
        assert!(parsed.any_malformed());
    }

    // ── relay_epoch_to_svc: real IPC against a private test pipe ─────────

    /// Minimal stand-in for `commander-svc/src/pipe.rs`'s Hello+Request
    /// loop — accepts exactly one connection, does the Hello handshake,
    /// reads one frame, then writes back `reply` correlated to that request.
    /// Mirrors that file's own
    /// integration-test pattern (a `wincmd-svc-test-<suffix>` pipe name)
    /// so it never touches the real system pipe.
    async fn run_fake_svc_once(pipe_name: &'static str, reply: wincmd_shared::Envelope) {
        use tokio::net::windows::named_pipe::{PipeMode, ServerOptions};
        let mut server = ServerOptions::new()
            .pipe_mode(PipeMode::Byte)
            .first_pipe_instance(true)
            .create(pipe_name)
            .expect("create test svc pipe");
        server.connect().await.expect("test svc pipe accept");

        let hello = wincmd_shared::read_envelope(&mut server)
            .await
            .expect("read Hello");
        let wincmd_shared::Envelope::Hello(hello) = hello else {
            panic!("expected Hello");
        };
        let session_token = hello.session_token;
        let ack = wincmd_shared::Envelope::Hello(wincmd_shared::svc::hello_from_ui(
            session_token.clone(),
        ));
        wincmd_shared::write_envelope(&mut server, &ack)
            .await
            .expect("write Hello ack");

        let request = wincmd_shared::read_envelope(&mut server)
            .await
            .expect("read Request")
            .verify_and_unwrap(&session_token)
            .expect("verify Request");
        let wincmd_shared::Envelope::Request(request) = request else {
            panic!("expected Request");
        };
        let reply = match reply {
            wincmd_shared::Envelope::Response(mut response) => {
                response.request_id = request.request_id;
                wincmd_shared::Envelope::Response(response)
            }
            wincmd_shared::Envelope::Error(mut error) => {
                error.request_id = request.request_id;
                wincmd_shared::Envelope::Error(error)
            }
            other => other,
        }
        .sign(&session_token);
        wincmd_shared::write_envelope(&mut server, &reply)
            .await
            .expect("write reply");
    }

    #[tokio::test]
    async fn relay_succeeds_when_svc_responds_with_response() {
        let pipe_name = r"\\.\pipe\wincmd-svc-test-c6-relay-ok";
        let reply = wincmd_shared::Envelope::Response(wincmd_shared::Response {
            request_id: 1,
            result: serde_json::json!({"ok": true}),
        });
        let server = tokio::spawn(run_fake_svc_once(pipe_name, reply));
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let args = sample_install_epoch_args(1);
        let result = relay_epoch_to_svc(pipe_name, &args).await;

        server.await.expect("fake svc server task panicked");
        assert!(result.is_ok(), "expected Ok, got {:?}", result);
    }

    #[tokio::test]
    async fn relay_fails_when_svc_responds_with_error() {
        let pipe_name = r"\\.\pipe\wincmd-svc-test-c6-relay-reject";
        let reply = wincmd_shared::Envelope::Error(wincmd_shared::ErrorReply {
            request_id: 1,
            kind: "forbidden".to_string(),
            message: "denied".to_string(),
        });
        let server = tokio::spawn(run_fake_svc_once(pipe_name, reply));
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let args = sample_install_epoch_args(2);
        let result = relay_epoch_to_svc(pipe_name, &args).await;

        server.await.expect("fake svc server task panicked");
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn relay_fails_gracefully_when_svc_is_unreachable() {
        // Nobody is listening at this pipe on purpose — the "svc absent"
        // scenario. Must return a graceful Err, never panic.
        let pipe_name = r"\\.\pipe\wincmd-svc-test-c6-relay-absent";
        let args = sample_install_epoch_args(3);
        let result = relay_epoch_to_svc(pipe_name, &args).await;
        assert!(
            result.is_err(),
            "expected a graceful Err with no svc listening"
        );
    }

    // ── handle_clipboard_guard_epoch_subtrees_via: parse + health + relay ──

    #[tokio::test]
    // This process-wide test mutex intentionally spans the await so synchronous
    // decoy-mode tests cannot mutate the same globals while this probe runs.
    #[allow(clippy::await_holding_lock)]
    async fn absent_subtrees_are_a_no_op() {
        let _lock = super::GLOBAL_STATE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        set_clipboard_guard_health_for_test(ClipboardGuardEpochHealth {
            healthy: true,
            last_valid_policy_version: Some(3),
        });

        let mut args = sample_install_epoch_args(9);
        args.config = serde_json::json!({"privacy": {"telemetry": {}}});

        // Nobody listens at this pipe on purpose — a no-op epoch must
        // never even attempt the relay.
        handle_clipboard_guard_epoch_subtrees_via(
            r"\\.\pipe\wincmd-svc-test-c6-should-not-be-dialed-noop",
            args,
        )
        .await;

        let health = clipboard_guard_epoch_health();
        assert!(health.healthy);
        assert_eq!(
            health.last_valid_policy_version,
            Some(3),
            "absent subtrees must not change last_valid_policy_version"
        );
    }

    #[tokio::test]
    // This process-wide test mutex intentionally spans the await so synchronous
    // decoy-mode tests cannot mutate the same globals while this probe runs.
    #[allow(clippy::await_holding_lock)]
    async fn valid_subtree_parses_and_relays_and_marks_healthy() {
        let _lock = super::GLOBAL_STATE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        set_clipboard_guard_health_for_test(ClipboardGuardEpochHealth::default());

        let pipe_name = r"\\.\pipe\wincmd-svc-test-c6-handle-ok";
        let reply = wincmd_shared::Envelope::Response(wincmd_shared::Response {
            request_id: 1,
            result: serde_json::json!({"ok": true}),
        });
        let server = tokio::spawn(run_fake_svc_once(pipe_name, reply));
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        handle_clipboard_guard_epoch_subtrees_via(pipe_name, sample_install_epoch_args(7)).await;

        server.await.expect("fake svc server task panicked");

        let health = clipboard_guard_epoch_health();
        assert!(health.healthy);
        assert_eq!(health.last_valid_policy_version, Some(7));
    }

    #[tokio::test]
    // This process-wide test mutex intentionally spans the await so synchronous
    // decoy-mode tests cannot mutate the same globals while this probe runs.
    #[allow(clippy::await_holding_lock)]
    async fn malformed_subtree_keeps_previous_policy_version_and_marks_unhealthy() {
        let _lock = super::GLOBAL_STATE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        set_clipboard_guard_health_for_test(ClipboardGuardEpochHealth {
            healthy: true,
            last_valid_policy_version: Some(3),
        });

        let mut bad_rule = valid_clipboard_guard_rule_json();
        bad_rule["id"] = serde_json::json!("not-a-uuid");
        let mut args = sample_install_epoch_args(8);
        args.config = serde_json::json!({"clipboardGuard": {"rules": [bad_rule]}});

        // No server listening at this pipe on purpose — a malformed
        // subtree must never even attempt the relay.
        handle_clipboard_guard_epoch_subtrees_via(
            r"\\.\pipe\wincmd-svc-test-c6-should-not-be-dialed-malformed",
            args,
        )
        .await;

        let health = clipboard_guard_epoch_health();
        assert!(!health.healthy);
        assert_eq!(
            health.last_valid_policy_version,
            Some(3),
            "a malformed subtree must keep the previous valid policy version"
        );
    }

    #[tokio::test]
    // This process-wide test mutex intentionally spans the await so synchronous
    // decoy-mode tests cannot mutate the same globals while this probe runs.
    #[allow(clippy::await_holding_lock)]
    async fn relay_failure_marks_unhealthy_without_losing_last_valid_version() {
        let _lock = super::GLOBAL_STATE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        set_clipboard_guard_health_for_test(ClipboardGuardEpochHealth {
            healthy: true,
            last_valid_policy_version: Some(5),
        });

        // Nobody listens at this pipe — svc absent/unreachable.
        handle_clipboard_guard_epoch_subtrees_via(
            r"\\.\pipe\wincmd-svc-test-c6-relay-failure-no-listener",
            sample_install_epoch_args(6),
        )
        .await;

        let health = clipboard_guard_epoch_health();
        assert!(!health.healthy);
        assert_eq!(
            health.last_valid_policy_version,
            Some(5),
            "a failed relay must not clear or advance the last known-good version"
        );
    }

    // ── apply_verified_admin_config: forged/mismatched signature ⇒ never relayed ──

    #[test]
    fn forged_signature_epoch_with_clipboard_guard_subtree_is_rejected_and_never_relayed() {
        let _lock = super::GLOBAL_STATE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        use base64::{engine::general_purpose::STANDARD, Engine};
        use ed25519_dalek::{Signer, SigningKey};

        let signing_key = SigningKey::generate(&mut rand::rng());
        let pubkey_b64 = STANDARD.encode(signing_key.verifying_key().to_bytes());

        warm_cache_with_pinned_fleet_key(&pubkey_b64);
        set_clipboard_guard_health_for_test(ClipboardGuardEpochHealth::default());

        let config = serde_json::json!({
            "clipboardGuard": {"rules": [valid_clipboard_guard_rule_json()]}
        });
        // A syntactically valid Ed25519 signature — over the WRONG
        // message — so verify_signature_b64 fails without needing a
        // hand-corrupted signature blob.
        let forged = signing_key.sign(b"not the real epoch preimage");
        let forged_b64 = STANDARD.encode(forged.to_bytes());

        let result = apply_verified_admin_config(
            config,
            vec![],
            "merge".to_string(),
            1,
            Some(forged_b64),
            Some(pubkey_b64),
            Some("org".to_string()),
            None,
            Some(true),
        );

        assert_eq!(
            result,
            Err("config push signature verification failed".to_string())
        );
        assert_eq!(
            clipboard_guard_epoch_health().last_valid_policy_version,
            None,
            "a forged-signature epoch must never reach the subtree relay"
        );
    }

    #[test]
    fn signer_key_mismatch_epoch_is_rejected_and_never_relayed() {
        let _lock = super::GLOBAL_STATE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let pinned_key = "pinned-fleet-key-b64-placeholder".to_string();
        warm_cache_with_pinned_fleet_key(&pinned_key);
        set_clipboard_guard_health_for_test(ClipboardGuardEpochHealth::default());

        let config = serde_json::json!({
            "clipboardGuard": {"rules": [valid_clipboard_guard_rule_json()]}
        });

        let result = apply_verified_admin_config(
            config,
            vec![],
            "merge".to_string(),
            1,
            Some("any-signature".to_string()),
            Some("a-different-key".to_string()),
            Some("org".to_string()),
            None,
            Some(true),
        );

        assert_eq!(
            result,
            Err("config push signer key does not match the pinned fleet key".to_string())
        );
        assert_eq!(
            clipboard_guard_epoch_health().last_valid_policy_version,
            None,
            "a signer-key-mismatched epoch must never reach the subtree relay"
        );
    }

    #[test]
    fn usb_security_arm_preferences_use_frontend_camel_case() {
        let parsed: UsbSecurityMonitorSettings = serde_json::from_value(serde_json::json!({
            "monitorEnabled": true,
            "hidGuardEnabled": true,
            "meteringEnabled": true,
            "autoSandboxEnabled": false,
            "policyBlockEnabled": true,
            "hidApprovalGateEnabled": true,
            "hidApprovalTtlSecs": 60
        }))
        .unwrap();
        assert_eq!(parsed.hid_approval_gate_enabled, Some(true));
        assert_eq!(parsed.hid_approval_ttl_secs, Some(60));
        assert_eq!(parsed.policy_block_enabled, Some(true));
        assert_eq!(UsbSecurityMonitorSettings::default().policy_block_enabled, None);
        assert_eq!(parsed.monitor_enabled, Some(true));
        assert_eq!(parsed.hid_guard_enabled, Some(true));
        assert_eq!(parsed.metering_enabled, Some(true));
        assert_eq!(parsed.auto_sandbox_enabled, Some(false));

        let encoded = serde_json::to_value(parsed).unwrap();
        assert_eq!(encoded["hidGuardEnabled"], true);
        assert!(encoded.get("hid_guard_enabled").is_none());
    }

    #[test]
    fn usb_hid_approval_preferences_survive_save_and_load() {
        let _global = GLOBAL_STATE_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        warm_cache_with_defaults();
        let mut stored = None;
        let mut save_and_load = |patch: serde_json::Value| {
            patch_settings_with(
                patch,
                true,
                |settings| {
                    let value = serde_json::to_value(settings).map_err(|e| e.to_string())?;
                    stored = Some(split_settings_value(value)?.0);
                    Ok(())
                },
                |_, _| {},
            )
            .unwrap();
            let loaded = parse_and_migrate_json_val(stored.clone().unwrap()).unwrap();
            serde_json::to_value(loaded).unwrap()["ideal"]["privacy"]["usbSecurity"].clone()
        };

        let saved = save_and_load(serde_json::json!({"ideal": {"privacy": {"usbSecurity": {
            "hidApprovalGateEnabled": true,
            "hidApprovalTtlSecs": 30
        }}}}));
        assert_eq!(saved["hidApprovalGateEnabled"], serde_json::json!(true));
        assert_eq!(saved["hidApprovalTtlSecs"], serde_json::json!(30));

        let later = save_and_load(serde_json::json!({"ideal": {"privacy": {"usbSecurity": {
            "monitorEnabled": true
        }}}}));
        assert_eq!(later["hidApprovalGateEnabled"], serde_json::json!(true));
        assert_eq!(later["hidApprovalTtlSecs"], serde_json::json!(30));
    }

    #[test]
    fn settings_saved_without_usb_hid_approval_preferences_still_load_unset() {
        let mut stored = serde_json::to_value(create_default_settings()).unwrap();
        stored["ideal"]["privacy"]["usbSecurity"] =
            serde_json::json!({"monitorEnabled": true, "hidGuardEnabled": true});
        let loaded = serde_json::to_value(parse_and_migrate_json_val(stored).unwrap()).unwrap();
        let usb = &loaded["ideal"]["privacy"]["usbSecurity"];
        assert_eq!(usb["monitorEnabled"], serde_json::json!(true));
        assert!(usb["hidApprovalGateEnabled"].is_null());
        assert!(usb["hidApprovalTtlSecs"].is_null());
    }

    #[test]
    fn explicit_settings_read_ignores_a_warm_cache_and_holds_the_writer_gate() {
        let _global = GLOBAL_STATE_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        warm_cache_with_defaults();
        let old_revision = cached_settings().unwrap().snapshot_revision;
        let observed = reload_verified_settings_with(|| {
            assert!(SETTINGS_TRANSACTION_GATE.try_lock().is_err());
            let mut latest = create_default_settings();
            latest.app.theme = "light".to_string();
            Ok(latest)
        })
        .unwrap();
        assert_eq!(observed.app.theme, "light");
        assert_eq!(cached_settings().unwrap().app.theme, "light");
        assert_ne!(observed.snapshot_revision, old_revision);
        let failure = reload_verified_settings_with(|| Err("unverified persisted state".into()));
        assert!(failure.is_err());
        assert!(cached_settings().is_none(), "an adopted revision with failed overlay validation must not leave old preferences writable");
    }

    #[test]
    fn quick_mount_explorer_preference_defaults_off_and_round_trips_both_choices() {
        let legacy: VaultSettings = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(!legacy.quick_mount_open_explorer_after_mount);
        for enabled in [true, false] {
            let value =
                serde_json::json!({"app":{"vault":{"quickMountOpenExplorerAfterMount":enabled}}});
            let (machine, personal) = split_settings_value(value).unwrap();
            assert!(machine
                .pointer("/app/vault/quickMountOpenExplorerAfterMount")
                .is_none());
            assert_eq!(
                personal["app"]["vault"]["quickMountOpenExplorerAfterMount"],
                enabled
            );
            let settings: VaultSettings =
                serde_json::from_value(personal["app"]["vault"].clone()).unwrap();
            let restarted: VaultSettings =
                serde_json::from_value(serde_json::to_value(settings).unwrap()).unwrap();
            assert_eq!(restarted.quick_mount_open_explorer_after_mount, enabled);
        }
    }

    #[test]
    fn context_notification_preferences_require_verified_user_flags_without_warming_settings() {
        let _global = GLOBAL_STATE_TEST_LOCK
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let before = cached_settings().and_then(|settings| settings.snapshot_revision);
        let value = serde_json::json!({"app":{"disableNativeNotifications":true,"theme":"dark","decoyMode":{"enabled":true}}});
        assert_eq!(
            context_notification_preferences_from_value(&value),
            Ok((true, true, "dark".into()))
        );
        for invalid in [
            serde_json::json!({}),
            serde_json::json!({"app":{"theme":"dark"}}),
            serde_json::json!({"app":{"disableNativeNotifications":false,"theme":"unknown"}}),
            serde_json::json!({"app":{"disableNativeNotifications":false,"theme":"dark","decoyMode":{"enabled":"yes"}}}),
        ] {
            assert!(context_notification_preferences_from_value(&invalid).is_err());
        }
        assert_eq!(
            cached_settings().and_then(|settings| settings.snapshot_revision),
            before
        );
    }
}
